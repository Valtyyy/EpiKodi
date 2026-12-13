//! Persistent enrichment queue (ARCHITECTURE §4, « Enrichissement et cache »).
//!
//! Jobs live in `enrichment_job` and are created with their work by the
//! library (`LibraryRepository::attach_works`). [`EnrichmentService::run`] is
//! the executor, spawned once by the composition root:
//!
//! - **One lane per provider** (TMDB, MusicBrainz), run side by side. A lane
//!   handles one job at a time, which with MusicBrainz's own 1 req/s pacing
//!   is the per-provider limit.
//! - **Back-off.** A retryable failure (`is_retryable`: network, 5xx, 429)
//!   reschedules the job `BACKOFF_BASE_MS × 2^(attempts−1)` later, capped at
//!   `BACKOFF_MAX_MS`, and blocks its lane for as long (or `Retry-After`):
//!   while the provider is down, one job probes it instead of every job
//!   failing in turn. Times come from the injected `Clock` and are stored, so
//!   they survive a restart. A retryable failure is never final.
//! - **Parking.** No TMDB key (`Disabled`) or a refused key parks every
//!   pending TMDB job: no attempt counted, no error spam, no request until
//!   the user acts.
//! - **Resume.** At start, jobs a crash left running go back to pending and
//!   every pending job is due again (the key may come from the environment,
//!   the network may be back). Saving a secret resumes TMDB jobs
//!   (`SettingsView::secrets_changed`). For the network: a source coming back
//!   `Online` resumes every lane at once, parked jobs excepted (the key is
//!   still missing), and otherwise the capped back-off means a probe at least
//!   every `BACKOFF_MAX_MS`.
//!
//! Nothing here is on a UI path: a failure only ever lands in the job row
//! (C6). Writes go through `LibraryRepository::apply_*`, which refuse to
//! touch a `match_locked` work.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::future::join_all;
use tokio::sync::Notify;
use tokio::sync::broadcast::error::RecvError;

use crate::library::{keys, sort_title};
use crate::repository::NOT_FOUND;
use crate::{
    AlbumMetadata, AppError, AppEvent, ArtworkError, ArtworkKind, ArtworkOwner, ArtworkStore,
    CastMember, Clock, EnrichmentJob, EnrichmentRepository, EpisodeMetadata, EventBus, JobOutcome,
    LibraryRepository, MetadataError, MetadataProvider, MovieMetadata, MusicMetadataProvider,
    NewArtwork, NewCandidate, NewCredit, Provider, SeriesMetadata, SettingsView, SourceHealth,
    Work, WorkKind,
};

pub const BACKOFF_BASE_MS: u64 = 30_000;
pub const BACKOFF_MAX_MS: u64 = 15 * 60_000;
/// Longest sleep of the executor with nothing due: a safety net only, every
/// change that makes a job due also wakes it.
const IDLE_WAKE: Duration = Duration::from_secs(15 * 60);
/// A match is applied at this score or above, if no other comes within
/// `APPLY_MARGIN`. Below, candidates are kept for the manual correction.
const APPLY_SCORE: f64 = 0.85;
const APPLY_MARGIN: f64 = 0.1;
/// Weaker matches are not even worth keeping as candidates.
const MIN_CANDIDATE: f64 = 0.25;
const MAX_CANDIDATES: usize = 5;
const MAX_CAST: usize = 20;

/// Delay before attempt `attempts + 1`, counting from 1.
pub fn backoff_ms(attempts: u32) -> u64 {
    let doublings = attempts.saturating_sub(1).min(16);
    (BACKOFF_BASE_MS << doublings).min(BACKOFF_MAX_MS)
}

#[derive(Debug, Default, Clone, Copy)]
struct Lane {
    failures: u32,
    blocked_until_ms: u64,
}

/// Why a job did not complete.
enum Failure {
    Metadata(MetadataError),
    Artwork(ArtworkError),
    Storage(AppError),
}

impl From<MetadataError> for Failure {
    fn from(e: MetadataError) -> Self {
        Self::Metadata(e)
    }
}

impl From<AppError> for Failure {
    fn from(e: AppError) -> Self {
        Self::Storage(e)
    }
}

