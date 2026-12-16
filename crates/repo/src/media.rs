//! SQLite implementation of `MediaRepository`.

use std::sync::Arc;

use async_trait::async_trait;
use om_core::repository::{conflict, not_found};
use om_core::{
    AlbumDetailView, AlbumQuery, AlbumSort, AlbumView, AppError, ArtistQuery, ArtistView,
    AudioTags, Clock, EpisodeResume, EpisodeView, MediaFile, MediaItem, MediaKind, MediaRepository,
    MovieFilter, MovieQuery, MovieRow, MovieSort, NewMediaFile, NewMediaItem, NextEpisode, Page,
    SeasonView, SeriesDetailView, SeriesQuery, SeriesSort, SeriesView, SortOrder, TrackView,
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
pub(crate) use item_columns;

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
        has_audio_tags: row.try_get("has_audio_tags").map_err(db_error)?,
    })
}

/// SQLite integers are `i64`; tags never come near the limits.
fn opt_u64(row: &SqliteRow, column: &str) -> Result<Option<u64>, AppError> {
    Ok(row
        .try_get::<Option<i64>, _>(column)
        .map_err(db_error)?
        .map(from_sql))
}

fn tags_from_row(row: &SqliteRow) -> Result<AudioTags, AppError> {
    Ok(AudioTags {
        title: row.try_get("title").map_err(db_error)?,
        artist: row.try_get("artist").map_err(db_error)?,
        album_artist: row.try_get("album_artist").map_err(db_error)?,
        album: row.try_get("album").map_err(db_error)?,
        track: opt_u64(row, "track")?.and_then(|n| u32::try_from(n).ok()),
        disc: opt_u64(row, "disc")?.and_then(|n| u32::try_from(n).ok()),
        duration_ms: opt_u64(row, "duration_ms")?,
    })
}

pub(crate) fn kind_to_sql(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Movie => "movie",
        MediaKind::Episode => "episode",
        MediaKind::Track => "track",
    }
}

pub(crate) fn item_from_row(row: &SqliteRow) -> Result<MediaItem, AppError> {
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

/// One query per order: sqlx only takes literals, and the sort key cannot be a
/// bound parameter. Ties fall back to title then id, so pages never overlap.
macro_rules! movies_sql {
    ($order:literal) => {
        concat!(
            "SELECT m.id, m.kind, m.title, m.sort_title, m.duration_ms, m.match_locked, \
             m.match_confidence, m.favorite, m.watched, m.added_at, m.updated_at, mv.year, \
             mv.overview, p.position_ms, \
             (SELECT a.hash FROM artwork a \
              WHERE a.media_item_id = m.id AND a.kind = 'poster' LIMIT 1) AS poster, \
             (SELECT a.hash FROM artwork a \
              WHERE a.media_item_id = m.id AND a.kind = 'backdrop' LIMIT 1) AS backdrop \
             FROM media_item m LEFT JOIN movie mv ON mv.media_item_id = m.id \
             LEFT JOIN playback_progress p ON p.media_item_id = m.id \
             WHERE m.kind = 'movie' \
             AND (?1 = 0 OR (m.match_locked = 0 AND m.match_confidence < ?2)) \
             AND (?5 = 0 OR (p.media_item_id IS NOT NULL AND m.watched = 0)) \
             ORDER BY ",
            $order,
            ", m.sort_title ASC, m.id ASC LIMIT ?3 OFFSET ?4"
        )
    };
}

fn movies_select(query: &MovieQuery) -> &'static str {
    match (query.sort, query.order) {
        (MovieSort::Title, SortOrder::Asc) => movies_sql!("m.sort_title ASC"),
        (MovieSort::Title, SortOrder::Desc) => movies_sql!("m.sort_title DESC"),
        // Unknown years last, whichever the direction.
        (MovieSort::Year, SortOrder::Asc) => movies_sql!("mv.year IS NULL, mv.year ASC"),
        (MovieSort::Year, SortOrder::Desc) => movies_sql!("mv.year IS NULL, mv.year DESC"),
        (MovieSort::Added, SortOrder::Asc) => movies_sql!("m.added_at ASC"),
        (MovieSort::Added, SortOrder::Desc) => movies_sql!("m.added_at DESC"),
        // Never played last, whichever the direction.
        (MovieSort::LastPlayed, SortOrder::Asc) => {
            movies_sql!("p.updated_at IS NULL, p.updated_at ASC")
        }
        (MovieSort::LastPlayed, SortOrder::Desc) => {
            movies_sql!("p.updated_at IS NULL, p.updated_at DESC")
        }
    }
}

