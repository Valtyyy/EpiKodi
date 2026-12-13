use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{
    AlbumDetailView, AlbumQuery, AlbumView, AppError, ArtistQuery, ArtistView, AudioTags,
    EpisodeView, MovieQuery, MovieRow, Page, SeriesDetailView, SeriesQuery, SeriesView,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum MediaKind {
    Movie,
    Episode,
    Track,
}

/// A recognized work. Progress and favorites hang on it, not on the file, so
/// that they survive a file going missing then coming back.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaItem {
    pub id: String,
    pub kind: MediaKind,
    pub title: String,
    pub sort_title: String,
    pub duration_ms: Option<u64>,
    pub match_locked: bool,
    pub match_confidence: Option<f64>,
    pub favorite: bool,
    pub watched: bool,
    pub added_at_ms: u64,
    pub updated_at_ms: u64,
}

impl MediaItem {
    /// « À vérifier »: recognized with a confidence below `threshold`, and not
    /// confirmed by hand since. A work with no score was not recognized from a
    /// file name and has nothing to check.
    pub fn needs_review(&self, threshold: f64) -> bool {
        !self.match_locked && self.match_confidence.is_some_and(|c| c < threshold)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NewMediaItem {
    pub id: String,
    pub kind: MediaKind,
    pub title: String,
    pub sort_title: String,
    pub duration_ms: Option<u64>,
}

/// A file as last seen on its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaFile {
    pub id: String,
    pub source_id: String,
    pub media_item_id: Option<String>,
    /// Same value as the provider's `EntryRef`.
    pub rel_path: String,
    pub size: u64,
    pub mtime_ms: u64,
    /// Generation of the last scan that saw the file.
    pub generation: u64,
    /// Set when a complete scan no longer saw the file; cleared when it is seen again.
    pub missing_since_ms: Option<u64>,
    /// Tags of this version of the file are stored (`audio_tags`). False for
    /// a video, and for an audio file the scan has yet to read.
    pub has_audio_tags: bool,
}

/// A file seen by a scan. `id` is only used if the path is new to the source:
/// an existing row keeps its id and its link to a work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMediaFile {
    pub id: String,
    pub rel_path: String,
    pub size: u64,
    pub mtime_ms: u64,
    /// `Some` replaces the stored tags. `None` keeps them if size and mtime are
    /// unchanged, and drops them otherwise: they described an older version.
    pub audio_tags: Option<AudioTags>,
}

#[async_trait]
pub trait MediaRepository: Send + Sync {
    /// Files of a source ordered by path, missing ones included.
    async fn list_files(&self, source_id: &str) -> Result<Vec<MediaFile>, AppError>;

    /// Records files seen by the scan of `generation`, with their audio tags,
    /// all or none. A file seen again loses its `missing_since`. `not_found`
    /// if the source does not exist.
    async fn upsert_files(
        &self,
        source_id: &str,
        generation: u64,
        files: &[NewMediaFile],
    ) -> Result<(), AppError>;

    /// First step of a deletion: stamps `missing_since` on the given files of
    /// the source, all or none. Ids of another source, unknown or already
    /// missing are ignored, so a first date is kept. The scan passes exactly
    /// the files a complete listing no longer saw (C6). Returns the number of
    /// files newly marked.
    async fn mark_missing(&self, source_id: &str, file_ids: &[String]) -> Result<u64, AppError>;

    /// Second step: deletes the source's files missing since `cutoff_ms` or
    /// earlier. Scoped to one source so that it never races the scan of
    /// another, which may be about to restore one of its files. Returns the
    /// number of files deleted.
    async fn purge_missing(&self, source_id: &str, cutoff_ms: u64) -> Result<u64, AppError>;

    /// Files linked to a work, missing ones included, ordered by source then
    /// path. Empty if the work has none or does not exist.
    async fn list_item_files(&self, item_id: &str) -> Result<Vec<MediaFile>, AppError>;

    /// Stored tags of a file, `None` if it has none or does not exist.
    async fn audio_tags(&self, file_id: &str) -> Result<Option<AudioTags>, AppError>;

    async fn insert_item(&self, item: NewMediaItem) -> Result<MediaItem, AppError>;
    async fn get_item(&self, id: &str) -> Result<Option<MediaItem>, AppError>;
    /// Attaches a file to a work. `not_found` if either does not exist.
    async fn link_file(&self, file_id: &str, item_id: &str) -> Result<(), AppError>;

    /// Marks a work watched or not. `not_found` if it does not exist.
    async fn set_watched(&self, item_id: &str, watched: bool) -> Result<(), AppError>;

    /// One page of movies, read from the database only. `review_threshold`
    /// decides which works the `NeedsReview` filter keeps (`MediaItem::needs_review`).
    /// Ties of the sort fall back to title then id, so pages never overlap.
    async fn list_movies(
        &self,
        query: &MovieQuery,
        review_threshold: f64,
    ) -> Result<Page<MovieRow>, AppError>;

    /// One page of series that still have an episode. `review_threshold`
    /// decides which ones are flagged. Ties fall back to title then id.
    async fn list_series(
        &self,
        query: &SeriesQuery,
        review_threshold: f64,
    ) -> Result<Page<SeriesView>, AppError>;

    /// A series with its seasons (specials last) and the episode to resume.
    /// `None` if the series does not exist.
    async fn series_detail(&self, series_id: &str) -> Result<Option<SeriesDetailView>, AppError>;

    /// The episodes of a season by number, each with its playback progress.
    /// `not_found` if the season does not exist.
    async fn list_episodes(
        &self,
        season_id: &str,
        review_threshold: f64,
    ) -> Result<Vec<EpisodeView>, AppError>;

    /// One page of album artists that still have a track, by name.
    async fn list_artists(&self, query: &ArtistQuery) -> Result<Page<ArtistView>, AppError>;

    /// One page of albums that still have a track, optionally those of one
    /// artist.
    async fn list_albums(&self, query: &AlbumQuery) -> Result<Page<AlbumView>, AppError>;

    /// An album with its tracks. `None` if the album does not exist.
    async fn album_detail(&self, album_id: &str) -> Result<Option<AlbumDetailView>, AppError>;
}
