//! SQLite implementation of `SourceRepository`.

use std::sync::Arc;

use async_trait::async_trait;
use om_core::repository::{conflict, not_found};
use om_core::{AppError, Clock, NewSource, Source, SourceKind, SourceRepository, SourceUpdate};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use crate::db::{Violation, db_error, from_sql, to_sql, violation};

pub struct SqliteSourceRepository {
    pool: SqlitePool,
    clock: Arc<dyn Clock>,
}

impl SqliteSourceRepository {
    pub fn new(pool: SqlitePool, clock: Arc<dyn Clock>) -> Self {
        Self { pool, clock }
    }
}

// A macro, not a const: sqlx 0.9 only takes `&'static str` literals.
macro_rules! columns {
    () => {
        "id, kind, name, location, credential_ref, extension_id, \
                       current_generation, created_at, last_scan_at"
    };
}

fn from_row(row: &SqliteRow) -> Result<Source, AppError> {
    let kind = match row.try_get::<&str, _>("kind").map_err(db_error)? {
        "local" => SourceKind::Local,
        "smb" => SourceKind::Smb,
        "extension" => SourceKind::Extension {
            extension_id: row.try_get("extension_id").map_err(db_error)?,
        },
        other => return Err(db_error(format!("type de source inconnu : {other}"))),
    };
    Ok(Source {
        id: row.try_get("id").map_err(db_error)?,
        kind,
        name: row.try_get("name").map_err(db_error)?,
        location: row.try_get("location").map_err(db_error)?,
        credential_ref: row.try_get("credential_ref").map_err(db_error)?,
        current_generation: from_sql(row.try_get("current_generation").map_err(db_error)?),
        created_at_ms: from_sql(row.try_get("created_at").map_err(db_error)?),
        last_scan_at_ms: row
            .try_get::<Option<i64>, _>("last_scan_at")
            .map_err(db_error)?
            .map(from_sql),
    })
}

impl SqliteSourceRepository {
    /// Runs a single-row `UPDATE ... RETURNING`; no row means no such source.
    async fn update_one(
        &self,
        query: sqlx::query::Query<'_, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>,
        id: &str,
    ) -> Result<SqliteRow, AppError> {
        query
            .fetch_optional(&self.pool)
            .await
            .map_err(db_error)?
            .ok_or_else(|| not_found("Source", id))
    }
}

#[async_trait]
impl SourceRepository for SqliteSourceRepository {
    async fn list(&self) -> Result<Vec<Source>, AppError> {
        sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM source ORDER BY name, id"
        ))
        .fetch_all(&self.pool)
        .await
        .map_err(db_error)?
        .iter()
        .map(from_row)
        .collect()
    }

    async fn get(&self, id: &str) -> Result<Option<Source>, AppError> {
        sqlx::query(concat!("SELECT ", columns!(), " FROM source WHERE id = ?1"))
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_error)?
            .as_ref()
            .map(from_row)
            .transpose()
    }

    async fn insert(&self, source: NewSource) -> Result<Source, AppError> {
        let (kind, extension_id) = match &source.kind {
            SourceKind::Local => ("local", None),
            SourceKind::Smb => ("smb", None),
            SourceKind::Extension { extension_id } => ("extension", Some(extension_id.as_str())),
        };
        let row = sqlx::query(concat!("INSERT INTO source (id, kind, name, location, credential_ref, extension_id, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) RETURNING ", columns!()))
        .bind(&source.id)
        .bind(kind)
        .bind(&source.name)
        .bind(&source.location)
        .bind(&source.credential_ref)
        .bind(extension_id)
        .bind(to_sql(self.clock.now_ms()))
        .fetch_one(&self.pool)
        .await
        .map_err(|e| match violation(&e) {
            Some(Violation::Unique) => conflict("Source", &source.id),
            Some(Violation::ForeignKey) => not_found("Extension", extension_id.unwrap_or("")),
            None => db_error(e),
        })?;
        from_row(&row)
    }

    async fn update(&self, id: &str, update: SourceUpdate) -> Result<Source, AppError> {
        let sql = concat!(
            "UPDATE source SET name = ?2, location = ?3, credential_ref = ?4 \
             WHERE id = ?1 RETURNING ",
            columns!()
        );
        let query = sqlx::query(sql)
            .bind(id)
            .bind(update.name)
            .bind(update.location)
            .bind(update.credential_ref);
        from_row(&self.update_one(query, id).await?)
    }

    async fn delete(&self, id: &str) -> Result<(), AppError> {
        let done = sqlx::query("DELETE FROM source WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(db_error)?;
        if done.rows_affected() == 0 {
            return Err(not_found("Source", id));
        }
        Ok(())
    }

    async fn begin_generation(&self, id: &str, base: u64) -> Result<u64, AppError> {
        let row = sqlx::query(
            "UPDATE source SET current_generation = current_generation + 1 \
             WHERE id = ?1 AND current_generation = ?2 RETURNING current_generation",
        )
        .bind(id)
        .bind(to_sql(base))
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error)?;
        if let Some(row) = row {
            return Ok(from_sql(row.try_get(0).map_err(db_error)?));
        }
        let exists = sqlx::query("SELECT 1 FROM source WHERE id = ?1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_error)?;
        Err(match exists {
            Some(_) => conflict("Source", id),
            None => not_found("Source", id),
        })
    }

    async fn mark_scanned(&self, id: &str) -> Result<(), AppError> {
        let query = sqlx::query("UPDATE source SET last_scan_at = ?2 WHERE id = ?1 RETURNING id")
            .bind(id)
            .bind(to_sql(self.clock.now_ms()));
        self.update_one(query, id).await.map(|_| ())
    }
}
