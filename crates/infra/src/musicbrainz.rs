//! `MusicMetadataProvider` over MusicBrainz and the Cover Art Archive.
//!
//! MusicBrainz terms of use impose two things, both enforced here:
//! - at most one request per second for a client. The limiter is shared by every
//!   clone of the provider, so concurrent callers queue behind each other;
//! - a `User-Agent` of the form `Application/version ( contact )`. The contact is
//!   the `metadata.musicbrainz_contact` setting, read at each call (hot).
//!
//! The Cover Art Archive is a separate service (served from archive.org) with no
//! such limit, so its calls skip the limiter. No key is involved, which is why
//! this provider is never `Disabled`.
//!
//! Transient failures (429, 502, 503, 504, transport errors) are retried a few
//! times with a doubling delay, honoring `Retry-After`. Anything longer is left
//! to the persistent enrichment queue through `MetadataError::is_retryable`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use om_core::{
    ArtistRef, CoverArt, MetadataError, MusicMetadataProvider, RecordingMatch, ReleaseDetails,
    ReleaseMatch, ReleaseTrack, SettingsView,
};
use reqwest::StatusCode;
use reqwest::header::{RETRY_AFTER, USER_AGENT};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::time::Instant;

const MUSICBRAINZ_URL: &str = "https://musicbrainz.org/ws/2";
const COVER_ART_URL: &str = "https://coverartarchive.org";
/// MusicBrainz accepts a URL as contact. Used when the user has not set one, so that
/// enrichment works out of the box (C7) while requests stay attributable to the project.
const FALLBACK_CONTACT: &str = "https://github.com/Valtyyy/EpiKodi";
const SEARCH_LIMIT: &str = "10";
const MAX_ATTEMPTS: u32 = 3;
/// A longer `Retry-After` is not waited out here: the caller's queue reschedules instead.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
#[error("client HTTP MusicBrainz impossible à créer : {0}")]
pub struct MusicBrainzInitError(String);

/// Timing of the client. The defaults are what MusicBrainz requires; tests shorten
/// the retry delay only.
#[derive(Debug, Clone, Copy)]
pub struct Pacing {
    /// Minimum time between two MusicBrainz requests.
    pub min_interval: Duration,
    /// Delay before the first retry; doubled for each following one.
    pub retry_base: Duration,
}

impl Default for Pacing {
    fn default() -> Self {
        Self {
            min_interval: Duration::from_secs(1),
            retry_base: Duration::from_secs(2),
        }
    }
}

/// Hands out request slots at least `interval` apart. A slot is reserved under a
/// short synchronous lock and awaited outside it, so callers are served in order.
/// Uses tokio's clock, which tests can pause.
struct RateLimiter {
    interval: Duration,
    state: Mutex<Slots>,
}

struct Slots {
    /// Earliest free slot; always at least `interval` after every slot handed out.
    next: Instant,
    /// End of the latest back-off. A caller whose slot, reserved earlier, falls
    /// before it queues again instead of sending.
    paused_until: Instant,
}

impl RateLimiter {
    fn new(interval: Duration) -> Self {
        let now = Instant::now();
        Self {
            interval,
            state: Mutex::new(Slots {
                next: now,
                paused_until: now,
            }),
        }
    }

    /// A caller dropped while waiting leaves its slot unused: the pace only gets
    /// slower, never faster.
    async fn acquire(&self) {
        loop {
            let slot = {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let slot = state.next.max(Instant::now());
                state.next = slot + self.interval;
                slot
            };
            tokio::time::sleep_until(slot).await;
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if slot >= state.paused_until {
                return;
            }
        }
    }

    /// No slot before `delay` from now, for every caller, including those already
    /// waiting: a server asking us to back off is asking all of them.
    fn defer(&self, delay: Duration) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let until = Instant::now() + delay;
        state.paused_until = state.paused_until.max(until);
        state.next = state.next.max(until);
    }
}

#[derive(Clone)]
pub struct MusicBrainzProvider {
    client: reqwest::Client,
    musicbrainz_url: String,
    cover_art_url: String,
    limiter: Arc<RateLimiter>,
    retry_base: Duration,
    settings: SettingsView,
}