/// Same trick as `movies_sql!`. Only episodes count: a series left without
/// one (all its files gone, or moved to another series) is not listed.
macro_rules! series_sql {
    ($order:literal) => {
        concat!(
            "SELECT s.id, s.title, s.year, s.overview, \
             (SELECT a.hash FROM artwork a \
              WHERE a.series_id = s.id AND a.kind = 'poster' LIMIT 1) AS poster, \
             (SELECT a.hash FROM artwork a \
              WHERE a.series_id = s.id AND a.kind = 'backdrop' LIMIT 1) AS backdrop, \
             COUNT(DISTINCT se.id) AS seasons, COUNT(*) AS episodes, \
             COALESCE(SUM(m.watched = 0), 0) AS unwatched, \
             COALESCE(MAX(m.match_locked = 0 AND m.match_confidence < ?1), 0) AS review, \
             MIN(m.added_at) AS added \
             FROM series s JOIN season se ON se.series_id = s.id \
             JOIN episode e ON e.season_id = se.id \
             JOIN media_item m ON m.id = e.media_item_id \
             GROUP BY s.id ORDER BY ",
            $order,
            ", s.sort_title ASC, s.id ASC LIMIT ?2 OFFSET ?3"
        )
    };
}

fn series_select(query: &SeriesQuery) -> &'static str {
    match (query.sort, query.order) {
        (SeriesSort::Title, SortOrder::Asc) => series_sql!("s.sort_title ASC"),
        (SeriesSort::Title, SortOrder::Desc) => series_sql!("s.sort_title DESC"),
        (SeriesSort::Added, SortOrder::Asc) => series_sql!("added ASC"),
        (SeriesSort::Added, SortOrder::Desc) => series_sql!("added DESC"),
    }
}

/// Same trick as `movies_sql!`. Only albums with a track are listed; `?1` is
/// an optional artist id.
macro_rules! albums_sql {
    ($order:literal) => {
        concat!(
            "SELECT al.id, al.title, al.year, al.artist_id, ar.name AS artist_name, \
             (SELECT a.hash FROM artwork a \
              WHERE a.album_id = al.id AND a.kind = 'cover' LIMIT 1) AS cover, \
             COUNT(*) AS tracks \
             FROM album al JOIN track t ON t.album_id = al.id \
             LEFT JOIN artist ar ON ar.id = al.artist_id \
             WHERE (?1 IS NULL OR al.artist_id = ?1) \
             GROUP BY al.id ORDER BY ",
            $order,
            ", al.sort_title ASC, al.id ASC LIMIT ?2 OFFSET ?3"
        )
    };
}

/// A missing year sorts last in either direction.
fn albums_select(query: &AlbumQuery) -> &'static str {
    match (query.sort, query.order) {
        (AlbumSort::Title, SortOrder::Asc) => albums_sql!("al.sort_title ASC"),
        (AlbumSort::Title, SortOrder::Desc) => albums_sql!("al.sort_title DESC"),
        (AlbumSort::Year, SortOrder::Asc) => albums_sql!("al.year IS NULL, al.year ASC"),
        (AlbumSort::Year, SortOrder::Desc) => albums_sql!("al.year IS NULL, al.year DESC"),
    }
}

/// The cover of an artist is the first album's by title that has one. Only
/// listed albums (with a track) count, as for the album grid.
macro_rules! artists_sql {
    ($direction:literal) => {
        concat!(
            "SELECT ar.id, ar.name, COUNT(DISTINCT al.id) AS albums, COUNT(*) AS tracks, \
             (SELECT a.hash FROM artwork a JOIN album al2 ON al2.id = a.album_id \
              WHERE al2.artist_id = ar.id AND a.kind = 'cover' \
              AND EXISTS (SELECT 1 FROM track t2 WHERE t2.album_id = al2.id) \
              ORDER BY al2.sort_title, al2.id LIMIT 1) AS cover \
             FROM artist ar JOIN album al ON al.artist_id = ar.id \
             JOIN track t ON t.album_id = al.id \
             GROUP BY ar.id ORDER BY ar.sort_name ",
            $direction,
            ", ar.id ASC LIMIT ?1 OFFSET ?2"
        )
    };
}

