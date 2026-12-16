//! Read side of the library (ARCHITECTURE §8, « Parcours »): the queries the
//! TV and the phone send, and the views they get back.
//!
//! Everything here reads what the scan and enrichment already wrote. A query
//! never reaches a provider or a source (C6): browsing works offline, and a
//! source that is down does not make its works disappear.
//!
//! Series and albums (#69, #70) add their own query and view next to the
//! movie ones, and reuse [`Page`], [`SortOrder`] and [`MAX_PAGE_SIZE`].

use serde::{Deserialize, Serialize};

use crate::MediaItem;

/// Most rows a page may hold, whatever the caller asks for: a page is built
/// in memory and sent over IPC in one piece.
pub const MAX_PAGE_SIZE: u32 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum SortOrder {
    #[default]
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum MovieSort {
    /// By `sort_title`: lowercase, without a leading article.
    #[default]
    Title,
    /// By release year; movies with no year come last in either order.
    Year,
    /// By the date the work entered the library.
    Added,
    /// By the last time playback stored a resume position: what « Reprendre »
    /// lists first. Works never played come last in either order.
    LastPlayed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum MovieFilter {
    #[default]
    All,
    /// Only the works flagged « à vérifier » (`MediaItem::needs_review`).
    NeedsReview,
    /// Only the works started and not finished: a stored resume position and
    /// not watched. The home screen's « Reprendre » row.
    InProgress,
}

/// What the movie grid asks for. `order` applies to `sort` alone: ties always
/// fall back to title then id, so a page boundary never shuffles rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct MovieQuery {
    #[serde(default)]
    pub sort: MovieSort,
    #[serde(default)]
    pub order: SortOrder,
    #[serde(default)]
    pub filter: MovieFilter,
    /// Clamped to `1..=MAX_PAGE_SIZE` by the service.
    pub limit: u32,
    #[serde(default)]
    pub offset: u32,
}

/// One page of a listing, and how many rows the whole listing has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Rows of the whole listing, with the same filter, not only this page.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub offset: u64,
}

impl<T> Page<T> {
    pub fn map<U>(self, f: impl FnMut(T) -> U) -> Page<U> {
        Page {
            items: self.items.into_iter().map(f).collect(),
            total: self.total,
            offset: self.offset,
        }
    }
}

/// A movie as the repository reads it for a listing.
#[derive(Debug, Clone, PartialEq)]
pub struct MovieRow {
    pub item: MediaItem,
    pub year: Option<i32>,
    /// `ArtworkStore` id of the poster, if one was downloaded.
    pub poster_artwork_id: Option<String>,
    /// `ArtworkStore` id of the backdrop, if one was downloaded.
    pub backdrop_artwork_id: Option<String>,
    pub overview: Option<String>,
    /// Stored resume position, from the playback progress table.
    pub position_ms: Option<u64>,
}

/// A movie card of the grid.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct MovieView {
    pub id: String,
    pub title: String,
    pub year: Option<i32>,
    /// Id for `artwork://`; `None` while no poster is stored.
    pub poster: Option<String>,
    /// Id for `artwork://` of the wide still behind the home billboard.
    pub backdrop: Option<String>,
    pub overview: Option<String>,
    /// « À vérifier »: recognized from a file name with low confidence.
    pub needs_review: bool,
    pub watched: bool,
    pub favorite: bool,
    /// `None` when playback never started, or was reset.
    pub resume: Option<EpisodeResume>,
}