impl Failure {
    fn code(&self) -> String {
        match self {
            Self::Metadata(e) => e.code().to_owned(),
            Self::Artwork(e) => e.code().to_owned(),
            Self::Storage(e) => e.code.clone(),
        }
    }

    fn retry_after_ms(&self) -> u64 {
        let secs = match self {
            Self::Metadata(MetadataError::RateLimited { retry_after_secs })
            | Self::Artwork(ArtworkError::RateLimited { retry_after_secs }) => *retry_after_secs,
            _ => None,
        };
        secs.unwrap_or(0).saturating_mul(1_000)
    }
}

/// A provider result ranked against what was recognized.
struct Ranked<T> {
    score: f64,
    value: T,
}

enum Pick<T> {
    One(T),
    Ambiguous(Vec<Ranked<T>>),
    Nothing,
}

fn pick<T>(mut ranked: Vec<Ranked<T>>) -> Pick<T> {
    ranked.sort_by(|a, b| b.score.total_cmp(&a.score));
    ranked.retain(|r| r.score >= MIN_CANDIDATE);
    let clear = match ranked.as_slice() {
        [] => return Pick::Nothing,
        [best] => best.score >= APPLY_SCORE,
        [best, second, ..] => {
            best.score >= APPLY_SCORE && best.score - second.score >= APPLY_MARGIN
        }
    };
    if clear {
        Pick::One(ranked.swap_remove(0).value)
    } else {
        ranked.truncate(MAX_CANDIDATES);
        Pick::Ambiguous(ranked)
    }
}

fn title_score(guess: &str, names: &[&str]) -> f64 {
    let guess = keys::normalize(guess);
    names
        .iter()
        .map(|name| {
            let name = keys::normalize(name);
            if name.is_empty() || guess.is_empty() {
                0.0
            } else if name == guess {
                1.0
            } else if name.contains(&guess) || guess.contains(&name) {
                0.75
            } else {
                0.2
            }
        })
        .fold(0.0, f64::max)
}

fn year_factor(guess: Option<i32>, found: Option<i32>) -> f64 {
    match (guess, found) {
        (None, _) => 0.9,
        (Some(_), None) => 0.85,
        (Some(a), Some(b)) => match (a - b).abs() {
            0 => 1.0,
            1 => 0.9,
            _ => 0.5,
        },
    }
}

/// How a job that reached its end went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Done {
    Applied,
    /// Several matches, none clearly best: candidates kept.
    Ambiguous,
    /// Locked, already enriched, or nothing to look up.
    Skipped,
}

struct Inner {
    library: Arc<dyn LibraryRepository>,
    jobs: Arc<dyn EnrichmentRepository>,
    tmdb: Arc<dyn MetadataProvider>,
    music: Arc<dyn MusicMetadataProvider>,
    artwork: Arc<dyn ArtworkStore>,
    clock: Arc<dyn Clock>,
    events: EventBus,
    settings: SettingsView,
    lanes: Mutex<BTreeMap<Provider, Lane>>,
    /// One per lane, indexed by `Provider as usize`: `notify_one` keeps a
    /// permit, so a wake sent while the lane is busy is not lost.
    wake: [Notify; Provider::ALL.len()],
    /// An outcome the queue refused to record (storage trouble): retried
    /// before the lane claims anything else, so the job is not left
    /// `running` until the next start.
    unrecorded: Mutex<BTreeMap<Provider, (String, JobOutcome)>>,
    stopping: AtomicBool,
}

#[derive(Clone)]
pub struct EnrichmentService {
    inner: Arc<Inner>,
}