impl MusicBrainzProvider {
    pub fn new(settings: SettingsView) -> Result<Self, MusicBrainzInitError> {
        Self::with_endpoints(MUSICBRAINZ_URL, COVER_ART_URL, Pacing::default(), settings)
    }

    /// For tests against a local server, and for a mirror.
    pub fn with_endpoints(
        musicbrainz_url: &str,
        cover_art_url: &str,
        pacing: Pacing,
        settings: SettingsView,
    ) -> Result<Self, MusicBrainzInitError> {
        // No default User-Agent: it carries a setting that can change between calls.
        let client = reqwest::Client::builder()
            .build()
            .map_err(|e| MusicBrainzInitError(e.without_url().to_string()))?;
        Ok(Self {
            client,
            musicbrainz_url: musicbrainz_url.trim_end_matches('/').to_owned(),
            cover_art_url: cover_art_url.trim_end_matches('/').to_owned(),
            limiter: Arc::new(RateLimiter::new(pacing.min_interval)),
            retry_base: pacing.retry_base,
            settings,
        })
    }

    async fn musicbrainz<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T, MetadataError> {
        let url = format!("{}{path}", self.musicbrainz_url);
        let mut query = query.to_vec();
        query.push(("fmt", "json".to_owned()));
        self.fetch(&url, &query, Some(&self.limiter)).await
    }

    async fn cover_archive<T: DeserializeOwned>(&self, path: &str) -> Result<T, MetadataError> {
        let url = format!("{}{path}", self.cover_art_url);
        self.fetch(&url, &[], None).await
    }

    async fn fetch<T: DeserializeOwned>(
        &self,
        url: &str,
        query: &[(&str, String)],
        limiter: Option<&RateLimiter>,
    ) -> Result<T, MetadataError> {
        let settings = self.settings.current();
        let user_agent = user_agent(&settings.musicbrainz_contact);
        let timeout = Duration::from_millis(u64::from(settings.network_timeout_ms));

        let mut attempt = 1;
        loop {
            if let Some(limiter) = limiter {
                limiter.acquire().await;
            }
            let outcome = self
                .send_once(url, query, &user_agent, timeout)
                .await
                .map(|body| {
                    serde_json::from_slice(&body)
                        .map_err(|e| MetadataError::Malformed(e.to_string()))
                });
            let failure = match outcome {
                Ok(parsed) => return parsed,
                Err(failure) => failure,
            };
            let retry_after = failure.retry_after.unwrap_or_default();
            if !failure.transient || attempt >= MAX_ATTEMPTS || retry_after > MAX_RETRY_AFTER {
                // Giving up on a rate limit still holds the other callers back; the
                // pause is capped so that none of them waits out a very long one.
                if let (Some(limiter), MetadataError::RateLimited { .. }) =
                    (limiter, &failure.error)
                {
                    limiter.defer(retry_after.max(self.retry_base).min(MAX_RETRY_AFTER));
                }
                return Err(failure.error);
            }
            let delay = (self.retry_base * 2u32.pow(attempt - 1)).max(retry_after);
            match limiter {
                Some(limiter) => limiter.defer(delay),
                None => tokio::time::sleep(delay).await,
            }
            attempt += 1;
        }
    }

    async fn send_once(
        &self,
        url: &str,
        query: &[(&str, String)],
        user_agent: &str,
        timeout: Duration,
    ) -> Result<Vec<u8>, Failure> {
        let response = self
            .client
            .get(url)
            .query(query)
            .header(USER_AGENT, user_agent)
            .timeout(timeout)
            .send()
            .await
            .map_err(Failure::transport)?;
        let status = response.status();
        if !status.is_success() {
            return Err(Failure::status(status, &response));
        }
        let body = response.bytes().await.map_err(Failure::transport)?;
        Ok(body.to_vec())
    }
}

/// Why an attempt failed, and whether trying again soon is worthwhile.
struct Failure {
    error: MetadataError,
    transient: bool,
    retry_after: Option<Duration>,
}