impl MovieView {
    pub fn new(row: MovieRow, review_threshold: f64) -> Self {
        Self {
            needs_review: row.item.needs_review(review_threshold),
            resume: row.position_ms.map(|position_ms| EpisodeResume {
                position_ms,
                duration_ms: row.item.duration_ms,
            }),
            id: row.item.id,
            title: row.item.title,
            year: row.year,
            poster: row.poster_artwork_id,
            backdrop: row.backdrop_artwork_id,
            overview: row.overview,
            watched: row.item.watched,
            favorite: row.item.favorite,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum SeriesSort {
    /// By `sort_title`: lowercase, without a leading article.
    #[default]
    Title,
    /// By the date the series' first episode entered the library.
    Added,
}

/// What the series grid asks for. Ties fall back to title then id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct SeriesQuery {
    #[serde(default)]
    pub sort: SeriesSort,
    #[serde(default)]
    pub order: SortOrder,
    /// Clamped to `1..=MAX_PAGE_SIZE` by the service.
    pub limit: u32,
    #[serde(default)]
    pub offset: u32,
}

/// A series card of the grid. A series with no episode left is not listed.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct SeriesView {
    pub id: String,
    pub title: String,
    pub year: Option<i32>,
    /// Id for `artwork://`; `None` while no poster is stored.
    pub poster: Option<String>,
    /// Id for `artwork://` of the wide still behind the home billboard.
    pub backdrop: Option<String>,
    pub overview: Option<String>,
    pub season_count: u32,
    pub episode_count: u32,
    pub unwatched_count: u32,
    /// « À vérifier »: at least one of its episodes is.
    pub needs_review: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct SeasonView {
    pub id: String,
    pub number: u32,
    pub title: Option<String>,
    pub poster: Option<String>,
    pub episode_count: u32,
    pub unwatched_count: u32,
}

/// Where to resume a series: the unwatched episode left off most recently, or
/// else the first one not watched yet, in watching order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct NextEpisode {
    pub season_id: String,
    /// The playable id.
    pub media_item_id: String,
}

/// A series and its seasons. Season 0 (specials) comes last, and is only the
/// next episode when nothing else is left to watch, unless one was left off.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct SeriesDetailView {
    pub id: String,
    pub title: String,
    pub year: Option<i32>,
    pub overview: Option<String>,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub seasons: Vec<SeasonView>,
    /// `None` when every episode is watched.
    pub next_episode: Option<NextEpisode>,
}

/// Where a started work (movie or episode) stands, from the playback progress table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct EpisodeResume {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub position_ms: u64,
    /// `None` while the file's duration is unknown: no bar can be drawn.
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct EpisodeView {
    /// The `media_item` id: what playback is asked for.
    pub id: String,
    pub number: u32,
    pub title: String,
    pub overview: Option<String>,
    /// Id for `artwork://` of the episode's still.
    pub still: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub duration_ms: Option<u64>,
    pub watched: bool,
    pub needs_review: bool,
    /// `None` when playback never started, or was reset.
    pub resume: Option<EpisodeResume>,
}

/// What the artist grid asks for: by name only. Ties fall back to the id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct ArtistQuery {
    #[serde(default)]
    pub order: SortOrder,
    /// Clamped to `1..=MAX_PAGE_SIZE` by the service.
    pub limit: u32,
    #[serde(default)]
    pub offset: u32,
}

/// An artist card. Only album artists with at least one track are listed:
/// tracks outside an album, and compilations, are reached through the albums.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct ArtistView {
    pub id: String,
    pub name: String,
    pub album_count: u32,
    pub track_count: u32,
    /// Id for `artwork://`: the cover of the artist's first album (by title) that has one.
    pub cover: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum AlbumSort {
    /// By `sort_title`: lowercase, without a leading article.
    #[default]
    Title,
    /// By release year; albums with no year come last in either order.
    Year,
}

/// What the album grid asks for. `artist_id` keeps the albums of one artist.
/// Ties fall back to title then id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct AlbumQuery {
    #[serde(default)]
    pub artist_id: Option<String>,
    #[serde(default)]
    pub sort: AlbumSort,
    #[serde(default)]
    pub order: SortOrder,
    /// Clamped to `1..=MAX_PAGE_SIZE` by the service.
    pub limit: u32,
    #[serde(default)]
    pub offset: u32,
}

/// An album card. An album with no track left is not listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct AlbumView {
    pub id: String,
    pub title: String,
    pub year: Option<i32>,
    /// Id for `artwork://`; `None` while no cover is stored.
    pub cover: Option<String>,
    pub track_count: u32,
    /// `None` for a compilation.
    pub artist_id: Option<String>,
    pub artist_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct TrackView {
    /// The `media_item` id: what playback is asked for.
    pub id: String,
    pub disc: Option<u32>,
    pub number: Option<u32>,
    pub title: String,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub duration_ms: Option<u64>,
    /// The track's own artist, which differs from the album's on a compilation.
    pub artist_name: Option<String>,
}

/// An album and its tracks: by disc then number, tracks without a number
/// after the others, by title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct AlbumDetailView {
    pub album: AlbumView,
    pub tracks: Vec<TrackView>,
}
