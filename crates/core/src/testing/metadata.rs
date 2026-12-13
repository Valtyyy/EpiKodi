//! In-memory `MetadataProvider`: a programmable catalogue with a switch for
//! the failure modes the enrichment queue has to handle.

use std::sync::Mutex;

use async_trait::async_trait;

use crate::{
    MetadataError, MetadataProvider, MovieDetails, MovieSummary, ProviderId, SeasonDetails,
    SecretValue, SeriesDetails, SeriesSummary,
};

#[derive(Default)]
struct State {
    movies: Vec<(MovieSummary, MovieDetails)>,
    series: Vec<(SeriesSummary, SeriesDetails)>,
    seasons: Vec<SeasonDetails>,
    failure: Option<MetadataError>,
    /// Keys accepted by `check`; empty accepts any non-empty key.
    valid_keys: Vec<String>,
    /// The key `check(None)` validates, like the stored key of the real provider.
    configured_key: Option<String>,
    calls: Vec<String>,
}

#[derive(Default)]
pub struct MemoryMetadataProvider(Mutex<State>);

impl MemoryMetadataProvider {
    pub fn add_movie(&self, summary: MovieSummary, details: MovieDetails) {
        self.0.lock().unwrap().movies.push((summary, details));
    }

    pub fn add_series(&self, summary: SeriesSummary, details: SeriesDetails) {
        self.0.lock().unwrap().series.push((summary, details));
    }

    pub fn add_season(&self, season: SeasonDetails) {
        self.0.lock().unwrap().seasons.push(season);
    }

    /// Every following call fails with `error` until `succeed` is called.
    pub fn fail_with(&self, error: MetadataError) {
        self.0.lock().unwrap().failure = Some(error);
    }

    pub fn succeed(&self) {
        self.0.lock().unwrap().failure = None;
    }

    pub fn accept_only_key(&self, key: &str) {
        self.0.lock().unwrap().valid_keys.push(key.to_owned());
    }

    /// The key currently configured, validated by `check(None)`.
    pub fn configure_key(&self, key: Option<&str>) {
        self.0.lock().unwrap().configured_key = key.map(str::to_owned);
    }

    /// One entry per call, e.g. `search_movies:Dune:2021`.
    pub fn calls(&self) -> Vec<String> {
        self.0.lock().unwrap().calls.clone()
    }

    fn enter(&self, call: String) -> Result<std::sync::MutexGuard<'_, State>, MetadataError> {
        let mut state = self.0.lock().unwrap();
        state.calls.push(call);
        match state.failure.clone() {
            Some(error) => Err(error),
            None => Ok(state),
        }
    }
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

#[async_trait]
impl MetadataProvider for MemoryMetadataProvider {
    async fn search_movies(
        &self,
        title: &str,
        year: Option<i32>,
    ) -> Result<Vec<MovieSummary>, MetadataError> {
        let state = self.enter(format!("search_movies:{title}:{year:?}"))?;
        let title = title.trim();
        if title.is_empty() {
            return Ok(Vec::new());
        }
        Ok(state
            .movies
            .iter()
            .map(|(s, _)| s)
            .filter(|s| contains_ignore_case(&s.title, title))
            .filter(|s| year.is_none() || s.year == year)
            .cloned()
            .collect())
    }

    async fn search_series(
        &self,
        title: &str,
        first_air_year: Option<i32>,
    ) -> Result<Vec<SeriesSummary>, MetadataError> {
        let state = self.enter(format!("search_series:{title}:{first_air_year:?}"))?;
        let title = title.trim();
        if title.is_empty() {
            return Ok(Vec::new());
        }
        Ok(state
            .series
            .iter()
            .map(|(s, _)| s)
            .filter(|s| contains_ignore_case(&s.name, title))
            .filter(|s| first_air_year.is_none() || s.first_air_year == first_air_year)
            .cloned()
            .collect())
    }

    async fn movie(&self, id: ProviderId) -> Result<MovieDetails, MetadataError> {
        let state = self.enter(format!("movie:{id}"))?;
        state
            .movies
            .iter()
            .find(|(_, d)| d.id == id)
            .map(|(_, d)| d.clone())
            .ok_or(MetadataError::NotFound)
    }

    async fn series(&self, id: ProviderId) -> Result<SeriesDetails, MetadataError> {
        let state = self.enter(format!("series:{id}"))?;
        state
            .series
            .iter()
            .find(|(_, d)| d.id == id)
            .map(|(_, d)| d.clone())
            .ok_or(MetadataError::NotFound)
    }

    async fn season(
        &self,
        series_id: ProviderId,
        season_number: u32,
    ) -> Result<SeasonDetails, MetadataError> {
        let state = self.enter(format!("season:{series_id}:{season_number}"))?;
        state
            .seasons
            .iter()
            .find(|s| s.series_id == series_id && s.number == season_number)
            .cloned()
            .ok_or(MetadataError::NotFound)
    }

    async fn check(&self, candidate: Option<&SecretValue>) -> Result<(), MetadataError> {
        let state = self.enter("check".to_owned())?;
        // Same contract as the real provider: an absent or blank candidate
        // means the configured key, `Disabled` when there is none.
        let key = match candidate.filter(|k| !k.is_empty()) {
            Some(key) => key.expose().trim().to_owned(),
            None => match state.configured_key.as_deref().map(str::trim) {
                Some(key) if !key.is_empty() => key.to_owned(),
                _ => return Err(MetadataError::Disabled),
            },
        };
        if state.valid_keys.is_empty() || state.valid_keys.contains(&key) {
            Ok(())
        } else {
            Err(MetadataError::InvalidKey)
        }
    }
}
