//! `MetadataProvider` over the TMDB v3 API.
//!
//! Auth: TMDB accepts two credentials. The "API Read Access Token" (a JWT) goes
//! in an `Authorization: Bearer` header, which keeps it out of URLs. The classic
//! 32-character "API Key" can only be sent as the `api_key` query parameter.
//! Users paste either one in the same field, so both are supported, chosen from
//! the shape of the value. Every transport error is stripped of its URL
//! (`without_url`) before being looked at, so a key never reaches a log or a
//! message.
//!
//! The key is resolved at each call (env, then keyring), so saving it in the
//! settings enables enrichment without a restart (C7).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use om_core::{
    CastMember, Environment, EpisodeDetails, Genre, MetadataError, MetadataProvider, MovieDetails,
    MovieSummary, ProviderId, SeasonDetails, SeasonSummary, SecretKey, SecretStore, SecretValue,
    SeriesDetails, SeriesSummary, SettingsView,
};
use reqwest::{RequestBuilder, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;

const DEFAULT_BASE_URL: &str = "https://api.themoviedb.org/3";
/// Image CDN of TMDB; sizes are the fixed steps it documents per image kind.
const IMAGE_BASE_URL: &str = "https://image.tmdb.org/t/p";
const POSTER_SIZE: &str = "w500";
const BACKDROP_SIZE: &str = "w1280";
const PROFILE_SIZE: &str = "w185";
const STILL_SIZE: &str = "w300";
const USER_AGENT: &str = concat!("open-mosaik/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, thiserror::Error)]
#[error("client HTTP TMDB impossible à créer : {0}")]
pub struct TmdbInitError(String);

#[derive(Clone)]
pub struct TmdbProvider {
    client: reqwest::Client,
    base_url: String,
    secrets: Arc<dyn SecretStore>,
    env: Arc<dyn Environment>,
    settings: SettingsView,
}

impl TmdbProvider {
    pub fn new(
        secrets: Arc<dyn SecretStore>,
        env: Arc<dyn Environment>,
        settings: SettingsView,
    ) -> Result<Self, TmdbInitError> {
        Self::with_base_url(DEFAULT_BASE_URL, secrets, env, settings)
    }

    /// For tests against a local server, and for a proxy.
    pub fn with_base_url(
        base_url: &str,
        secrets: Arc<dyn SecretStore>,
        env: Arc<dyn Environment>,
        settings: SettingsView,
    ) -> Result<Self, TmdbInitError> {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .build()
            .map_err(|e| TmdbInitError(e.without_url().to_string()))?;
        Ok(Self {
            client,
            base_url: base_url.trim_end_matches('/').to_owned(),
            secrets,
            env,
            settings,
        })
    }

    /// Env wins over the keyring, like `SettingsService::secret`.
    async fn configured_key(&self) -> Result<SecretValue, MetadataError> {
        let key = SecretKey::TmdbApiKey;
        if let Some(value) = self
            .env
            .var(key.env_var())
            .map(SecretValue::new)
            .filter(|v| !v.is_empty())
        {
            return Ok(value);
        }
        match self.secrets.get(key).await {
            Ok(Some(value)) if !value.is_empty() => Ok(value),
            Ok(_) => Err(MetadataError::Disabled),
            Err(e) => Err(MetadataError::Secret(e)),
        }
    }

    /// `extra` is the endpoint query; language and region come from the settings.
    async fn get<T: DeserializeOwned>(
        &self,
        key: &SecretValue,
        path: &str,
        extra: &[(&str, String)],
        with_region: bool,
    ) -> Result<T, MetadataError> {
        let settings = self.settings.current();
        let mut query: Vec<(&str, String)> = vec![("language", settings.metadata_language.clone())];
        if with_region {
            query.push(("region", settings.metadata_region.clone()));
        }
        query.extend(extra.iter().cloned());
        let request = authenticate(self.client.get(format!("{}{path}", self.base_url)), key)
            .query(&query)
            .timeout(Duration::from_millis(u64::from(
                settings.network_timeout_ms,
            )));

        let response = request.send().await.map_err(transport_error)?;
        let status = response.status();
        if !status.is_success() {
            return Err(status_error(status, &response));
        }
        let body = response.bytes().await.map_err(transport_error)?;
        serde_json::from_slice(&body).map_err(|e| MetadataError::Malformed(e.to_string()))
    }
}

fn authenticate(request: RequestBuilder, key: &SecretValue) -> RequestBuilder {
    let value = key.expose().trim();
    // A v4 read access token is a JWT: `header.payload.signature`, header in base64 JSON.
    if value.starts_with("eyJ") && value.matches('.').count() == 2 {
        request.bearer_auth(value)
    } else {
        request.query(&[("api_key", value)])
    }
}

fn transport_error(error: reqwest::Error) -> MetadataError {
    let error = error.without_url();
    let reason = if error.is_timeout() {
        "délai dépassé"
    } else if error.is_connect() {
        "connexion impossible"
    } else {
        "erreur réseau"
    };
    MetadataError::Unreachable(reason.to_owned())
}

fn status_error(status: StatusCode, response: &reqwest::Response) -> MetadataError {
    match status {
        StatusCode::UNAUTHORIZED => MetadataError::InvalidKey,
        StatusCode::NOT_FOUND => MetadataError::NotFound,
        StatusCode::TOO_MANY_REQUESTS => MetadataError::RateLimited {
            retry_after_secs: response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse().ok()),
        },
        s if s.is_server_error() => MetadataError::Server(s.as_u16()),
        s => MetadataError::Malformed(format!("HTTP {}", s.as_u16())),
    }
}

#[async_trait]
impl MetadataProvider for TmdbProvider {
    async fn search_movies(
        &self,
        title: &str,
        year: Option<i32>,
    ) -> Result<Vec<MovieSummary>, MetadataError> {
        let key = self.configured_key().await?;
        if title.trim().is_empty() {
            return Ok(Vec::new());
        }
        let mut extra = vec![
            ("query", title.trim().to_owned()),
            ("include_adult", "false".to_owned()),
        ];
        if let Some(year) = year {
            extra.push(("year", year.to_string()));
        }
        let page: Page<MovieHit> = self.get(&key, "/search/movie", &extra, true).await?;
        Ok(page
            .results
            .into_iter()
            .map(MovieHit::into_domain)
            .collect())
    }

    async fn search_series(
        &self,
        title: &str,
        first_air_year: Option<i32>,
    ) -> Result<Vec<SeriesSummary>, MetadataError> {
        let key = self.configured_key().await?;
        if title.trim().is_empty() {
            return Ok(Vec::new());
        }
        let mut extra = vec![
            ("query", title.trim().to_owned()),
            ("include_adult", "false".to_owned()),
        ];
        if let Some(year) = first_air_year {
            extra.push(("first_air_date_year", year.to_string()));
        }
        let page: Page<SeriesHit> = self.get(&key, "/search/tv", &extra, false).await?;
        Ok(page
            .results
            .into_iter()
            .map(SeriesHit::into_domain)
            .collect())
    }

    async fn movie(&self, id: ProviderId) -> Result<MovieDetails, MetadataError> {
        let key = self.configured_key().await?;
        let extra = [("append_to_response", "credits".to_owned())];
        let dto: MovieDto = self
            .get(&key, &format!("/movie/{id}"), &extra, false)
            .await?;
        Ok(dto.into_domain())
    }

    async fn series(&self, id: ProviderId) -> Result<SeriesDetails, MetadataError> {
        let key = self.configured_key().await?;
        let extra = [("append_to_response", "credits".to_owned())];
        let dto: SeriesDto = self.get(&key, &format!("/tv/{id}"), &extra, false).await?;
        Ok(dto.into_domain())
    }

    async fn season(
        &self,
        series_id: ProviderId,
        season_number: u32,
    ) -> Result<SeasonDetails, MetadataError> {
        let key = self.configured_key().await?;
        let path = format!("/tv/{series_id}/season/{season_number}");
        let dto: SeasonDto = self.get(&key, &path, &[], false).await?;
        Ok(dto.into_domain(series_id))
    }

    async fn check(&self, candidate: Option<&SecretValue>) -> Result<(), MetadataError> {
        let key = match candidate.filter(|k| !k.is_empty()) {
            Some(key) => key.clone(),
            None => self.configured_key().await?,
        };
        // `/authentication` answers 200 for both credential kinds and 401 otherwise.
        let _: serde::de::IgnoredAny = self.get(&key, "/authentication", &[], false).await?;
        Ok(())
    }
}

// Wire types. Missing or null fields are common in TMDB data, hence the defaults.

#[derive(Deserialize)]
struct Page<T> {
    #[serde(default = "Vec::new")]
    results: Vec<T>,
}

#[derive(Deserialize)]
struct GenreDto {
    id: u32,
    name: String,
}

#[derive(Deserialize, Default)]
struct CreditsDto {
    #[serde(default)]
    cast: Vec<CastDto>,
}

#[derive(Deserialize)]
struct CastDto {
    id: ProviderId,
    name: String,
    character: Option<String>,
    #[serde(default)]
    order: u32,
    profile_path: Option<String>,
}

#[derive(Deserialize)]
struct MovieHit {
    id: ProviderId,
    #[serde(default)]
    title: String,
    #[serde(default)]
    original_title: String,
    release_date: Option<String>,
    overview: Option<String>,
    poster_path: Option<String>,
    #[serde(default)]
    popularity: f64,
}

#[derive(Deserialize)]
struct SeriesHit {
    id: ProviderId,
    #[serde(default)]
    name: String,
    #[serde(default)]
    original_name: String,
    first_air_date: Option<String>,
    overview: Option<String>,
    poster_path: Option<String>,
    #[serde(default)]
    popularity: f64,
}

#[derive(Deserialize)]
struct MovieDto {
    id: ProviderId,
    #[serde(default)]
    title: String,
    #[serde(default)]
    original_title: String,
    overview: Option<String>,
    release_date: Option<String>,
    runtime: Option<u32>,
    #[serde(default)]
    genres: Vec<GenreDto>,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
    vote_average: Option<f64>,
    #[serde(default)]
    credits: CreditsDto,
}

#[derive(Deserialize)]
struct SeasonSummaryDto {
    season_number: u32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    episode_count: u32,
    air_date: Option<String>,
    poster_path: Option<String>,
}

#[derive(Deserialize)]
struct SeriesDto {
    id: ProviderId,
    #[serde(default)]
    name: String,
    #[serde(default)]
    original_name: String,
    overview: Option<String>,
    first_air_date: Option<String>,
    #[serde(default)]
    genres: Vec<GenreDto>,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
    vote_average: Option<f64>,
    #[serde(default)]
    seasons: Vec<SeasonSummaryDto>,
    #[serde(default)]
    credits: CreditsDto,
}

#[derive(Deserialize)]
struct EpisodeDto {
    episode_number: u32,
    #[serde(default)]
    name: String,
    overview: Option<String>,
    air_date: Option<String>,
    runtime: Option<u32>,
    still_path: Option<String>,
}

#[derive(Deserialize)]
struct SeasonDto {
    season_number: u32,
    #[serde(default)]
    name: String,
    overview: Option<String>,
    poster_path: Option<String>,
    #[serde(default)]
    episodes: Vec<EpisodeDto>,
}

/// TMDB sends `""` for unknown text and dates.
fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

fn year_of(date: Option<&str>) -> Option<i32> {
    date?.get(..4)?.parse().ok()
}

fn image(path: Option<String>, size: &str) -> Option<String> {
    let path = non_empty(path)?;
    Some(format!(
        "{IMAGE_BASE_URL}/{size}/{}",
        path.trim_start_matches('/')
    ))
}

fn genres(dtos: Vec<GenreDto>) -> Vec<Genre> {
    dtos.into_iter()
        .map(|g| Genre {
            id: g.id,
            name: g.name,
        })
        .collect()
}

fn cast(credits: CreditsDto) -> Vec<CastMember> {
    let mut cast: Vec<CastMember> = credits
        .cast
        .into_iter()
        .map(|c| CastMember {
            person_id: c.id,
            name: c.name,
            character: non_empty(c.character),
            order: c.order,
            profile_url: image(c.profile_path, PROFILE_SIZE),
        })
        .collect();
    cast.sort_by_key(|c| c.order);
    cast
}

impl MovieHit {
    fn into_domain(self) -> MovieSummary {
        let release = non_empty(self.release_date);
        MovieSummary {
            id: self.id,
            year: year_of(release.as_deref()),
            title: self.title,
            original_title: self.original_title,
            overview: non_empty(self.overview),
            poster_url: image(self.poster_path, POSTER_SIZE),
            popularity: self.popularity,
        }
    }
}

impl SeriesHit {
    fn into_domain(self) -> SeriesSummary {
        let first_air = non_empty(self.first_air_date);
        SeriesSummary {
            id: self.id,
            first_air_year: year_of(first_air.as_deref()),
            name: self.name,
            original_name: self.original_name,
            overview: non_empty(self.overview),
            poster_url: image(self.poster_path, POSTER_SIZE),
            popularity: self.popularity,
        }
    }
}

impl MovieDto {
    fn into_domain(self) -> MovieDetails {
        let release = non_empty(self.release_date);
        MovieDetails {
            id: self.id,
            year: year_of(release.as_deref()),
            release_date: release,
            title: self.title,
            original_title: self.original_title,
            overview: non_empty(self.overview),
            runtime_minutes: self.runtime.filter(|m| *m > 0),
            genres: genres(self.genres),
            poster_url: image(self.poster_path, POSTER_SIZE),
            backdrop_url: image(self.backdrop_path, BACKDROP_SIZE),
            vote_average: self.vote_average,
            cast: cast(self.credits),
        }
    }
}

impl SeriesDto {
    fn into_domain(self) -> SeriesDetails {
        let first_air = non_empty(self.first_air_date);
        SeriesDetails {
            id: self.id,
            first_air_year: year_of(first_air.as_deref()),
            first_air_date: first_air,
            name: self.name,
            original_name: self.original_name,
            overview: non_empty(self.overview),
            genres: genres(self.genres),
            poster_url: image(self.poster_path, POSTER_SIZE),
            backdrop_url: image(self.backdrop_path, BACKDROP_SIZE),
            vote_average: self.vote_average,
            seasons: self
                .seasons
                .into_iter()
                .map(|s| SeasonSummary {
                    number: s.season_number,
                    name: s.name,
                    episode_count: s.episode_count,
                    air_date: non_empty(s.air_date),
                    poster_url: image(s.poster_path, POSTER_SIZE),
                })
                .collect(),
            cast: cast(self.credits),
        }
    }
}

impl SeasonDto {
    fn into_domain(self, series_id: ProviderId) -> SeasonDetails {
        SeasonDetails {
            series_id,
            number: self.season_number,
            name: self.name,
            overview: non_empty(self.overview),
            poster_url: image(self.poster_path, POSTER_SIZE),
            episodes: self
                .episodes
                .into_iter()
                .map(|e| EpisodeDetails {
                    number: e.episode_number,
                    name: e.name,
                    overview: non_empty(e.overview),
                    air_date: non_empty(e.air_date),
                    runtime_minutes: e.runtime.filter(|m| *m > 0),
                    still_url: image(e.still_path, STILL_SIZE),
                })
                .collect(),
        }
    }
}