impl EnrichmentService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        library: Arc<dyn LibraryRepository>,
        jobs: Arc<dyn EnrichmentRepository>,
        tmdb: Arc<dyn MetadataProvider>,
        music: Arc<dyn MusicMetadataProvider>,
        artwork: Arc<dyn ArtworkStore>,
        clock: Arc<dyn Clock>,
        events: EventBus,
        settings: SettingsView,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                library,
                jobs,
                tmdb,
                music,
                artwork,
                clock,
                events,
                settings,
                lanes: Mutex::new(BTreeMap::new()),
                wake: [Notify::new(), Notify::new()],
                unrecorded: Mutex::new(BTreeMap::new()),
                stopping: AtomicBool::new(false),
            }),
        }
    }

    /// The executor. Never returns until `shutdown`; the composition root
    /// spawns it. Subscribes before the first pass, so nothing published
    /// meanwhile is missed.
    pub async fn run(self) {
        let events = self.inner.events.subscribe();
        let settings = self.inner.settings.clone();
        self.start().await;
        // Each lane loops on its own: a long MusicBrainz backlog (1 req/s)
        // must not hold back TMDB jobs, a saved key or an ended back-off.
        let lanes = join_all(Provider::ALL.map(|provider| self.lane_loop(provider)));
        tokio::select! {
            _ = lanes => {}
            () = self.follow(events, settings) => {}
        }
    }

    /// Turns key changes and events into lane wake-ups. Never returns; `run`
    /// drops it once the lanes have stopped.
    async fn follow(
        &self,
        mut events: tokio::sync::broadcast::Receiver<AppEvent>,
        mut settings: SettingsView,
    ) {
        loop {
            tokio::select! {
                () = settings.secrets_changed() => self.resume(Provider::Tmdb).await,
                event = events.recv() => match event {
                    Ok(AppEvent::SourceHealthChanged { health: SourceHealth::Online, .. }) => {
                        for provider in Provider::ALL {
                            self.wake_jobs(provider, false).await;
                        }
                    }
                    // New works, or a lagged receiver that may have missed them.
                    Ok(_) | Err(RecvError::Lagged(_)) => self.notify_all(),
                    Err(RecvError::Closed) => std::future::pending().await,
                },
            }
        }
    }

    async fn lane_loop(&self, provider: Provider) {
        while !self.stopping() {
            self.run_lane(provider).await;
            if self.stopping() {
                return;
            }
            let sleep = tokio::time::sleep(self.until_due(provider).await);
            tokio::select! {
                () = sleep => {}
                () = self.wake(provider).notified() => {}
            }
        }
    }

    fn wake(&self, provider: Provider) -> &Notify {
        &self.inner.wake[provider as usize]
    }

    fn notify_all(&self) {
        for provider in Provider::ALL {
            self.wake(provider).notify_one();
        }
    }

    /// Stops the executor after the job in progress. A job cut short by the
    /// process exiting stays `running` and is recovered at the next start.
    pub fn shutdown(&self) {
        self.inner.stopping.store(true, Ordering::SeqCst);
        self.notify_all();
    }

    fn stopping(&self) -> bool {
        self.inner.stopping.load(Ordering::SeqCst)
    }

    /// Recovery at startup: jobs left running go back to pending, and every
    /// pending job is due now.
    pub async fn start(&self) {
        if let Err(e) = self.inner.jobs.recover().await {
            eprintln!("enrichment: cannot recover interrupted jobs: {}", e.message);
        }
        for provider in Provider::ALL {
            self.resume(provider).await;
        }
    }

    /// Makes the provider's pending jobs, parked ones included, due now, and
    /// lifts its lane's back-off: the app starts, or a key was saved.
    pub async fn resume(&self, provider: Provider) {
        self.wake_jobs(provider, true).await;
    }

    /// `parked` is false when the network comes back: that does not bring a
    /// missing or refused key back, and a refused one would cost a request.
    async fn wake_jobs(&self, provider: Provider, parked: bool) {
        self.set_lane(provider, Lane::default());
        let now = self.inner.clock.now_ms();
        if let Err(e) = self.inner.jobs.wake(provider, now, parked).await {
            eprintln!(
                "enrichment: cannot resume {} jobs: {}",
                provider.as_str(),
                e.message
            );
        }
        self.wake(provider).notify_one();
    }

    /// Runs every job due now, the lanes side by side. Returns when each lane
    /// is empty, blocked by a back-off, or parked.
    pub async fn run_due(&self) {
        join_all(Provider::ALL.map(|provider| self.run_lane(provider))).await;
    }

    async fn until_due(&self, provider: Provider) -> Duration {
        let now = self.inner.clock.now_ms();
        match self.inner.jobs.next_due_at(provider).await {
            Ok(Some(due)) => {
                let at = due.max(self.lane(provider).blocked_until_ms);
                Duration::from_millis(at.saturating_sub(now)).min(IDLE_WAKE)
            }
            // Storage trouble: retry at the idle pace rather than spin.
            Ok(None) | Err(_) => IDLE_WAKE,
        }
    }

    /// Keeps the lane from claiming for a while after a storage error: the
    /// due job is still due, and retrying at once would spin.
    fn hold_lane(&self, provider: Provider, now: u64) {
        let mut lane = self.lane(provider);
        lane.blocked_until_ms = lane
            .blocked_until_ms
            .max(now.saturating_add(BACKOFF_BASE_MS));
        self.set_lane(provider, lane);
    }

    /// Records a job's outcome. On failure the outcome is kept for the next
    /// pass of the lane and the lane is held; `false` then.
    async fn record(&self, provider: Provider, job_id: &str, outcome: JobOutcome) -> bool {
        match self.inner.jobs.finish(job_id, outcome.clone()).await {
            Ok(()) => true,
            // The work, and its job with it, was deleted meanwhile.
            Err(e) if e.code == NOT_FOUND => true,
            Err(e) => {
                eprintln!("enrichment: cannot record job {job_id}: {}", e.message);
                self.inner
                    .unrecorded
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(provider, (job_id.to_owned(), outcome));
                self.hold_lane(provider, self.inner.clock.now_ms());
                false
            }
        }
    }

    fn lane(&self, provider: Provider) -> Lane {
        let lanes = self
            .inner
            .lanes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        lanes.get(&provider).copied().unwrap_or_default()
    }

    fn set_lane(&self, provider: Provider, lane: Lane) {
        let mut lanes = self
            .inner
            .lanes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        lanes.insert(provider, lane);
    }

    async fn run_lane(&self, provider: Provider) {
        let jobs = &self.inner.jobs;
        while !self.stopping() {
            let now = self.inner.clock.now_ms();
            if self.lane(provider).blocked_until_ms > now {
                return;
            }
            let unrecorded = self
                .inner
                .unrecorded
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&provider);
            if let Some((job_id, outcome)) = unrecorded
                && !self.record(provider, &job_id, outcome).await
            {
                return;
            }
            let job = match jobs.claim_due(provider, now).await {
                Ok(Some(job)) => job,
                Ok(None) => return,
                Err(e) => {
                    eprintln!("enrichment: cannot read the queue: {}", e.message);
                    self.hold_lane(provider, now);
                    return;
                }
            };
            let outcome = self.outcome(provider, &job, self.process(&job).await);
            let stop_lane = !matches!(outcome, JobOutcome::Done | JobOutcome::Failed { .. });
            if !self.record(provider, &job.id, outcome.clone()).await {
                return;
            }
            if let JobOutcome::Parked { error } = &outcome {
                match jobs.park_pending(provider, error).await {
                    Ok(n) => eprintln!(
                        "enrichment: {} paused ({error}), {} job(s) waiting",
                        provider.as_str(),
                        n + 1
                    ),
                    Err(e) => eprintln!("enrichment: cannot park jobs: {}", e.message),
                }
            }
            if stop_lane {
                return;
            }
        }
    }

    /// Turns a job's result into its new state, and updates the lane.
    fn outcome(
        &self,
        provider: Provider,
        job: &EnrichmentJob,
        result: Result<Done, Failure>,
    ) -> JobOutcome {
        let now = self.inner.clock.now_ms();
        let failure = match result {
            Ok(_) => {
                if self.lane(provider).failures > 0 {
                    eprintln!("enrichment: {} reachable again", provider.as_str());
                }
                self.set_lane(provider, Lane::default());
                return JobOutcome::Done;
            }
            Err(failure) => failure,
        };
        let error = failure.code();
        match &failure {
            Failure::Metadata(MetadataError::Disabled | MetadataError::InvalidKey) => {
                JobOutcome::Parked { error }
            }
            Failure::Metadata(e) if !e.is_retryable() => JobOutcome::Failed { error },
            Failure::Artwork(e) if !e.is_retryable() => JobOutcome::Failed { error },
            _ => {
                let job_delay = backoff_ms(job.attempts + 1).max(failure.retry_after_ms());
                let mut lane = self.lane(provider);
                if lane.failures == 0 {
                    eprintln!(
                        "enrichment: {} unavailable ({error}), retrying later",
                        provider.as_str()
                    );
                }
                lane.failures += 1;
                let lane_delay = backoff_ms(lane.failures).max(failure.retry_after_ms());
                lane.blocked_until_ms = now.saturating_add(lane_delay);
                self.set_lane(provider, lane);
                JobOutcome::Retry {
                    at_ms: now.saturating_add(job_delay),
                    error,
                }
            }
        }
    }

    async fn process(&self, job: &EnrichmentJob) -> Result<Done, Failure> {
        // Gone (cascade) or locked since queued: nothing to do.
        let Some(work) = self.inner.library.work(&job.media_item_id).await? else {
            return Ok(Done::Skipped);
        };
        if work.item.match_locked {
            return Ok(Done::Skipped);
        }
        match (&work.kind, job.provider) {
            (WorkKind::Movie { .. }, Provider::Tmdb) => self.movie(&work).await,
            (WorkKind::Episode { .. }, Provider::Tmdb) => self.episode(&work).await,
            (WorkKind::Track { .. }, Provider::MusicBrainz) => self.album(&work).await,
            _ => Ok(Done::Skipped),
        }
    }

    async fn movie(&self, work: &Work) -> Result<Done, Failure> {
        let WorkKind::Movie { year, tmdb_id, .. } = &work.kind else {
            return Ok(Done::Skipped);
        };
        if tmdb_id.is_some() {
            return Ok(Done::Skipped);
        }
        let tmdb = &self.inner.tmdb;
        let title = &work.item.title;
        let mut found = tmdb.search_movies(title, *year).await?;
        if found.is_empty() && year.is_some() {
            found = tmdb.search_movies(title, None).await?;
        }
        let ranked = found
            .into_iter()
            .map(|m| Ranked {
                score: title_score(title, &[&m.title, &m.original_title])
                    * year_factor(*year, m.year),
                value: m,
            })
            .collect();
        let id = match pick(ranked) {
            Pick::One(m) => m.id,
            Pick::Nothing => return Err(MetadataError::NotFound.into()),
            Pick::Ambiguous(all) => {
                let candidates = all
                    .into_iter()
                    .map(|r| NewCandidate {
                        provider: Provider::Tmdb,
                        external_id: r.value.id.to_string(),
                        title: r.value.title,
                        year: r.value.year,
                        score: r.score,
                        payload: serde_json::json!({
                            "kind": "movie",
                            "original_title": r.value.original_title,
                            "overview": r.value.overview,
                            "poster_url": r.value.poster_url,
                        }),
                    })
                    .collect::<Vec<_>>();
                self.inner
                    .library
                    .save_candidates(&work.item.id, &candidates)
                    .await?;
                return Ok(Done::Ambiguous);
            }
        };
        let details = tmdb.movie(id).await?;
        let artwork = self
            .images(&[
                (ArtworkKind::Poster, details.poster_url.as_deref()),
                (ArtworkKind::Backdrop, details.backdrop_url.as_deref()),
            ])
            .await?;
        let meta = MovieMetadata {
            tmdb_id: details.id,
            sort_title: sort_title(&details.title),
            title: details.title,
            original_title: Some(details.original_title),
            year: details.year,
            overview: details.overview,
            duration_ms: details.runtime_minutes.map(|m| u64::from(m) * 60_000),
            genres: details.genres.into_iter().map(|g| g.name).collect(),
            cast: credits(details.cast),
            artwork,
        };
        Ok(applied(
            self.inner.library.apply_movie(&work.item.id, meta).await?,
        ))
    }

    async fn episode(&self, work: &Work) -> Result<Done, Failure> {
        let WorkKind::Episode {
            series,
            season,
            number,
            ..
        } = &work.kind
        else {
            return Ok(Done::Skipped);
        };
        let tmdb = &self.inner.tmdb;
        let library = &self.inner.library;
        // A sibling episode may already have matched the series.
        let series_id = match series.tmdb_id {
            Some(id) => id,
            None => {
                let mut found = tmdb.search_series(&series.title, series.year).await?;
                if found.is_empty() && series.year.is_some() {
                    found = tmdb.search_series(&series.title, None).await?;
                }
                let ranked = found
                    .into_iter()
                    .map(|s| Ranked {
                        score: title_score(&series.title, &[&s.name, &s.original_name])
                            * year_factor(series.year, s.first_air_year),
                        value: s,
                    })
                    .collect();
                let id = match pick(ranked) {
                    Pick::One(s) => s.id,
                    Pick::Nothing => return Err(MetadataError::NotFound.into()),
                    Pick::Ambiguous(all) => {
                        let candidates = all
                            .into_iter()
                            .map(|r| NewCandidate {
                                provider: Provider::Tmdb,
                                external_id: r.value.id.to_string(),
                                title: r.value.name,
                                year: r.value.first_air_year,
                                score: r.score,
                                payload: serde_json::json!({
                                    "kind": "series",
                                    "original_name": r.value.original_name,
                                    "overview": r.value.overview,
                                    "poster_url": r.value.poster_url,
                                }),
                            })
                            .collect::<Vec<_>>();
                        library.save_candidates(&work.item.id, &candidates).await?;
                        return Ok(Done::Ambiguous);
                    }
                };
                let details = tmdb.series(id).await?;
                let artwork = self
                    .images(&[
                        (ArtworkKind::Poster, details.poster_url.as_deref()),
                        (ArtworkKind::Backdrop, details.backdrop_url.as_deref()),
                    ])
                    .await?;
                let meta = SeriesMetadata {
                    tmdb_id: details.id,
                    sort_title: sort_title(&details.name),
                    title: details.name,
                    year: details.first_air_year,
                    overview: details.overview,
                    genres: details.genres.into_iter().map(|g| g.name).collect(),
                    cast: credits(details.cast),
                    artwork,
                };
                if !library.apply_series(&work.item.id, meta).await? {
                    return Ok(Done::Skipped);
                }
                id
            }
        };

        // The series is written: a season unknown to TMDB leaves the episode
        // with its recognized title, which is not a failure.
        let details = match tmdb.season(series_id, season.number).await {
            Ok(details) => details,
            Err(MetadataError::NotFound) => return Ok(Done::Applied),
            Err(e) => return Err(e.into()),
        };
        let episode = details.episodes.iter().find(|e| e.number == *number);
        let has_poster = library
            .artwork(&ArtworkOwner::Season(season.id.clone()))
            .await?
            .iter()
            .any(|a| a.kind == ArtworkKind::Poster);
        let season_artwork = if has_poster {
            Vec::new()
        } else {
            self.images(&[(ArtworkKind::Poster, details.poster_url.as_deref())])
                .await?
        };
        let artwork = self
            .images(&[(
                ArtworkKind::Thumb,
                episode.and_then(|e| e.still_url.as_deref()),
            )])
            .await?;
        let meta = EpisodeMetadata {
            title: episode.map(|e| e.name.clone()).filter(|n| !n.is_empty()),
            overview: episode.and_then(|e| e.overview.clone()),
            air_date: episode.and_then(|e| e.air_date.clone()),
            duration_ms: episode
                .and_then(|e| e.runtime_minutes)
                .map(|m| u64::from(m) * 60_000),
            season_title: Some(details.name).filter(|n| !n.is_empty()),
            season_artwork,
            artwork,
        };
        Ok(applied(library.apply_episode(&work.item.id, meta).await?))
    }

    /// Album-level: the first track of an album matches it, its siblings find
    /// it done and cost no request.
    async fn album(&self, work: &Work) -> Result<Done, Failure> {
        let WorkKind::Track {
            album: Some(album), ..
        } = &work.kind
        else {
            return Ok(Done::Skipped);
        };
        let Some(artist) = &album.artist else {
            return Ok(Done::Skipped);
        };
        if album.musicbrainz_id.is_some() {
            return Ok(Done::Skipped);
        }
        let music = &self.inner.music;
        let found = music.search_releases(&artist.name, &album.title).await?;
        // Editions of one album all score alike: the first exact match is
        // as good as any, where a margin rule would find them all ambiguous.
        let artist_key = keys::normalize(&artist.name);
        let exact = found.iter().find(|r| {
            keys::normalize(&r.title) == keys::normalize(&album.title)
                && (keys::normalize(&r.artist.name) == artist_key
                    || keys::normalize(&r.artist_credit) == artist_key)
        });
        let Some(release) = exact else {
            let candidates: Vec<NewCandidate> = found
                .iter()
                .map(|r| NewCandidate {
                    provider: Provider::MusicBrainz,
                    external_id: r.release_id.clone(),
                    title: r.title.clone(),
                    year: r.year,
                    score: (f64::from(r.score) / 100.0) * title_score(&album.title, &[&r.title]),
                    payload: serde_json::json!({
                        "kind": "release",
                        "release_group_id": r.release_group_id,
                        "artist": r.artist_credit,
                    }),
                })
                .filter(|c| c.score >= MIN_CANDIDATE)
                .take(MAX_CANDIDATES)
                .collect();
            if candidates.is_empty() {
                return Err(MetadataError::NotFound.into());
            }
            self.inner
                .library
                .save_candidates(&work.item.id, &candidates)
                .await?;
            return Ok(Done::Ambiguous);
        };
        let cover = music
            .cover_art(&release.release_id, release.release_group_id.as_deref())
            .await?;
        let artwork = match &cover {
            Some(cover) => {
                let url = cover.thumbnail_url.as_deref().unwrap_or(&cover.front_url);
                self.images(&[(ArtworkKind::Cover, Some(url))]).await?
            }
            None => Vec::new(),
        };
        let meta = AlbumMetadata {
            musicbrainz_id: release.release_id.clone(),
            year: release.year,
            artist_musicbrainz_id: Some(release.artist.id.clone()),
            artwork,
        };
        Ok(applied(
            self.inner.library.apply_album(&work.item.id, meta).await?,
        ))
    }

    /// Downloads the given images. One that does not exist or is not an image
    /// is left out; a network failure fails the job, to retry it whole.
    async fn images(
        &self,
        wanted: &[(ArtworkKind, Option<&str>)],
    ) -> Result<Vec<NewArtwork>, Failure> {
        let mut stored = Vec::new();
        for (kind, url) in wanted {
            let Some(url) = url else { continue };
            match self.inner.artwork.store_url(*kind, url).await {
                Ok(image) => stored.push(NewArtwork {
                    kind: *kind,
                    stored: image,
                    source_url: (*url).to_owned(),
                }),
                Err(e) if e.is_retryable() => return Err(Failure::Artwork(e)),
                Err(_) => {}
            }
        }
        Ok(stored)
    }
}