fn artists_select(query: &ArtistQuery) -> &'static str {
    match query.order {
        SortOrder::Asc => artists_sql!("ASC"),
        SortOrder::Desc => artists_sql!("DESC"),
    }
}

fn album_from_row(row: &SqliteRow) -> Result<AlbumView, AppError> {
    Ok(AlbumView {
        id: row.try_get("id").map_err(db_error)?,
        title: row.try_get("title").map_err(db_error)?,
        year: row
            .try_get::<Option<i64>, _>("year")
            .map_err(db_error)?
            .and_then(|y| i32::try_from(y).ok()),
        cover: row.try_get("cover").map_err(db_error)?,
        track_count: count(row, "tracks")?,
        artist_id: row.try_get("artist_id").map_err(db_error)?,
        artist_name: row.try_get("artist_name").map_err(db_error)?,
    })
}

fn count(row: &SqliteRow, column: &str) -> Result<u32, AppError> {
    let n: i64 = row.try_get(column).map_err(db_error)?;
    Ok(u32::try_from(n).unwrap_or(0))
}

#[async_trait]
impl MediaRepository for SqliteMediaRepository {
    async fn list_files(&self, source_id: &str) -> Result<Vec<MediaFile>, AppError> {
        sqlx::query(
            "SELECT id, source_id, media_item_id, rel_path, size, mtime, generation, missing_since, \
             EXISTS (SELECT 1 FROM audio_tags WHERE file_id = media_file.id) AS has_audio_tags \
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

    async fn list_item_files(&self, item_id: &str) -> Result<Vec<MediaFile>, AppError> {
        sqlx::query(
            "SELECT id, source_id, media_item_id, rel_path, size, mtime, generation, missing_since, \
             EXISTS (SELECT 1 FROM audio_tags WHERE file_id = media_file.id) AS has_audio_tags \
             FROM media_file WHERE media_item_id = ?1 ORDER BY source_id, rel_path",
        )
        .bind(item_id)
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
            // Stored tags describe the version of the file they were read
            // from: a new size or mtime without new tags drops them.
            sqlx::query(
                "DELETE FROM audio_tags WHERE file_id IN (SELECT id FROM media_file \
                 WHERE source_id = ?1 AND rel_path = ?2 AND (size <> ?3 OR mtime <> ?4))",
            )
            .bind(source_id)
            .bind(&file.rel_path)
            .bind(to_sql(file.size))
            .bind(to_sql(file.mtime_ms))
            .execute(&mut *tx)
            .await
            .map_err(db_error)?;
            // On a known path the row keeps its id and its link to a work.
            let id: String = sqlx::query_scalar(
                "INSERT INTO media_file (id, source_id, rel_path, size, mtime, generation) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT (source_id, rel_path) DO UPDATE SET size = excluded.size, \
                 mtime = excluded.mtime, generation = excluded.generation, missing_since = NULL \
                 RETURNING id",
            )
            .bind(&file.id)
            .bind(source_id)
            .bind(&file.rel_path)
            .bind(to_sql(file.size))
            .bind(to_sql(file.mtime_ms))
            .bind(to_sql(generation))
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| match violation(&e) {
                Some(Violation::Unique) => conflict("Fichier", &file.id),
                _ => db_error(e),
            })?;
            if let Some(tags) = &file.audio_tags {
                sqlx::query(
                    "INSERT OR REPLACE INTO audio_tags \
                     (file_id, title, artist, album_artist, album, track, disc, duration_ms) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )
                .bind(&id)
                .bind(&tags.title)
                .bind(&tags.artist)
                .bind(&tags.album_artist)
                .bind(&tags.album)
                .bind(tags.track.map(i64::from))
                .bind(tags.disc.map(i64::from))
                .bind(tags.duration_ms.map(to_sql))
                .execute(&mut *tx)
                .await
                .map_err(db_error)?;
            }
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

    async fn audio_tags(&self, file_id: &str) -> Result<Option<AudioTags>, AppError> {
        sqlx::query(
            "SELECT title, artist, album_artist, album, track, disc, duration_ms \
             FROM audio_tags WHERE file_id = ?1",
        )
        .bind(file_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error)?
        .as_ref()
        .map(tags_from_row)
        .transpose()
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

    async fn list_movies(
        &self,
        query: &MovieQuery,
        review_threshold: f64,
    ) -> Result<Page<MovieRow>, AppError> {
        let only_review = i64::from(query.filter == MovieFilter::NeedsReview);
        let only_started = i64::from(query.filter == MovieFilter::InProgress);
        let rows = sqlx::query(movies_select(query))
            .bind(only_review)
            .bind(review_threshold)
            .bind(i64::from(query.limit))
            .bind(i64::from(query.offset))
            .bind(only_started)
            .fetch_all(&self.pool)
            .await
            .map_err(db_error)?;
        // A separate count rather than a window function: an offset past the
        // end returns no row to carry it.
        let total: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM media_item m \
             LEFT JOIN playback_progress p ON p.media_item_id = m.id \
             WHERE m.kind = 'movie' \
             AND (?1 = 0 OR (m.match_locked = 0 AND m.match_confidence < ?2)) \
             AND (?3 = 0 OR (p.media_item_id IS NOT NULL AND m.watched = 0))",
        )
        .bind(only_review)
        .bind(review_threshold)
        .bind(only_started)
        .fetch_one(&self.pool)
        .await
        .map_err(db_error)?;
        let items = rows
            .iter()
            .map(|row| {
                Ok(MovieRow {
                    item: item_from_row(row)?,
                    year: row
                        .try_get::<Option<i64>, _>("year")
                        .map_err(db_error)?
                        .and_then(|y| i32::try_from(y).ok()),
                    poster_artwork_id: row.try_get("poster").map_err(db_error)?,
                    backdrop_artwork_id: row.try_get("backdrop").map_err(db_error)?,
                    overview: row.try_get("overview").map_err(db_error)?,
                    position_ms: row
                        .try_get::<Option<i64>, _>("position_ms")
                        .map_err(db_error)?
                        .map(from_sql),
                })
            })
            .collect::<Result<_, AppError>>()?;
        Ok(Page {
            items,
            total: from_sql(total),
            offset: u64::from(query.offset),
        })
    }

    async fn set_watched(&self, item_id: &str, watched: bool) -> Result<(), AppError> {
        let done = sqlx::query("UPDATE media_item SET watched = ?2, updated_at = ?3 WHERE id = ?1")
            .bind(item_id)
            .bind(watched)
            .bind(to_sql(self.clock.now_ms()))
            .execute(&self.pool)
            .await
            .map_err(db_error)?;
        if done.rows_affected() == 0 {
            return Err(not_found("Média", item_id));
        }
        Ok(())
    }

    async fn list_series(
        &self,
        query: &SeriesQuery,
        review_threshold: f64,
    ) -> Result<Page<SeriesView>, AppError> {
        let rows = sqlx::query(series_select(query))
            .bind(review_threshold)
            .bind(i64::from(query.limit))
            .bind(i64::from(query.offset))
            .fetch_all(&self.pool)
            .await
            .map_err(db_error)?;
        let total: i64 = sqlx::query_scalar(
            "SELECT COUNT(DISTINCT se.series_id) FROM season se \
             JOIN episode e ON e.season_id = se.id",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(db_error)?;
        let items = rows
            .iter()
            .map(|row| {
                Ok(SeriesView {
                    id: row.try_get("id").map_err(db_error)?,
                    title: row.try_get("title").map_err(db_error)?,
                    year: row
                        .try_get::<Option<i64>, _>("year")
                        .map_err(db_error)?
                        .and_then(|y| i32::try_from(y).ok()),
                    poster: row.try_get("poster").map_err(db_error)?,
                    backdrop: row.try_get("backdrop").map_err(db_error)?,
                    overview: row.try_get("overview").map_err(db_error)?,
                    season_count: count(row, "seasons")?,
                    episode_count: count(row, "episodes")?,
                    unwatched_count: count(row, "unwatched")?,
                    needs_review: count(row, "review")? != 0,
                })
            })
            .collect::<Result<_, AppError>>()?;
        Ok(Page {
            items,
            total: from_sql(total),
            offset: u64::from(query.offset),
        })
    }

    async fn series_detail(&self, series_id: &str) -> Result<Option<SeriesDetailView>, AppError> {
        let Some(series) = sqlx::query(
            "SELECT s.id, s.title, s.year, s.overview, \
             (SELECT a.hash FROM artwork a \
              WHERE a.series_id = s.id AND a.kind = 'poster' LIMIT 1) AS poster, \
             (SELECT a.hash FROM artwork a \
              WHERE a.series_id = s.id AND a.kind = 'backdrop' LIMIT 1) AS backdrop \
             FROM series s WHERE s.id = ?1",
        )
        .bind(series_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error)?
        else {
            return Ok(None);
        };
        // Specials (season 0) last, then by number.
        let seasons = sqlx::query(
            "SELECT se.id, se.number, se.title, \
             (SELECT a.hash FROM artwork a \
              WHERE a.season_id = se.id AND a.kind = 'poster' LIMIT 1) AS poster, \
             COUNT(*) AS episodes, COALESCE(SUM(m.watched = 0), 0) AS unwatched \
             FROM season se JOIN episode e ON e.season_id = se.id \
             JOIN media_item m ON m.id = e.media_item_id \
             WHERE se.series_id = ?1 GROUP BY se.id ORDER BY se.number = 0, se.number",
        )
        .bind(series_id)
        .fetch_all(&self.pool)
        .await
        .map_err(db_error)?
        .iter()
        .map(|row| {
            Ok(SeasonView {
                id: row.try_get("id").map_err(db_error)?,
                number: count(row, "number")?,
                title: row.try_get("title").map_err(db_error)?,
                poster: row.try_get("poster").map_err(db_error)?,
                episode_count: count(row, "episodes")?,
                unwatched_count: count(row, "unwatched")?,
            })
        })
        .collect::<Result<Vec<_>, AppError>>()?;
        let next_episode = sqlx::query(
            // The episode left off most recently first (a position at 0 is not a
            // start), then the first unwatched one in watching order.
            "SELECT e.media_item_id, se.id AS season_id, \
             CASE WHEN p.position_ms > 0 THEN p.updated_at END AS left_off FROM episode e \
             JOIN season se ON se.id = e.season_id \
             JOIN media_item m ON m.id = e.media_item_id \
             LEFT JOIN playback_progress p ON p.media_item_id = m.id \
             WHERE se.series_id = ?1 AND m.watched = 0 \
             ORDER BY left_off IS NULL, left_off DESC, \
             se.number = 0, se.number, e.number, m.id LIMIT 1",
        )
        .bind(series_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error)?
        .map(|row| {
            Ok::<_, AppError>(NextEpisode {
                season_id: row.try_get("season_id").map_err(db_error)?,
                media_item_id: row.try_get("media_item_id").map_err(db_error)?,
            })
        })
        .transpose()?;
        Ok(Some(SeriesDetailView {
            id: series.try_get("id").map_err(db_error)?,
            title: series.try_get("title").map_err(db_error)?,
            year: series
                .try_get::<Option<i64>, _>("year")
                .map_err(db_error)?
                .and_then(|y| i32::try_from(y).ok()),
            overview: series.try_get("overview").map_err(db_error)?,
            poster: series.try_get("poster").map_err(db_error)?,
            backdrop: series.try_get("backdrop").map_err(db_error)?,
            seasons,
            next_episode,
        }))
    }

    async fn list_episodes(
        &self,
        season_id: &str,
        review_threshold: f64,
    ) -> Result<Vec<EpisodeView>, AppError> {
        let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM season WHERE id = ?1")
            .bind(season_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_error)?;
        if exists.is_none() {
            return Err(not_found("Saison", season_id));
        }
        sqlx::query(
            "SELECT m.id, m.kind, m.title, m.sort_title, m.duration_ms, m.match_locked, \
             m.match_confidence, m.favorite, m.watched, m.added_at, m.updated_at, \
             e.number, e.overview, p.position_ms, \
             (SELECT a.hash FROM artwork a \
              WHERE a.media_item_id = m.id AND a.kind = 'thumb' LIMIT 1) AS still \
             FROM episode e JOIN media_item m ON m.id = e.media_item_id \
             LEFT JOIN playback_progress p ON p.media_item_id = m.id \
             WHERE e.season_id = ?1 ORDER BY e.number, m.sort_title, m.id",
        )
        .bind(season_id)
        .fetch_all(&self.pool)
        .await
        .map_err(db_error)?
        .iter()
        .map(|row| {
            let item = item_from_row(row)?;
            let position: Option<i64> = row.try_get("position_ms").map_err(db_error)?;
            Ok(EpisodeView {
                number: count(row, "number")?,
                overview: row.try_get("overview").map_err(db_error)?,
                still: row.try_get("still").map_err(db_error)?,
                duration_ms: item.duration_ms,
                watched: item.watched,
                needs_review: item.needs_review(review_threshold),
                resume: position.map(|p| EpisodeResume {
                    position_ms: from_sql(p),
                    duration_ms: item.duration_ms,
                }),
                id: item.id,
                title: item.title,
            })
        })
        .collect()
    }

    async fn list_artists(&self, query: &ArtistQuery) -> Result<Page<ArtistView>, AppError> {
        let rows = sqlx::query(artists_select(query))
            .bind(i64::from(query.limit))
            .bind(i64::from(query.offset))
            .fetch_all(&self.pool)
            .await
            .map_err(db_error)?;
        let total: i64 = sqlx::query_scalar(
            "SELECT COUNT(DISTINCT al.artist_id) FROM album al JOIN track t ON t.album_id = al.id \
             WHERE al.artist_id IS NOT NULL",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(db_error)?;
        let items = rows
            .iter()
            .map(|row| {
                Ok(ArtistView {
                    id: row.try_get("id").map_err(db_error)?,
                    name: row.try_get("name").map_err(db_error)?,
                    album_count: count(row, "albums")?,
                    track_count: count(row, "tracks")?,
                    cover: row.try_get("cover").map_err(db_error)?,
                })
            })
            .collect::<Result<_, AppError>>()?;
        Ok(Page {
            items,
            total: from_sql(total),
            offset: u64::from(query.offset),
        })
    }

    async fn list_albums(&self, query: &AlbumQuery) -> Result<Page<AlbumView>, AppError> {
        let rows = sqlx::query(albums_select(query))
            .bind(query.artist_id.as_deref())
            .bind(i64::from(query.limit))
            .bind(i64::from(query.offset))
            .fetch_all(&self.pool)
            .await
            .map_err(db_error)?;
        let total: i64 = sqlx::query_scalar(
            "SELECT COUNT(DISTINCT al.id) FROM album al JOIN track t ON t.album_id = al.id \
             WHERE (?1 IS NULL OR al.artist_id = ?1)",
        )
        .bind(query.artist_id.as_deref())
        .fetch_one(&self.pool)
        .await
        .map_err(db_error)?;
        Ok(Page {
            items: rows
                .iter()
                .map(album_from_row)
                .collect::<Result<_, AppError>>()?,
            total: from_sql(total),
            offset: u64::from(query.offset),
        })
    }

    async fn album_detail(&self, album_id: &str) -> Result<Option<AlbumDetailView>, AppError> {
        let Some(album) = sqlx::query(
            "SELECT al.id, al.title, al.year, al.artist_id, ar.name AS artist_name, \
             (SELECT a.hash FROM artwork a \
              WHERE a.album_id = al.id AND a.kind = 'cover' LIMIT 1) AS cover, \
             (SELECT COUNT(*) FROM track t WHERE t.album_id = al.id) AS tracks \
             FROM album al LEFT JOIN artist ar ON ar.id = al.artist_id WHERE al.id = ?1",
        )
        .bind(album_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error)?
        else {
            return Ok(None);
        };
        // Numbered tracks by disc then number; the others after, by title.
        let tracks = sqlx::query(
            "SELECT m.id, m.title, m.duration_ms, t.disc, t.number, ta.name AS artist_name \
             FROM track t JOIN media_item m ON m.id = t.media_item_id \
             LEFT JOIN artist ta ON ta.id = t.artist_id WHERE t.album_id = ?1 \
             ORDER BY t.number IS NULL, COALESCE(t.disc, 1), t.number, m.sort_title, m.id",
        )
        .bind(album_id)
        .fetch_all(&self.pool)
        .await
        .map_err(db_error)?
        .iter()
        .map(|row| {
            let number = |column: &str| -> Result<Option<u32>, AppError> {
                Ok(row
                    .try_get::<Option<i64>, _>(column)
                    .map_err(db_error)?
                    .and_then(|n| u32::try_from(n).ok()))
            };
            Ok(TrackView {
                id: row.try_get("id").map_err(db_error)?,
                disc: number("disc")?,
                number: number("number")?,
                title: row.try_get("title").map_err(db_error)?,
                duration_ms: row
                    .try_get::<Option<i64>, _>("duration_ms")
                    .map_err(db_error)?
                    .map(from_sql),
                artist_name: row.try_get("artist_name").map_err(db_error)?,
            })
        })
        .collect::<Result<Vec<_>, AppError>>()?;
        Ok(Some(AlbumDetailView {
            album: album_from_row(&album)?,
            tracks,
        }))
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
