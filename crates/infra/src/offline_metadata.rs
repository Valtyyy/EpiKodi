//! Stand-in for a metadata provider whose HTTP client could not be built (no
//! TLS roots, for instance), like `FileArtworkStore::offline`: the app starts
//! without enrichment rather than not at all (§9). Every call answers a
//! retryable `Unreachable`, so the queue keeps its jobs for a later start.

use async_trait::async_trait;
use om_core::{
    CoverArt, MetadataError, MetadataProvider, MovieDetails, MovieSummary, MusicMetadataProvider,
    ProviderId, RecordingMatch, ReleaseDetails, ReleaseMatch, SeasonDetails, SecretValue,
    SeriesDetails, SeriesSummary,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct OfflineMetadataProvider;

fn unavailable<T>() -> Result<T, MetadataError> {
    Err(MetadataError::Unreachable(
        "client HTTP indisponible".into(),
    ))
}

#[async_trait]
impl MetadataProvider for OfflineMetadataProvider {
    async fn search_movies(
        &self,
        _: &str,
        _: Option<i32>,
    ) -> Result<Vec<MovieSummary>, MetadataError> {
        unavailable()
    }

    async fn search_series(
        &self,
        _: &str,
        _: Option<i32>,
    ) -> Result<Vec<SeriesSummary>, MetadataError> {
        unavailable()
    }

    async fn movie(&self, _: ProviderId) -> Result<MovieDetails, MetadataError> {
        unavailable()
    }

    async fn series(&self, _: ProviderId) -> Result<SeriesDetails, MetadataError> {
        unavailable()
    }

    async fn season(&self, _: ProviderId, _: u32) -> Result<SeasonDetails, MetadataError> {
        unavailable()
    }

    async fn check(&self, _: Option<&SecretValue>) -> Result<(), MetadataError> {
        unavailable()
    }
}

#[async_trait]
impl MusicMetadataProvider for OfflineMetadataProvider {
    async fn search_releases(&self, _: &str, _: &str) -> Result<Vec<ReleaseMatch>, MetadataError> {
        unavailable()
    }

    async fn search_recordings(
        &self,
        _: &str,
        _: &str,
    ) -> Result<Vec<RecordingMatch>, MetadataError> {
        unavailable()
    }

    async fn release(&self, _: &str) -> Result<ReleaseDetails, MetadataError> {
        unavailable()
    }

    async fn cover_art(&self, _: &str, _: Option<&str>) -> Result<Option<CoverArt>, MetadataError> {
        unavailable()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn every_call_is_a_retryable_outage() {
        let offline = OfflineMetadataProvider;
        let movie = offline.search_movies("Alien", None).await.unwrap_err();
        let album = offline.search_releases("A", "B").await.unwrap_err();
        assert!(movie.is_retryable() && album.is_retryable());
    }
}
