//! Metadata provider port (ARCHITECTURE §4, "Enrichissement et cache").
//!
//! The port only fetches and describes; it never downloads artwork (images are
//! plain URLs, stored by the artwork store). Retries across restarts belong to
//! the persistent enrichment queue, using `MetadataError::is_retryable`; an
//! adapter may still absorb a short outage itself (MusicBrainz does).
//!
//! `MetadataError` is shared with `MusicMetadataProvider`, so the queue treats
//! both providers the same way.

use async_trait::async_trait;

use crate::{AppError, SecretError, SecretValue};

/// Identifier of a title or person on the provider side (TMDB ids are integers).
pub type ProviderId = u64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Genre {
    pub id: u32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CastMember {
    pub person_id: ProviderId,
    pub name: String,
    pub character: Option<String>,
    /// Billing order, 0 first.
    pub order: u32,
    pub profile_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MovieSummary {
    pub id: ProviderId,
    pub title: String,
    pub original_title: String,
    pub year: Option<i32>,
    pub overview: Option<String>,
    pub poster_url: Option<String>,
    /// Provider popularity, a tie-breaker when ranking candidates.
    pub popularity: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MovieDetails {
    pub id: ProviderId,
    pub title: String,
    pub original_title: String,
    pub overview: Option<String>,
    /// ISO `YYYY-MM-DD`, as given by the provider.
    pub release_date: Option<String>,
    pub year: Option<i32>,
    pub runtime_minutes: Option<u32>,
    pub genres: Vec<Genre>,
    pub poster_url: Option<String>,
    pub backdrop_url: Option<String>,
    pub vote_average: Option<f64>,
    pub cast: Vec<CastMember>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SeriesSummary {
    pub id: ProviderId,
    pub name: String,
    pub original_name: String,
    pub first_air_year: Option<i32>,
    pub overview: Option<String>,
    pub poster_url: Option<String>,
    pub popularity: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SeasonSummary {
    pub number: u32,
    pub name: String,
    pub episode_count: u32,
    pub air_date: Option<String>,
    pub poster_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SeriesDetails {
    pub id: ProviderId,
    pub name: String,
    pub original_name: String,
    pub overview: Option<String>,
    pub first_air_date: Option<String>,
    pub first_air_year: Option<i32>,
    pub genres: Vec<Genre>,
    pub poster_url: Option<String>,
    pub backdrop_url: Option<String>,
    pub vote_average: Option<f64>,
    pub seasons: Vec<SeasonSummary>,
    pub cast: Vec<CastMember>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EpisodeDetails {
    pub number: u32,
    pub name: String,
    pub overview: Option<String>,
    pub air_date: Option<String>,
    pub runtime_minutes: Option<u32>,
    pub still_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SeasonDetails {
    pub series_id: ProviderId,
    pub number: u32,
    pub name: String,
    pub overview: Option<String>,
    pub poster_url: Option<String>,
    pub episodes: Vec<EpisodeDetails>,
}

/// Why a provider call failed. Variants are distinct so that the enrichment
/// queue can tell "stop until the user acts" from "retry later".
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MetadataError {
    /// No key configured (TMDB only): the feature is off, the rest of the product works (C7).
    #[error("Enrichissement désactivé : aucune clé TMDB n'est configurée")]
    Disabled,
    #[error("La clé TMDB est refusée : vérifiez-la dans les réglages")]
    InvalidKey,
    /// Offline, DNS failure, timeout, connection reset.
    #[error("Le fournisseur de métadonnées est injoignable : {0}")]
    Unreachable(String),
    #[error("Le fournisseur de métadonnées limite le nombre de requêtes, nouvel essai plus tard")]
    RateLimited { retry_after_secs: Option<u64> },
    #[error("Introuvable chez le fournisseur de métadonnées")]
    NotFound,
    /// The provider answered with a 5xx.
    #[error("Le fournisseur de métadonnées est en panne (HTTP {0})")]
    Server(u16),
    /// Unexpected status or unparsable body: retrying will not help.
    #[error("Réponse inattendue du fournisseur de métadonnées : {0}")]
    Malformed(String),
    /// The key could not be read from the keyring.
    #[error("Clé TMDB illisible : {0}")]
    Secret(SecretError),
}

impl MetadataError {
    /// Whether the same request may succeed later without user action.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::Unreachable(_) | Self::RateLimited { .. } | Self::Server(_) | Self::Secret(_)
        )
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::Disabled => "metadata_disabled",
            Self::InvalidKey => "metadata_invalid_key",
            Self::Unreachable(_) => "metadata_unreachable",
            Self::RateLimited { .. } => "metadata_rate_limited",
            Self::NotFound => "metadata_not_found",
            Self::Server(_) => "metadata_server_error",
            Self::Malformed(_) => "metadata_malformed",
            Self::Secret(_) => "metadata_secret_unavailable",
        }
    }
}

impl From<MetadataError> for AppError {
    fn from(e: MetadataError) -> Self {
        let err = AppError::new(e.code(), e.to_string());
        match e {
            MetadataError::Disabled => {
                err.with_suggestion("Saisissez une clé API TMDB dans Réglages > Métadonnées.")
            }
            MetadataError::InvalidKey => {
                err.with_suggestion("Saisissez à nouveau la clé API TMDB.")
            }
            MetadataError::Unreachable(_) => err
                .with_suggestion("Vérifiez la connexion réseau : l'enrichissement reprendra seul."),
            _ => err,
        }
    }
}

#[async_trait]
pub trait MetadataProvider: Send + Sync {
    /// Movies matching `title`, best match first. `year` narrows the search.
    async fn search_movies(
        &self,
        title: &str,
        year: Option<i32>,
    ) -> Result<Vec<MovieSummary>, MetadataError>;

    async fn search_series(
        &self,
        title: &str,
        first_air_year: Option<i32>,
    ) -> Result<Vec<SeriesSummary>, MetadataError>;

    async fn movie(&self, id: ProviderId) -> Result<MovieDetails, MetadataError>;

    async fn series(&self, id: ProviderId) -> Result<SeriesDetails, MetadataError>;

    async fn season(
        &self,
        series_id: ProviderId,
        season_number: u32,
    ) -> Result<SeasonDetails, MetadataError>;

    /// Validates a key without storing it (§9, "Test avant enregistrement").
    /// With `None` or a blank candidate, validates the key currently configured;
    /// `Disabled` if there is none.
    async fn check(&self, candidate: Option<&SecretValue>) -> Result<(), MetadataError>;
}
