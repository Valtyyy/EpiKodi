//! SQLite implementation of `ProgressRepository`.

use std::sync::Arc;

use async_trait::async_trait;
use om_core::repository::not_found;
use om_core::{AppError, Clock, PlaybackProgress, ProgressRepository};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use crate::db::{Violation, db_error, from_sql, to_sql, violation};

pub struct SqliteProgressRepository {
    pool: SqlitePool,
    clock: Arc<dyn Clock>,
}

impl SqliteProgressRepository {
    pub fn new(pool: SqlitePool, clock: Arc<dyn Clock>) -> Self {
        Self { pool, clock }
    }
}

fn from_row(row: &SqliteRow) -> Result<PlaybackProgress, AppError> {
    Ok(PlaybackProgress {
        media_item_id: row.try_get("media_item_id").map_err(db_error)?,
        position_ms: from_sql(row.try_get("position_ms").map_err(db_error)?),
        updated_at_ms: from_sql(row.try_get("updated_at").map_err(db_error)?),
    })
}

#[async_trait]
impl ProgressRepository for SqliteProgressRepository {
    async fn get(&self, media_item_id: &str) -> Result<Option<PlaybackProgress>, AppError> {
        sqlx::query(
            "SELECT media_item_id, position_ms, updated_at FROM playback_progress \
             WHERE media_item_id = ?1",
        )
        .bind(media_item_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error)?
        .as_ref()
        .map(from_row)
        .transpose()
    }

    async fn save(
        &self,
        media_item_id: &str,
        position_ms: u64,
    ) -> Result<PlaybackProgress, AppError> {
        let row = sqlx::query(
            "INSERT INTO playback_progress (media_item_id, position_ms, updated_at) \
             VALUES (?1, ?2, ?3) \
             ON CONFLICT (media_item_id) DO UPDATE SET position_ms = excluded.position_ms, \
             updated_at = excluded.updated_at \
             RETURNING media_item_id, position_ms, updated_at",
        )
        .bind(media_item_id)
        .bind(to_sql(position_ms))
        .bind(to_sql(self.clock.now_ms()))
        .fetch_one(&self.pool)
        .await
        .map_err(|e| match violation(&e) {
            Some(Violation::ForeignKey) => not_found("Média", media_item_id),
            _ => db_error(e),
        })?;
        from_row(&row)
    }

    async fn clear(&self, media_item_id: &str) -> Result<(), AppError> {
        sqlx::query("DELETE FROM playback_progress WHERE media_item_id = ?1")
            .bind(media_item_id)
            .execute(&self.pool)
            .await
            .map_err(db_error)?;
        Ok(())
    }
}
