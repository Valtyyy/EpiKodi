use async_trait::async_trait;

use crate::{AppError, ArtworkKind, MediaItem, MediaKind, StoredArtwork};

use super::Provider;

/// A row a recognized file creates, or reuses when one with the same key
/// already exists: a series, an artist, an album.
#[derive(Debug, Clone, PartialEq)]
pub struct NewParent {
    /// Only used when no row has `key`.
    pub id: String,
    /// Dedupe key (`library::keys`). Built from the recognized name, so that
    /// enrichment can rename the row without breaking the next rescan.
    pub key: String,
    pub name: String,
    pub sort_name: String,
    pub year: Option<i32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NewWorkKind {
    Movie {
        year: Option<i32>,
    },
    Episode {
        series: NewParent,
        /// Only used when the series has no season with this number.
        season_id: String,
        season: u32,
        episode: u32,
    },
    Track {
        /// Track artist; may differ from the album artist on a compilation.
        artist: Option<NewParent>,
        album_artist: Option<NewParent>,
        album: Option<NewParent>,
        disc: Option<u32>,
        number: Option<u32>,
    },
}

/// What recognition made of a file: the work it belongs to.
#[derive(Debug, Clone, PartialEq)]
pub struct NewWork {
    pub file_id: String,
    /// Only used when no work has `key`.
    pub item_id: String,
    /// Dedupe key of the work itself: two files with the same key are two
    /// copies of one work.
    pub key: String,
    pub title: String,
    pub sort_title: String,
    pub duration_ms: Option<u64>,
    /// Recognition score; below the review threshold the work is « à vérifier ».
    pub confidence: f64,
    pub kind: NewWorkKind,
}

impl NewWork {
    pub fn media_kind(&self) -> MediaKind {
        match self.kind {
            NewWorkKind::Movie { .. } => MediaKind::Movie,
            NewWorkKind::Episode { .. } => MediaKind::Episode,
            NewWorkKind::Track { .. } => MediaKind::Track,
        }
    }

