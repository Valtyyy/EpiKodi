//! Persistence ports (ARCHITECTURE §3). The SQLite implementations live in
//! `om-repo`, the in-memory fakes in [`crate::testing`]; both pass the same
//! contract suite ([`crate::testing::contract`]).
//!
//! Conventions shared by every repository:
//! - ids are chosen by the caller, timestamps are stamped by the repository
//!   from its injected [`crate::Clock`], in Unix milliseconds;
//! - errors use the codes [`STORAGE`], [`NOT_FOUND`] and [`CONFLICT`].

mod device;
mod enrichment;
mod extension;
mod library;
mod media;
mod progress;
mod source;

use std::sync::Arc;

pub use device::{DeviceRepository, NewDevice, PairedDevice};
pub use enrichment::{
    EnrichmentJob, EnrichmentRepository, JobOutcome, JobStatus, PARKED_AT_MS, Provider,
};
pub use extension::{ExtensionRecord, ExtensionRepository, ExtensionStatus, NewExtension};
pub use library::{
    AlbumMetadata, AlbumRow, ArtistRow, ArtworkOwner, ArtworkRow, Attached, EpisodeMetadata,
    LibraryRepository, MatchCandidate, MovieMetadata, NewArtwork, NewCandidate, NewCredit,
    NewParent, NewWork, NewWorkKind, SeasonRow, SeriesMetadata, SeriesRow, Work, WorkKind,
};
pub use media::{MediaFile, MediaItem, MediaKind, MediaRepository, NewMediaFile, NewMediaItem};
pub use progress::{PlaybackProgress, ProgressRepository};
pub use source::{NewSource, Source, SourceKind, SourceRepository, SourceUpdate};

use crate::{AppError, SettingsRepository};

/// The storage is unavailable or refused the operation for a technical reason.
pub const STORAGE: &str = "storage";
/// The row, or a row it references, does not exist.
pub const NOT_FOUND: &str = "not_found";
/// A row with the same id or unique key already exists.
pub const CONFLICT: &str = "conflict";

pub fn not_found(what: &str, id: &str) -> AppError {
    AppError::new(NOT_FOUND, format!("{what} introuvable : {id}"))
}

pub fn conflict(what: &str, id: &str) -> AppError {
    AppError::new(CONFLICT, format!("{what} existe déjà : {id}"))
}

/// Every repository of the application, built once at startup over the same
/// database so that cascades between tables hold.
#[derive(Clone)]
pub struct Repositories {
    pub settings: Arc<dyn SettingsRepository>,
    pub sources: Arc<dyn SourceRepository>,
    pub media: Arc<dyn MediaRepository>,
    pub library: Arc<dyn LibraryRepository>,
    pub enrichment: Arc<dyn EnrichmentRepository>,
    pub progress: Arc<dyn ProgressRepository>,
    pub devices: Arc<dyn DeviceRepository>,
    pub extensions: Arc<dyn ExtensionRepository>,
}
