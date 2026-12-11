//! SQLite implementation of `MediaRepository`.

use std::sync::Arc;

use async_trait::async_trait;
use om_core::repository::{conflict, not_found};
use om_core::{
    AppError, Clock, MediaFile, MediaItem, MediaKind, MediaRepository, NewMediaFile, NewMediaItem,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use crate::db::{Violation, db_error, from_sql, to_sql, violation};

pub struct SqliteMediaRepository {
    pool: SqlitePool,
    clock: Arc<dyn Clock>,
}

impl SqliteMediaRepository {
    pub fn new(pool: SqlitePool, clock: Arc<dyn Clock>) -> Self {
        Self { pool, clock }
    }
}

// A macro, not a const: sqlx 0.9 only takes `&'static str` literals.
macro_rules! item_columns {
    () => {
        "id, kind, title, sort_title, duration_ms, match_locked, \
                            match_confidence, favorite, watched, added_at, updated_at"
    };
}

fn file_from_row(row: &SqliteRow) -> Result<MediaFile, AppError> {
    Ok(MediaFile {
        id: row.try_get("id").map_err(db_error)?,
        source_id: row.try_get("source_id").map_err(db_error)?,
        media_item_id: row.try_get("media_item_id").map_err(db_error)?,
        rel_path: row.try_get("rel_path").map_err(db_error)?,
        size: from_sql(row.try_get("size").map_err(db_error)?),
        mtime_ms: from_sql(row.try_get("mtime").map_err(db_error)?),
        generation: from_sql(row.try_get("generation").map_err(db_error)?),
        missing_since_ms: row
            .try_get::<Option<i64>, _>("missing_since")
            .map_err(db_error)?
            .map(from_sql),
    })
}

fn kind_to_sql(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Movie => "movie",
        MediaKind::Episode => "episode",
        MediaKind::Track => "track",
    }
}

fn item_from_row(row: &SqliteRow) -> Result<MediaItem, AppError> {
    let kind = match row.try_get::<&str, _>("kind").map_err(db_error)? {
        "movie" => MediaKind::Movie,
        "episode" => MediaKind::Episode,
        "track" => MediaKind::Track,
        other => return Err(db_error(format!("type de média inconnu : {other}"))),
    };
    Ok(MediaItem {
        id: row.try_get("id").map_err(db_error)?,
        kind,
        title: row.try_get("title").map_err(db_error)?,
        sort_title: row.try_get("sort_title").map_err(db_error)?,
        duration_ms: row
            .try_get::<Option<i64>, _>("duration_ms")
            .map_err(db_error)?
            .map(from_sql),
        match_locked: row.try_get("match_locked").map_err(db_error)?,
        match_confidence: row.try_get("match_confidence").map_err(db_error)?,
        favorite: row.try_get("favorite").map_err(db_error)?,
        watched: row.try_get("watched").map_err(db_error)?,
        added_at_ms: from_sql(row.try_get("added_at").map_err(db_error)?),
        updated_at_ms: from_sql(row.try_get("updated_at").map_err(db_error)?),
    })
}

#[async_trait]
impl MediaRepository for SqliteMediaRepository {
    async fn list_files(&self, source_id: &str) -> Result<Vec<MediaFile>, AppError> {
        sqlx::query(
            "SELECT id, source_id, media_item_id, rel_path, size, mtime, generation, missing_since \
             FROM media_file WHERE source_id = ?1 ORDER BY rel_path",
        )
        .bind(source_id)
        .fetch_all(&self.pool)
        .await
        .map_err(db_error)?
        .iter()
        .map(file_from_row)
        .collect()
    }

    async fn upsert_files(
        &self,
        source_id: &str,
        generation: u64,
        files: &[NewMediaFile],
    ) -> Result<(), AppError> {
        // IMMEDIATE takes the write lock up front. A deferred transaction would
        // read first, and in WAL mode its upgrade to a write fails at once with
        // SQLITE_BUSY (no busy wait) if another connection committed meanwhile.
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_error)?;
        // Checked explicitly so an empty batch fails like a non-empty one.
        let exists = sqlx::query("SELECT 1 FROM source WHERE id = ?1")
            .bind(source_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_error)?;
        if exists.is_none() {
            return Err(not_found("Source", source_id));
        }
        for file in files {
            // On a known path the row keeps its id and its link to a work.
            sqlx::query(
                "INSERT INTO media_file (id, source_id, rel_path, size, mtime, generation) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT (source_id, rel_path) DO UPDATE SET size = excluded.size, \
                 mtime = excluded.mtime, generation = excluded.generation, missing_since = NULL",
            )
            .bind(&file.id)
            .bind(source_id)
            .bind(&file.rel_path)
            .bind(to_sql(file.size))
            .bind(to_sql(file.mtime_ms))
            .bind(to_sql(generation))
            .execute(&mut *tx)
            .await
            .map_err(|e| match violation(&e) {
                Some(Violation::Unique) => conflict("Fichier", &file.id),
                _ => db_error(e),
            })?;
        }
        tx.commit().await.map_err(db_error)
    }

    async fn mark_missing(&self, source_id: &str, file_ids: &[String]) -> Result<u64, AppError> {
        // IMMEDIATE for the same reason as `upsert_files`.
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_error)?;
        let now = to_sql(self.clock.now_ms());
        let mut marked = 0;
        for id in file_ids {
            let done = sqlx::query(
                "UPDATE media_file SET missing_since = ?3 \
                 WHERE id = ?1 AND source_id = ?2 AND missing_since IS NULL",
            )
            .bind(id)
            .bind(source_id)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(db_error)?;
            marked += done.rows_affected();
        }
        tx.commit().await.map_err(db_error)?;
        Ok(marked)
    }

    async fn purge_missing(&self, source_id: &str, cutoff_ms: u64) -> Result<u64, AppError> {
        let done =
            sqlx::query("DELETE FROM media_file WHERE source_id = ?1 AND missing_since <= ?2")
                .bind(source_id)
                .bind(to_sql(cutoff_ms))
                .execute(&self.pool)
                .await
                .map_err(db_error)?;
        Ok(done.rows_affected())
    }

    async fn insert_item(&self, item: NewMediaItem) -> Result<MediaItem, AppError> {
        let now = to_sql(self.clock.now_ms());
        let row = sqlx::query(concat!("INSERT INTO media_item (id, kind, title, sort_title, duration_ms, added_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6) RETURNING ", item_columns!()))
        .bind(&item.id)
        .bind(kind_to_sql(item.kind))
        .bind(&item.title)
        .bind(&item.sort_title)
        .bind(item.duration_ms.map(to_sql))
        .bind(now)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| match violation(&e) {
            Some(Violation::Unique) => conflict("Média", &item.id),
            _ => db_error(e),
        })?;
        item_from_row(&row)
    }

    async fn get_item(&self, id: &str) -> Result<Option<MediaItem>, AppError> {
        sqlx::query(concat!(
            "SELECT ",
            item_columns!(),
            " FROM media_item WHERE id = ?1"
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error)?
        .as_ref()
        .map(item_from_row)
        .transpose()
    }

    async fn link_file(&self, file_id: &str, item_id: &str) -> Result<(), AppError> {
        let done = sqlx::query("UPDATE media_file SET media_item_id = ?2 WHERE id = ?1")
            .bind(file_id)
            .bind(item_id)
            .execute(&self.pool)
            .await
            .map_err(|e| match violation(&e) {
                Some(Violation::ForeignKey) => not_found("Média", item_id),
                _ => db_error(e),
            })?;
        if done.rows_affected() == 0 {
            return Err(not_found("Fichier", file_id));
        }
        Ok(())
    }
}
