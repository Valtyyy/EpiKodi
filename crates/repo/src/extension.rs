//! SQLite implementation of `ExtensionRepository`.

use std::sync::Arc;

use async_trait::async_trait;
use om_core::repository::not_found;
use om_core::{
    AppError, Clock, ExtensionRecord, ExtensionRepository, ExtensionStatus, NewExtension,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use crate::db::{db_error, from_sql, to_sql};

pub struct SqliteExtensionRepository {
    pool: SqlitePool,
    clock: Arc<dyn Clock>,
}

impl SqliteExtensionRepository {
    pub fn new(pool: SqlitePool, clock: Arc<dyn Clock>) -> Self {
        Self { pool, clock }
    }
}

// A macro, not a const: sqlx 0.9 only takes `&'static str` literals.
macro_rules! columns {
    () => {
        "id, name, version, enabled, granted_permissions, status, installed_at, updated_at"
    };
}

fn status_to_sql(status: ExtensionStatus) -> &'static str {
    match status {
        ExtensionStatus::Validated => "validated",
        ExtensionStatus::Enabled => "enabled",
        ExtensionStatus::Running => "running",
        ExtensionStatus::Disabled => "disabled",
        ExtensionStatus::Crashed => "crashed",
        ExtensionStatus::Faulted => "faulted",
    }
}

fn from_row(row: &SqliteRow) -> Result<ExtensionRecord, AppError> {
    let status = match row.try_get::<&str, _>("status").map_err(db_error)? {
        "validated" => ExtensionStatus::Validated,
        "enabled" => ExtensionStatus::Enabled,
        "running" => ExtensionStatus::Running,
        "disabled" => ExtensionStatus::Disabled,
        "crashed" => ExtensionStatus::Crashed,
        "faulted" => ExtensionStatus::Faulted,
        other => return Err(db_error(format!("statut d'extension inconnu : {other}"))),
    };
    let permissions: &str = row.try_get("granted_permissions").map_err(db_error)?;
    Ok(ExtensionRecord {
        id: row.try_get("id").map_err(db_error)?,
        name: row.try_get("name").map_err(db_error)?,
        version: row.try_get("version").map_err(db_error)?,
        enabled: row.try_get("enabled").map_err(db_error)?,
        granted_permissions: serde_json::from_str(permissions).map_err(db_error)?,
        status,
        installed_at_ms: from_sql(row.try_get("installed_at").map_err(db_error)?),
        updated_at_ms: from_sql(row.try_get("updated_at").map_err(db_error)?),
    })
}

#[async_trait]
impl ExtensionRepository for SqliteExtensionRepository {
    async fn list(&self) -> Result<Vec<ExtensionRecord>, AppError> {
        sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM extension ORDER BY id"
        ))
        .fetch_all(&self.pool)
        .await
        .map_err(db_error)?
        .iter()
        .map(from_row)
        .collect()
    }

    async fn get(&self, id: &str) -> Result<Option<ExtensionRecord>, AppError> {
        sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM extension WHERE id = ?1"
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error)?
        .as_ref()
        .map(from_row)
        .transpose()
    }

    async fn save(&self, extension: NewExtension) -> Result<ExtensionRecord, AppError> {
        // An update keeps `installed_at`: an upsert, not a delete and re-insert,
        // which would also cascade to the extension's sources.
        let row = sqlx::query(concat!(
            "INSERT INTO extension \
             (id, name, version, enabled, granted_permissions, status, installed_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7) \
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, version = excluded.version, \
             enabled = excluded.enabled, granted_permissions = excluded.granted_permissions, \
             status = excluded.status, updated_at = excluded.updated_at \
             RETURNING ",
            columns!()
        ))
        .bind(&extension.id)
        .bind(&extension.name)
        .bind(&extension.version)
        .bind(extension.enabled)
        .bind(extension.granted_permissions.to_string())
        .bind(status_to_sql(extension.status))
        .bind(to_sql(self.clock.now_ms()))
        .fetch_one(&self.pool)
        .await
        .map_err(db_error)?;
        from_row(&row)
    }

    async fn set_status(&self, id: &str, status: ExtensionStatus) -> Result<(), AppError> {
        let done = sqlx::query("UPDATE extension SET status = ?2, updated_at = ?3 WHERE id = ?1")
            .bind(id)
            .bind(status_to_sql(status))
            .bind(to_sql(self.clock.now_ms()))
            .execute(&self.pool)
            .await
            .map_err(db_error)?;
        if done.rows_affected() == 0 {
            return Err(not_found("Extension", id));
        }
        Ok(())
    }

    async fn delete(&self, id: &str) -> Result<(), AppError> {
        let done = sqlx::query("DELETE FROM extension WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(db_error)?;
        if done.rows_affected() == 0 {
            return Err(not_found("Extension", id));
        }
        Ok(())
    }
}