impl Failure {
    fn transport(error: reqwest::Error) -> Self {
        let error = error.without_url();
        let reason = if error.is_timeout() {
            "délai dépassé"
        } else if error.is_connect() {
            "connexion impossible"
        } else {
            "erreur réseau"
        };
        Self {
            error: MetadataError::Unreachable(reason.to_owned()),
            transient: true,
            retry_after: None,
        }
    }

    fn status(status: StatusCode, response: &reqwest::Response) -> Self {
        let retry_after_secs: Option<u64> = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse().ok());
        let (error, transient) = match status {
            StatusCode::NOT_FOUND => (MetadataError::NotFound, false),
            // MusicBrainz answers 503 when a client exceeds its rate.
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
                (MetadataError::RateLimited { retry_after_secs }, true)
            }
            StatusCode::BAD_GATEWAY | StatusCode::GATEWAY_TIMEOUT => {
                (MetadataError::Server(status.as_u16()), true)
            }
            s if s.is_server_error() => (MetadataError::Server(s.as_u16()), false),
            // Includes 403, which MusicBrainz sends to a blocked User-Agent.
            s => (
                MetadataError::Malformed(format!("HTTP {}", s.as_u16())),
                false,
            ),
        };
        Self {
            error,
            transient,
            retry_after: retry_after_secs.map(Duration::from_secs),
        }
    }
}

/// `OpenMosaik/<version> ( <contact> )`. The contact ends up in a header, so it is
/// reduced to printable ASCII; an empty result falls back to the project URL.
fn user_agent(contact: &str) -> String {
    let cleaned: String = contact
        .chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .collect();
    let cleaned = cleaned.trim();
    let contact = if cleaned.is_empty() {
        FALLBACK_CONTACT
    } else {
        cleaned
    };
    format!("OpenMosaik/{} ( {contact} )", env!("CARGO_PKG_VERSION"))
}

/// Quotes a value for the Lucene syntax of MusicBrainz search.
fn phrase(value: &str) -> String {
    let escaped: String = value
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .flat_map(|c| match c {
            '"' | '\\' => vec!['\\', c],
            c => vec![c],
        })
        .collect();
    format!("\"{escaped}\"")
}

/// Ids go into a URL path: only the MBID shape is let through.
fn checked_mbid(id: &str) -> Result<&str, MetadataError> {
    let id = id.trim();
    if id.len() == 36 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        Ok(id)
    } else {
        Err(MetadataError::Malformed(
            "identifiant MusicBrainz invalide".into(),
        ))
    }
}

fn search_query(fields: &[(&str, &str)]) -> Option<String> {
    let clauses: Vec<String> = fields
        .iter()
        .filter(|(_, value)| !value.trim().is_empty())
        .map(|(field, value)| format!("{field}:{}", phrase(value)))
        .collect();
    (!clauses.is_empty()).then(|| clauses.join(" AND "))
}

#[async_trait]
impl MusicMetadataProvider for MusicBrainzProvider {
    async fn search_releases(
        &self,
        artist: &str,
        album: &str,
    ) -> Result<Vec<ReleaseMatch>, MetadataError> {
        // An album title is required: an artist alone would return arbitrary releases.
        if album.trim().is_empty() {
            return Ok(Vec::new());
        }
        let Some(query) = search_query(&[("artist", artist), ("release", album)]) else {
            return Ok(Vec::new());
        };
        let params = [("query", query), ("limit", SEARCH_LIMIT.to_owned())];
        let page: ReleaseSearch = self.musicbrainz("/release", &params).await?;
        Ok(page
            .releases
            .into_iter()
            .filter_map(ReleaseHit::into_domain)
            .collect())
    }

    async fn search_recordings(
        &self,
        artist: &str,
        title: &str,
    ) -> Result<Vec<RecordingMatch>, MetadataError> {
        if title.trim().is_empty() {
            return Ok(Vec::new());
        }
        let Some(query) = search_query(&[("artist", artist), ("recording", title)]) else {
            return Ok(Vec::new());
        };
        let params = [("query", query), ("limit", SEARCH_LIMIT.to_owned())];
        let page: RecordingSearch = self.musicbrainz("/recording", &params).await?;
        Ok(page
            .recordings
            .into_iter()
            .filter_map(RecordingHit::into_domain)
            .collect())
    }

