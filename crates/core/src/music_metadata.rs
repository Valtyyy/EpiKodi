//! Music metadata port: MusicBrainz for identification, Cover Art Archive for
//! covers (ARCHITECTURE §4, "Enrichissement et cache").
//!
//! Same contract as `MetadataProvider`: it only fetches and describes, covers
//! are plain URLs (downloading and resizing belong to the artwork store), and
//! failures are `MetadataError` so that the enrichment queue handles both
//! providers alike. Ids are MusicBrainz MBIDs (UUID strings).

use async_trait::async_trait;

use crate::MetadataError;

/// An artist as MusicBrainz knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistRef {
    pub id: String,
    /// Canonical name, which may differ from the spelling of the file tags.
    pub name: String,
}

/// A release (one edition of an album) found by a search, best match first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseMatch {
    pub release_id: String,
    /// The album independent of its editions: the stable key for artwork and grouping.
    pub release_group_id: Option<String>,
    pub title: String,
    /// First credited artist.
    pub artist: ArtistRef,
    /// Credit as printed on the sleeve (`A feat. B`).
    pub artist_credit: String,
    /// ISO date truncated to what MusicBrainz knows: `YYYY`, `YYYY-MM` or `YYYY-MM-DD`.
    pub date: Option<String>,
    pub year: Option<i32>,
    pub track_count: Option<u32>,
    /// MusicBrainz relevance, 0 to 100.
    pub score: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseTrack {
    /// 1-based position of the medium (disc).
    pub disc: u32,
    pub number: u32,
    pub title: String,
    pub recording_id: Option<String>,
    pub duration_ms: Option<u64>,
}

/// A release with its track list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseDetails {
    pub release_id: String,
    pub release_group_id: Option<String>,
    pub title: String,
    pub artist: ArtistRef,
    pub artist_credit: String,
    pub date: Option<String>,
    pub year: Option<i32>,
    /// Ordered by disc, then track number.
    pub tracks: Vec<ReleaseTrack>,
}

/// A recording (one song) found by a search, best match first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingMatch {
    pub recording_id: String,
    pub title: String,
    pub artist: ArtistRef,
    pub artist_credit: String,
    pub duration_ms: Option<u64>,
    /// A release carrying the recording, when MusicBrainz gives one.
    pub release_id: Option<String>,
    pub release_group_id: Option<String>,
    pub release_title: Option<String>,
    pub year: Option<i32>,
    pub score: u8,
}

/// Front cover of an album, as URLs to download later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverArt {
    /// Full-size image.
    pub front_url: String,
    /// 500 px side, enough for a grid when present.
    pub thumbnail_url: Option<String>,
}

#[async_trait]
pub trait MusicMetadataProvider: Send + Sync {
    /// Releases matching an artist and an album title, best match first.
    async fn search_releases(
        &self,
        artist: &str,
        album: &str,
    ) -> Result<Vec<ReleaseMatch>, MetadataError>;

    /// Recordings matching an artist and a track title, best match first.
    async fn search_recordings(
        &self,
        artist: &str,
        title: &str,
    ) -> Result<Vec<RecordingMatch>, MetadataError>;

    /// One release with its tracks. `NotFound` for an unknown id.
    async fn release(&self, release_id: &str) -> Result<ReleaseDetails, MetadataError>;

    /// Front cover of a release, else of its release group. `Ok(None)` when no
    /// cover exists: that is a normal outcome, not an error.
    async fn cover_art(
        &self,
        release_id: &str,
        release_group_id: Option<&str>,
    ) -> Result<Option<CoverArt>, MetadataError>;
}
