//! SQLite implementation of `DeviceRepository`.

use std::sync::Arc;

use async_trait::async_trait;
use om_core::repository::{conflict, not_found};
use om_core::{AppError, Clock, DeviceRepository, NewDevice, PairedDevice};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use crate::db::{Violation, db_error, from_sql, to_sql, violation};

pub struct SqliteDeviceRepository {
    pool: SqlitePool,
    clock: Arc<dyn Clock>,
}

impl SqliteDeviceRepository {
    pub fn new(pool: SqlitePool, clock: Arc<dyn Clock>) -> Self {
        Self { pool, clock }
    }
}

// A macro, not a const: sqlx 0.9 only takes `&'static str` literals.
macro_rules! columns {
    () => {
        "id, name, token_hash, created_at, last_seen"
    };
}

fn from_row(row: &SqliteRow) -> Result<PairedDevice, AppError> {
    Ok(PairedDevice {
        id: row.try_get("id").map_err(db_error)?,
        name: row.try_get("name").map_err(db_error)?,
        token_hash: row.try_get("token_hash").map_err(db_error)?,
        created_at_ms: from_sql(row.try_get("created_at").map_err(db_error)?),
        last_seen_ms: row
            .try_get::<Option<i64>, _>("last_seen")
            .map_err(db_error)?
            .map(from_sql),
    })
}

fn require_row(done: sqlx::sqlite::SqliteQueryResult, id: &str) -> Result<(), AppError> {
    if done.rows_affected() == 0 {
        return Err(not_found("Appareil", id));
    }
    Ok(())
}

#[async_trait]
impl DeviceRepository for SqliteDeviceRepository {
    async fn list(&self) -> Result<Vec<PairedDevice>, AppError> {
        sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM paired_device ORDER BY created_at, id"
        ))
        .fetch_all(&self.pool)
        .await
        .map_err(db_error)?
        .iter()
        .map(from_row)
        .collect()
    }

    async fn insert(&self, device: NewDevice) -> Result<PairedDevice, AppError> {
        let row = sqlx::query(concat!(
            "INSERT INTO paired_device (id, name, token_hash, created_at) \
             VALUES (?1, ?2, ?3, ?4) RETURNING ",
            columns!()
        ))
        .bind(&device.id)
        .bind(&device.name)
        .bind(&device.token_hash)
        .bind(to_sql(self.clock.now_ms()))
        .fetch_one(&self.pool)
        .await
        .map_err(|e| match violation(&e) {
            Some(Violation::Unique) => conflict("Appareil", &device.id),
            _ => db_error(e),
        })?;
        from_row(&row)
    }

    async fn find_by_token_hash(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<PairedDevice>, AppError> {
        sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM paired_device WHERE token_hash = ?1"
        ))
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error)?
        .as_ref()
        .map(from_row)
        .transpose()
    }

    async fn touch(&self, id: &str) -> Result<(), AppError> {
        let done = sqlx::query("UPDATE paired_device SET last_seen = ?2 WHERE id = ?1")
            .bind(id)
            .bind(to_sql(self.clock.now_ms()))
            .execute(&self.pool)
            .await
            .map_err(db_error)?;
        require_row(done, id)
    }

    async fn delete(&self, id: &str) -> Result<(), AppError> {
        let done = sqlx::query("DELETE FROM paired_device WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(db_error)?;
        require_row(done, id)
    }
}