fn applied(written: bool) -> Done {
    if written {
        Done::Applied
    } else {
        Done::Skipped
    }
}

fn credits(cast: Vec<CastMember>) -> Vec<NewCredit> {
    let mut cast = cast;
    cast.sort_by_key(|c| c.order);
    cast.into_iter()
        .take(MAX_CAST)
        .map(|c| NewCredit {
            tmdb_person_id: c.person_id,
            name: c.name,
            character: c.character,
            order: c.order,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_up_to_the_cap() {
        assert_eq!(backoff_ms(1), 30_000);
        assert_eq!(backoff_ms(2), 60_000);
        assert_eq!(backoff_ms(5), 480_000);
        assert_eq!(backoff_ms(6), BACKOFF_MAX_MS);
        assert_eq!(backoff_ms(u32::MAX), BACKOFF_MAX_MS);
    }

    fn ranked(scores: &[f64]) -> Vec<Ranked<usize>> {
        scores
            .iter()
            .enumerate()
            .map(|(value, &score)| Ranked { score, value })
            .collect()
    }

    #[test]
    fn a_match_is_applied_only_when_clearly_best() {
        assert!(matches!(pick(ranked(&[1.0])), Pick::One(0)));
        assert!(matches!(pick(ranked(&[0.5, 1.0, 0.7])), Pick::One(1)));
        assert!(matches!(pick(ranked(&[0.9, 0.9])), Pick::Ambiguous(c) if c.len() == 2));
        assert!(matches!(pick(ranked(&[0.6])), Pick::Ambiguous(_)));
        assert!(matches!(pick(ranked(&[0.1])), Pick::Nothing));
        assert!(matches!(pick(ranked(&[])), Pick::Nothing));
    }

    #[test]
    fn titles_and_years_are_scored() {
        assert_eq!(title_score("the.matrix", &["The Matrix", "x"]), 1.0);
        assert_eq!(title_score("Alien", &["Alien: Covenant"]), 0.75);
        assert_eq!(title_score("Alien", &["Prometheus"]), 0.2);
        assert_eq!(year_factor(Some(1999), Some(1999)), 1.0);
        assert_eq!(year_factor(Some(1999), Some(2003)), 0.5);
        assert_eq!(year_factor(None, Some(2003)), 0.9);
    }
}