    /// Provider that enriches the work once created. A track that names no
    /// album or no artist cannot be looked up: it gets no job.
    pub fn provider(&self) -> Option<Provider> {
        match &self.kind {
            NewWorkKind::Movie { .. } | NewWorkKind::Episode { .. } => Some(Provider::Tmdb),
            NewWorkKind::Track {
                album_artist: Some(_),
                album: Some(_),
                ..
            } => Some(Provider::MusicBrainz),
            NewWorkKind::Track { .. } => None,
        }
    }
}

/// What `attach_works` did with one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attached {
    /// A new work, with its enrichment job queued in the same transaction.
    Created(String),
    /// An existing work with the same key.
    Reused(String),
    /// The file's current work has `match_locked`: left as is.
    Locked(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SeriesRow {
    pub id: String,
    pub title: String,
    pub year: Option<i32>,
    pub overview: Option<String>,
    pub tmdb_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SeasonRow {
    pub id: String,
    pub number: u32,
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArtistRow {
    pub id: String,
    pub name: String,
    pub musicbrainz_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlbumRow {
    pub id: String,
    pub title: String,
    pub year: Option<i32>,
    pub musicbrainz_id: Option<String>,
    pub artist: Option<ArtistRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum WorkKind {
    Movie {
        year: Option<i32>,
        original_title: Option<String>,
        overview: Option<String>,
        tmdb_id: Option<u64>,
    },
    Episode {
        series: SeriesRow,
        season: SeasonRow,
        number: u32,
        overview: Option<String>,
        air_date: Option<String>,
    },
    Track {
        artist: Option<ArtistRow>,
        album: Option<AlbumRow>,
        disc: Option<u32>,
        number: Option<u32>,
    },
}

/// A work with what enrichment reads and writes.
#[derive(Debug, Clone, PartialEq)]
pub struct Work {
    pub item: MediaItem,
    pub kind: WorkKind,
    /// Genres of the movie, or of the series of an episode, by name.
    pub genres: Vec<String>,
    /// Cast of the movie, or of the series of an episode, in billing order.
    pub cast: Vec<String>,
}

/// An image already in the `ArtworkStore`, to record on its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewArtwork {
    pub kind: ArtworkKind,
    pub stored: StoredArtwork,
    pub source_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCredit {
    pub tmdb_person_id: u64,
    pub name: String,
    pub character: Option<String>,
    pub order: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MovieMetadata {
    pub tmdb_id: u64,
    pub title: String,
    pub sort_title: String,
    pub original_title: Option<String>,
    pub year: Option<i32>,
    pub overview: Option<String>,
    pub duration_ms: Option<u64>,
    pub genres: Vec<String>,
    pub cast: Vec<NewCredit>,
    pub artwork: Vec<NewArtwork>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SeriesMetadata {
    pub tmdb_id: u64,
    pub title: String,
    pub sort_title: String,
    pub year: Option<i32>,
    pub overview: Option<String>,
    pub genres: Vec<String>,
    pub cast: Vec<NewCredit>,
    pub artwork: Vec<NewArtwork>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EpisodeMetadata {
    /// `None` keeps the recognized title.
    pub title: Option<String>,
    pub overview: Option<String>,
    pub air_date: Option<String>,
    pub duration_ms: Option<u64>,
    pub season_title: Option<String>,
    pub season_artwork: Vec<NewArtwork>,
    /// Still of the episode.
    pub artwork: Vec<NewArtwork>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlbumMetadata {
    pub musicbrainz_id: String,
    pub year: Option<i32>,
    pub artist_musicbrainz_id: Option<String>,
    pub artwork: Vec<NewArtwork>,
}

/// A provider match kept for the manual correction, which then needs no new
/// request.
#[derive(Debug, Clone, PartialEq)]
pub struct NewCandidate {
    pub provider: Provider,
    pub external_id: String,
    pub title: String,
    pub year: Option<i32>,
    /// Between 0 and 1.
    pub score: f64,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchCandidate {
    pub provider: Provider,
    pub external_id: String,
    pub title: String,
    pub year: Option<i32>,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtworkOwner {
    Item(String),
    Series(String),
    Season(String),
    Album(String),
}

/// An `artwork` row. `artwork_id` is the `ArtworkStore` id, what the TV
/// (`artwork://`) and the phone ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtworkRow {
    pub kind: ArtworkKind,
    pub artwork_id: String,
    pub width: u32,
    pub height: u32,
    pub source_url: Option<String>,
}

/// Recognized works and their metadata (ARCHITECTURE §4, §10).
///
/// Every `apply_*` writes in one transaction and only if the work is not
/// `match_locked`: it returns `false` and writes nothing otherwise, so a
/// manual correction made while a job was running is never overwritten.
/// `not_found` if the work does not exist or is of another kind.
#[async_trait]
pub trait LibraryRepository: Send + Sync {
    /// Creates or reuses the work of each file, with its parents (series and
    /// season, artists and album), links the file, and queues the enrichment
    /// job of each created work. All or nothing. A file whose current work is
    /// locked is left untouched. `not_found` if a file does not exist.
    async fn attach_works(&self, works: &[NewWork]) -> Result<Vec<Attached>, AppError>;

    async fn work(&self, item_id: &str) -> Result<Option<Work>, AppError>;

    /// Locks or unlocks a work's match (manual correction). `not_found` if
    /// the work does not exist.
    async fn set_match_locked(&self, item_id: &str, locked: bool) -> Result<(), AppError>;

    async fn apply_movie(&self, item_id: &str, meta: MovieMetadata) -> Result<bool, AppError>;

    /// Writes the series of an episode. If another series already has this
    /// TMDB id, the two were recognized under different names: the episode,
    /// and every later file of its series key, move to that series, and the
    /// emptied series is deleted.
    async fn apply_series(&self, item_id: &str, meta: SeriesMetadata) -> Result<bool, AppError>;

    async fn apply_episode(&self, item_id: &str, meta: EpisodeMetadata) -> Result<bool, AppError>;

    /// Writes the album of a track and its artist's id. An id already held by
    /// another album or artist is left out rather than failing the job.
    async fn apply_album(&self, item_id: &str, meta: AlbumMetadata) -> Result<bool, AppError>;

    /// Replaces the work's candidates of the providers given.
    async fn save_candidates(
        &self,
        item_id: &str,
        candidates: &[NewCandidate],
    ) -> Result<(), AppError>;

    /// Best score first.
    async fn candidates(&self, item_id: &str) -> Result<Vec<MatchCandidate>, AppError>;

    /// Ordered by kind.
    async fn artwork(&self, owner: &ArtworkOwner) -> Result<Vec<ArtworkRow>, AppError>;
}