    async fn release(&self, release_id: &str) -> Result<ReleaseDetails, MetadataError> {
        let id = checked_mbid(release_id)?;
        let params = [("inc", "recordings artist-credits release-groups".to_owned())];
        let dto: ReleaseDto = self.musicbrainz(&format!("/release/{id}"), &params).await?;
        dto.into_domain()
    }

    async fn cover_art(
        &self,
        release_id: &str,
        release_group_id: Option<&str>,
    ) -> Result<Option<CoverArt>, MetadataError> {
        let mut scopes = vec![format!("/release/{}", checked_mbid(release_id)?)];
        if let Some(group) = release_group_id {
            scopes.push(format!("/release-group/{}", checked_mbid(group)?));
        }
        for path in scopes {
            // 404 is the archive's way of saying "no cover", not a failure.
            match self.cover_archive::<CoverIndex>(&path).await {
                Ok(index) => {
                    if let Some(cover) = index.front() {
                        return Ok(Some(cover));
                    }
                }
                Err(MetadataError::NotFound) => {}
                Err(other) => return Err(other),
            }
        }
        Ok(None)
    }
}

// Wire types. MusicBrainz omits empty fields rather than sending null.

#[derive(Deserialize)]
struct ArtistDto {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct CreditDto {
    /// The name as credited on this release, which may differ from the artist's own.
    name: String,
    #[serde(default)]
    joinphrase: String,
    artist: ArtistDto,
}

#[derive(Deserialize)]
struct GroupDto {
    id: String,
}

/// The first credited artist (canonical name) and the credit as printed.
fn credit(credits: Vec<CreditDto>) -> Option<(ArtistRef, String)> {
    let first = credits.first()?;
    let artist = ArtistRef {
        id: first.artist.id.clone(),
        name: first.artist.name.clone(),
    };
    let printed = credits
        .iter()
        .map(|c| format!("{}{}", c.name, c.joinphrase))
        .collect::<String>();
    Some((artist, printed))
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

fn year_of(date: Option<&str>) -> Option<i32> {
    let year = date?.get(..4)?;
    year.chars()
        .all(|c| c.is_ascii_digit())
        .then(|| year.parse().ok())?
}

fn score(raw: u32) -> u8 {
    u8::try_from(raw.min(100)).unwrap_or(100)
}

#[derive(Deserialize)]
struct ReleaseSearch {
    #[serde(default)]
    releases: Vec<ReleaseHit>,
}

#[derive(Deserialize)]
struct ReleaseHit {
    id: String,
    #[serde(default)]
    score: u32,
    #[serde(default)]
    title: String,
    #[serde(rename = "artist-credit", default)]
    artist_credit: Vec<CreditDto>,
    #[serde(rename = "release-group")]
    release_group: Option<GroupDto>,
    date: Option<String>,
    #[serde(rename = "track-count")]
    track_count: Option<u32>,
}

impl ReleaseHit {
    /// `None` for a hit without credited artist: it cannot be matched to a tag.
    fn into_domain(self) -> Option<ReleaseMatch> {
        let (artist, artist_credit) = credit(self.artist_credit)?;
        let date = non_empty(self.date);
        Some(ReleaseMatch {
            release_id: self.id,
            release_group_id: self.release_group.map(|g| g.id),
            title: self.title,
            artist,
            artist_credit,
            year: year_of(date.as_deref()),
            date,
            track_count: self.track_count,
            score: score(self.score),
        })
    }
}

#[derive(Deserialize)]
struct RecordingSearch {
    #[serde(default)]
    recordings: Vec<RecordingHit>,
}

#[derive(Deserialize)]
struct RecordingReleaseDto {
    id: String,
    #[serde(default)]
    title: String,
    date: Option<String>,
    #[serde(rename = "release-group")]
    release_group: Option<GroupDto>,
}

#[derive(Deserialize)]
struct RecordingHit {
    id: String,
    #[serde(default)]
    score: u32,
    #[serde(default)]
    title: String,
    length: Option<u64>,
    #[serde(rename = "artist-credit", default)]
    artist_credit: Vec<CreditDto>,
    #[serde(default)]
    releases: Vec<RecordingReleaseDto>,
}

impl RecordingHit {
    fn into_domain(self) -> Option<RecordingMatch> {
        let (artist, artist_credit) = credit(self.artist_credit)?;
        // The earliest year across editions is the song's, not a reissue's.
        let year = self
            .releases
            .iter()
            .filter_map(|r| year_of(r.date.as_deref()))
            .min();
        let release = self.releases.into_iter().next();
        Some(RecordingMatch {
            recording_id: self.id,
            title: self.title,
            artist,
            artist_credit,
            duration_ms: self.length.filter(|ms| *ms > 0),
            release_id: release.as_ref().map(|r| r.id.clone()),
            release_group_id: release
                .as_ref()
                .and_then(|r| r.release_group.as_ref().map(|g| g.id.clone())),
            release_title: release.map(|r| r.title).filter(|t| !t.trim().is_empty()),
            year,
            score: score(self.score),
        })
    }
}

#[derive(Deserialize)]
struct RecordingDto {
    id: String,
}

#[derive(Deserialize)]
struct TrackDto {
    #[serde(default)]
    position: u32,
    #[serde(default)]
    title: String,
    length: Option<u64>,
    recording: Option<RecordingDto>,
}

#[derive(Deserialize)]
struct MediumDto {
    #[serde(default = "first_medium")]
    position: u32,
    #[serde(default)]
    tracks: Vec<TrackDto>,
}

fn first_medium() -> u32 {
    1
}

#[derive(Deserialize)]
struct ReleaseDto {
    id: String,
    #[serde(default)]
    title: String,
    date: Option<String>,
    #[serde(rename = "artist-credit", default)]
    artist_credit: Vec<CreditDto>,
    #[serde(rename = "release-group")]
    release_group: Option<GroupDto>,
    #[serde(default)]
    media: Vec<MediumDto>,
}

impl ReleaseDto {
    fn into_domain(self) -> Result<ReleaseDetails, MetadataError> {
        let (artist, artist_credit) = credit(self.artist_credit)
            .ok_or_else(|| MetadataError::Malformed("release sans artiste".into()))?;
        let date = non_empty(self.date);
        let mut tracks: Vec<ReleaseTrack> = self
            .media
            .into_iter()
            .flat_map(|medium| {
                let disc = medium.position.max(1);
                medium.tracks.into_iter().map(move |t| ReleaseTrack {
                    disc,
                    number: t.position,
                    title: t.title,
                    recording_id: t.recording.map(|r| r.id),
                    duration_ms: t.length.filter(|ms| *ms > 0),
                })
            })
            .collect();
        tracks.sort_by_key(|t| (t.disc, t.number));
        Ok(ReleaseDetails {
            release_id: self.id,
            release_group_id: self.release_group.map(|g| g.id),
            title: self.title,
            artist,
            artist_credit,
            year: year_of(date.as_deref()),
            date,
            tracks,
        })
    }
}

#[derive(Deserialize)]
struct CoverIndex {
    #[serde(default)]
    images: Vec<CoverImage>,
}

#[derive(Deserialize)]
struct CoverImage {
    #[serde(default)]
    front: bool,
    /// Absent means approved; only an explicit `false` hides an image.
    approved: Option<bool>,
    image: String,
    #[serde(default)]
    thumbnails: Thumbnails,
}

#[derive(Deserialize, Default)]
struct Thumbnails {
    #[serde(rename = "500")]
    px500: Option<String>,
    large: Option<String>,
}

impl CoverIndex {
    fn front(self) -> Option<CoverArt> {
        let image = self
            .images
            .into_iter()
            .find(|i| i.front && i.approved != Some(false))?;
        Some(CoverArt {
            front_url: https(image.image),
            thumbnail_url: image.thumbnails.px500.or(image.thumbnails.large).map(https),
        })
    }
}

/// The archive still lists some URLs as `http://`; every host it uses serves https.
fn https(url: String) -> String {
    match url.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => url,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_agent_names_the_application_and_the_contact() {
        let ua = user_agent("  me@example.org ");
        assert_eq!(
            ua,
            format!(
                "OpenMosaik/{} ( me@example.org )",
                env!("CARGO_PKG_VERSION")
            )
        );
    }

    #[test]
    fn blank_or_unusable_contact_falls_back_to_the_project_url() {
        for contact in ["", "   ", "é\n"] {
            assert!(
                user_agent(contact).contains(FALLBACK_CONTACT),
                "{contact:?}"
            );
        }
        // A newline must never reach the header.
        assert!(!user_agent("a@b.c\r\nX-Evil: 1").contains('\n'));
    }

    #[test]
    fn phrases_escape_quotes_and_backslashes() {
        assert_eq!(phrase(r#"  Say "Hi" \o/ "#), r#""Say \"Hi\" \\o/""#);
    }

    #[test]
    fn only_mbid_shaped_ids_reach_a_path() {
        assert!(checked_mbid("b1a9c0e9-d987-4042-ae91-78d6a3267d69").is_ok());
        for bad in ["", "../x", "b1a9c0e9-d987-4042-ae91-78d6a3267d69/../x"] {
            assert!(checked_mbid(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn years_come_from_partial_dates() {
        assert_eq!(year_of(Some("2001-03-12")), Some(2001));
        assert_eq!(year_of(Some("2001")), Some(2001));
        assert_eq!(year_of(Some("")), None);
        assert_eq!(year_of(Some("n/a?")), None);
        assert_eq!(year_of(None), None);
    }

    #[tokio::test(start_paused = true)]
    async fn limiter_spaces_slots_by_the_interval() {
        let limiter = RateLimiter::new(Duration::from_secs(1));
        let start = Instant::now();
        limiter.acquire().await;
        assert_eq!(start.elapsed(), Duration::ZERO);
        limiter.acquire().await;
        limiter.acquire().await;
        assert_eq!(start.elapsed(), Duration::from_secs(2));
    }

    #[tokio::test(start_paused = true)]
    async fn limiter_does_not_delay_a_caller_arriving_after_the_interval() {
        let limiter = RateLimiter::new(Duration::from_secs(1));
        limiter.acquire().await;
        tokio::time::sleep(Duration::from_secs(5)).await;
        let before = Instant::now();
        limiter.acquire().await;
        assert_eq!(before.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn defer_also_pushes_back_a_caller_already_waiting() {
        let limiter = Arc::new(RateLimiter::new(Duration::from_secs(1)));
        limiter.acquire().await;
        let start = Instant::now();
        let waiting = tokio::spawn({
            let limiter = limiter.clone();
            async move { limiter.acquire().await }
        });
        tokio::task::yield_now().await;
        limiter.defer(Duration::from_secs(5));
        waiting.await.unwrap();
        assert_eq!(start.elapsed(), Duration::from_secs(5));
    }

    #[tokio::test(start_paused = true)]
    async fn defer_keeps_a_waiting_slot_that_already_falls_after_the_pause() {
        let limiter = Arc::new(RateLimiter::new(Duration::from_secs(1)));
        limiter.acquire().await;
        let start = Instant::now();
        let spawn_waiter = |limiter: Arc<RateLimiter>| {
            tokio::spawn(async move {
                limiter.acquire().await;
                start.elapsed()
            })
        };
        let early = spawn_waiter(limiter.clone());
        tokio::task::yield_now().await;
        let late = spawn_waiter(limiter.clone());
        tokio::task::yield_now().await;
        limiter.defer(Duration::from_millis(1500));
        // `late` held the 2 s slot, already past the pause; `early` (1 s) queues again.
        assert_eq!(late.await.unwrap(), Duration::from_secs(2));
        assert_eq!(early.await.unwrap(), Duration::from_secs(3));
    }

    #[tokio::test(start_paused = true)]
    async fn defer_pushes_back_every_following_caller() {
        let limiter = RateLimiter::new(Duration::from_secs(1));
        limiter.acquire().await;
        limiter.defer(Duration::from_secs(5));
        let before = Instant::now();
        limiter.acquire().await;
        assert_eq!(before.elapsed(), Duration::from_secs(5));
    }
}
