//! Domain services, ports and events. No Tauri, GTK, libmpv or network dependency.

pub mod artwork;
pub mod audio_tags;
pub mod catalog;
pub mod clock;
pub mod credentials;
pub mod enrichment;
pub mod error;
pub mod events;
pub mod input;
pub mod library;
pub mod metadata;
pub mod music_metadata;
pub mod ping;
pub mod playback;
pub mod player;
pub mod recognition;
pub mod repository;
pub mod scan;
pub mod secrets;
pub mod settings;
pub mod smb_location;
pub mod source;
pub mod source_factory;
pub mod source_registry;
pub mod source_service;
// Fakes are test doubles only: the feature keeps them out of production builds.
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod ui;

pub use artwork::{
    ArtworkError, ArtworkId, ArtworkImage, ArtworkKind, ArtworkStore, InvalidArtworkId,
    StoredArtwork,
};
pub use audio_tags::{AudioTagReader, AudioTags, is_audio};
pub use catalog::{
    AlbumDetailView, AlbumQuery, AlbumSort, AlbumView, ArtistQuery, ArtistView, EpisodeResume,
    EpisodeView, MAX_PAGE_SIZE, MovieFilter, MovieQuery, MovieRow, MovieSort, MovieView,
    NextEpisode, Page, SeasonView, SeriesDetailView, SeriesQuery, SeriesSort, SeriesView,
    SortOrder, TrackView,
};
pub use clock::Clock;
pub use credentials::{CredentialRef, CredentialStore, InvalidCredentialRef};
pub use enrichment::EnrichmentService;
pub use error::AppError;
pub use events::{AppEvent, EventBus};
pub use input::{InputAction, InputService};
pub use library::{LibraryService, RecognitionReport};
pub use metadata::{
    CastMember, EpisodeDetails, Genre, MetadataError, MetadataProvider, MovieDetails, MovieSummary,
    ProviderId, SeasonDetails, SeasonSummary, SeriesDetails, SeriesSummary,
};
pub use music_metadata::{
    ArtistRef, CoverArt, MusicMetadataProvider, RecordingMatch, ReleaseDetails, ReleaseMatch,
    ReleaseTrack,
};
pub use ping::{PingReply, PingService};
pub use playback::{
    MIN_RESUME_MS, PROGRESS_SAVE_INTERVAL_MS, PlaybackService, PlaybackState, PlaybackStatus,
    SeekTo, StreamGateway, UI_PROGRESS_INTERVAL, WATCHED_PERCENT,
};
pub use player::{
    EndReason, LoadId, PlayTarget, PlayerCommand, PlayerEngine, PlayerError, PlayerEvent,
};
pub use recognition::{
    DEFAULT_REVIEW_THRESHOLD, Guess, Recognition, is_video, recognize, year_from_unix_ms,
};
pub use repository::{
    AlbumMetadata, AlbumRow, ArtistRow, ArtworkOwner, ArtworkRow, Attached, DeviceRepository,
    EnrichmentJob, EnrichmentRepository, EpisodeMetadata, ExtensionRecord, ExtensionRepository,
    ExtensionStatus, JobOutcome, JobStatus, LibraryRepository, MatchCandidate, MediaFile,
    MediaItem, MediaKind, MediaRepository, MovieMetadata, NewArtwork, NewCandidate, NewCredit,
    NewDevice, NewExtension, NewMediaFile, NewMediaItem, NewParent, NewSource, NewWork,
    NewWorkKind, PARKED_AT_MS, PairedDevice, PlaybackProgress, ProgressRepository, Provider,
    Repositories, SeasonRow, SeriesMetadata, SeriesRow, Source, SourceKind, SourceRepository,
    SourceUpdate, Work, WorkKind,
};
pub use scan::{ScanChange, ScanError, ScanPlan, ScanReport, ScanService};
pub use secrets::{
    SecretError, SecretKey, SecretSource, SecretState, SecretStatus, SecretStore, SecretValue,
};
pub use settings::{
    ApplyMoment, Environment, SettingChange, SettingDescriptor, SettingEntry, SettingKind,
    SettingSource, SettingValue, SettingWarning, Settings, SettingsMeta, SettingsPatch,
    SettingsRepository, SettingsService, SettingsSnapshot, SettingsView, env_var_name,
};
pub use smb_location::{InvalidSmbField, InvalidSmbLocation, SmbField, SmbFields, SmbLocation};
pub use source::{
    EntryRef, PlaybackLocator, SourceEntry, SourceError, SourceHealth, SourceProvider,
};
pub use source_factory::{ProviderCredential, SourceProviderFactory};
pub use source_registry::{HealthPolicy, SourceRegistry, SourceStatus};
pub use source_service::{
    ConnectionStatus, ConnectionTest, SourceDraft, SourceService, SourceSettings, SourceType,
    SourceView,
};
pub use ui::{UiBridge, UiEvent};
