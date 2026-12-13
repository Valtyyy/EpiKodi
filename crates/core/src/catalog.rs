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
    /// « À vérifier »: recognized from a file name with low confidence.
    pub needs_review: bool,
    pub watched: bool,
    pub favorite: bool,
}

impl MovieView {
    pub fn new(row: MovieRow, review_threshold: f64) -> Self {
        Self {
            needs_review: row.item.needs_review(review_threshold),
            id: row.item.id,
            title: row.item.title,
            year: row.year,
            poster: row.poster_artwork_id,
            watched: row.item.watched,
            favorite: row.item.favorite,
        }
    }
}
