//! Playback service (ARCHITECTURE §5.1, §8 « Flux : lancer un film »): one
//! playback state, shared by every client through a `watch` channel. A slow
//! client only ever sees the latest value, never a backlog.
//!
//! The state is driven by the engine's events, in `run`. Resume points and
//! the watched flag (#60), the next episode (#61) and the music queue (#62)
//! hook into that same event loop.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};
use tokio::time::Instant;

use crate::repository::not_found;
use crate::{
    AppError, EndReason, EntryRef, LoadId, MediaFile, MediaKind, MediaRepository, PlayTarget,
    PlaybackLocator, PlayerCommand, PlayerEngine, PlayerError, PlayerEvent, SourceError,
    SourceHealth, SourceKind, SourceProvider, SourceRegistry, SourceRepository, UiBridge, UiEvent,
};

/// The source is `Unreachable` (or not loaded): refused at once, without
/// waiting for a network deadline (C6).
pub const SOURCE_UNREACHABLE: &str = "source_unreachable";
/// The file is on a share, and the stream gateway (#63) is not there yet.
pub const SMB_PLAYBACK_UNAVAILABLE: &str = "smb_playback_unavailable";
/// libmpv could not start, or the engine is gone.
pub const PLAYER_UNAVAILABLE: &str = "player_unavailable";
/// The work has no file left that the last scan saw.
pub const FILE_MISSING: &str = "file_missing";
/// A control (pause, seek) with no file open.
pub const NOT_PLAYING: &str = "not_playing";
/// The engine refused the file or failed while playing it.
pub const PLAYBACK_FAILED: &str = "playback_failed";
/// The share refused the stored credentials.
pub const CREDENTIALS_REFUSED: &str = "credentials_refused";
/// A newer `play` or a `stop` arrived while this `play` was locating its file.
pub const PLAYBACK_CANCELLED: &str = "playback_cancelled";

/// Progress alone reaches the interface at most this often; any other change
/// is sent at once. The engine already limits positions to 4 per second.
pub const UI_PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// mpv's own default.
const DEFAULT_VOLUME: u8 = 100;

/// Loopback stream gateway (ADR-0004 §2, #63): mpv reads a share through
/// `http://127.0.0.1:<port>/stream/<token>`, never through `smb://`.
#[async_trait]
pub trait StreamGateway: Send + Sync {
    /// Opens a session serving `entry` through `provider.read_at` and returns
    /// the loopback target for mpv. The gateway keeps one session: opening a
    /// new one revokes the previous token.
    async fn open(
        &self,
        provider: Arc<dyn SourceProvider>,
        entry: EntryRef,
    ) -> Result<PlayTarget, AppError>;

    /// Revokes the current session's token, if any: playback stopped.
    fn close(&self);

    /// Revokes the session serving `target` if it is still open, and no
    /// other: a cancelled `play` must neither leave its token valid nor cut
    /// a newer session. A target the gateway does not serve is ignored.
    fn revoke(&self, target: &PlayTarget);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum PlaybackStatus {
    #[default]
    Idle,
    /// `Load` sent, the file is not open yet.
    Loading,
    Playing,
    Paused,
    /// The file played to its end.
    Ended,
    /// See `PlaybackState::error`.
    Error,
}

/// The one playback state, the same for the TV and the phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct PlaybackState {
    pub status: PlaybackStatus,
    /// `None` when idle, or for a file opened outside the library.
    pub media_item_id: Option<String>,
    pub title: Option<String>,
    pub kind: Option<MediaKind>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub position_ms: u64,
    /// From the library until the engine knows better; `None` if unknown.
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub duration_ms: Option<u64>,
    /// 0 to 100.
    pub volume: u8,
    /// A file is open and its video is drawn under the interface: the TV
    /// interface turns transparent (ADR-0002, plan A). Stays `false` without
    /// a drawn video, or for a music track, so the interface never shows
    /// through an empty window.
    pub video_active: bool,
    /// Why playback stopped, while `status` is `Error`.
    pub error: Option<AppError>,
}

impl Default for PlaybackState {
    fn default() -> Self {
        Self {
            status: PlaybackStatus::Idle,
            media_item_id: None,
            title: None,
            kind: None,
            position_ms: 0,
            duration_ms: None,
            volume: DEFAULT_VOLUME,
            video_active: false,
            error: None,
        }
    }
}

impl PlaybackState {
    /// A file is open in the engine.
    pub fn is_open(&self) -> bool {
        matches!(
            self.status,
            PlaybackStatus::Playing | PlaybackStatus::Paused
        )
    }

    fn idle(volume: u8) -> Self {
        Self {
            volume,
            ..Self::default()
        }
    }

    /// Equal but for the position and duration: what the interface may get late.
    fn same_but_progress(&self, other: &Self) -> bool {
        let strip = |s: &Self| Self {
            position_ms: 0,
            duration_ms: None,
            ..s.clone()
        };
        strip(self) == strip(other)
    }
}

/// Where to seek, in seconds. Serialised as `{ "mode": ..., "seconds": ... }`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum SeekTo {
    Absolute {
        seconds: f64,
    },
    /// From the current position; negative goes back.
    Relative {
        seconds: f64,
    },
}

struct Inner {
    /// `None` when libmpv could not start: the app runs without playback (§9).
    engine: Option<Arc<dyn PlayerEngine>>,
    media: Arc<dyn MediaRepository>,
    /// The kind of a source, from the database: whether a file needs the
    /// gateway is known before any provider call (C6).
    sources: Arc<dyn SourceRepository>,
    registry: SourceRegistry,
    /// `None` until the gateway exists (#63): share files are refused cleanly.
    gateway: Option<Arc<dyn StreamGateway>>,
    ui: Arc<dyn UiBridge>,
    state: watch::Sender<PlaybackState>,
    video_drawn: watch::Receiver<bool>,
    /// Subscribed in `new`, so no event between construction and `run` is lost.
    events: Mutex<Option<broadcast::Receiver<PlayerEvent>>>,
    started: AtomicBool,
    /// Bumped by every `play` and `stop`: a `play` still locating its file
    /// when a newer request arrives gives up instead of loading late.
    request: AtomicU64,
    /// Allocates the identity of each `Load` sent to the engine.
    next_load: AtomicU64,
    /// The load the state is about: the engine's events about any other
    /// (replaced, stopped) are ignored. `None` once stopped. Locked across
    /// the state update, so the pair never disagrees (`update_load`).
    load: Mutex<Option<LoadId>>,
    /// Orders the engine commands of `play` and `stop` with their state.
    commands: tokio::sync::Mutex<()>,
    /// mpv's `pause`, which the state only shows once a file is open:
    /// `toggle_pause` during `Loading` needs it.
    engine_paused: AtomicBool,
    stop: watch::Sender<bool>,
}

#[derive(Clone)]
pub struct PlaybackService {
    inner: Arc<Inner>,
}

/// What the event loop knows of the engine beyond the shared state.
#[derive(Debug, Default)]
struct EngineView {
    paused: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn to_ms(seconds: f64) -> u64 {
    if seconds.is_finite() && seconds > 0.0 {
        (seconds * 1000.0).round() as u64
    } else {
        0
    }
}

fn source_unreachable() -> AppError {
    AppError::new(SOURCE_UNREACHABLE, "La source de ce média est injoignable.").with_suggestion(
        "Vérifiez que le disque ou le partage réseau est connecté, puis réessayez.",
    )
}

fn file_missing() -> AppError {
    AppError::new(FILE_MISSING, "Le fichier de ce média est introuvable.")
        .with_suggestion("Relancez l'analyse de la source.")
}

fn smb_unavailable() -> AppError {
    AppError::new(
        SMB_PLAYBACK_UNAVAILABLE,
        "La lecture depuis un partage réseau n'est pas encore disponible.",
    )
}

fn player_unavailable() -> AppError {
    AppError::new(PLAYER_UNAVAILABLE, "Le lecteur vidéo est indisponible.")
        .with_suggestion("Vérifiez que libmpv est installé, puis redémarrez l'application.")
}

fn not_playing() -> AppError {
    AppError::new(NOT_PLAYING, "Aucune lecture en cours.")
}

fn player_error(error: PlayerError) -> AppError {
    match error {
        PlayerError::EngineStopped => player_unavailable(),
        PlayerError::InvalidTarget(_) | PlayerError::Command(_) => {
            AppError::new(PLAYBACK_FAILED, format!("Lecture impossible : {error}"))
        }
    }
}

fn locate_error(error: SourceError) -> AppError {
    match error {
        SourceError::Unreachable(_) | SourceError::Timeout => source_unreachable(),
        SourceError::NotFound(_) => file_missing(),
        SourceError::CredentialsRefused => AppError::new(
            CREDENTIALS_REFUSED,
            "Le partage refuse les identifiants enregistrés.",
        )
        .with_suggestion("Modifiez la source dans les réglages."),
        SourceError::InvalidEntry(_)
        | SourceError::Unsupported(_)
        | SourceError::Unlisted(_)
        | SourceError::Io(_) => {
            AppError::new(PLAYBACK_FAILED, format!("Lecture impossible : {error}"))
        }
    }
}

/// Reachable sources first, then a stable order: the same work always
/// plays the same file.
fn health_rank(health: Option<SourceHealth>) -> u8 {
    match health {
        Some(SourceHealth::Online) => 0,
        Some(SourceHealth::Slow) => 1,
        Some(SourceHealth::Unreachable) | None => 2,
    }
}

/// One engine event applied to the state. `current` is the load the state
/// is about: events about another file (replaced by a newer `play`, cut by
/// `stop`) arrive late and must change nothing.
fn apply_event(
    state: &mut PlaybackState,
    engine: &mut EngineView,
    current: Option<LoadId>,
    event: PlayerEvent,
) {
    use PlaybackStatus::{Ended, Error, Loading, Paused, Playing};
    let open = state.is_open();
    let ours = |load: LoadId| current == Some(load);
    match event {
        PlayerEvent::FileLoaded(load) if ours(load) => {
            state.status = if engine.paused { Paused } else { Playing };
            state.position_ms = 0;
        }
        PlayerEvent::Position(seconds) if open => state.position_ms = to_ms(seconds),
        PlayerEvent::Duration(seconds) if open || state.status == Loading => {
            state.duration_ms = (seconds.is_finite() && seconds > 0.0).then(|| to_ms(seconds));
        }
        PlayerEvent::Paused(paused) => {
            engine.paused = paused;
            if open {
                state.status = if paused { Paused } else { Playing };
            }
        }
        PlayerEvent::EndFile {
            load,
            reason,
            error,
        } if ours(load) => match reason {
            EndReason::Error => {
                state.status = Error;
                state.error = Some(AppError::new(
                    PLAYBACK_FAILED,
                    match error {
                        Some(detail) => format!("Lecture impossible : {detail}"),
                        None => "Lecture impossible.".to_owned(),
                    },
                ));
            }
            EndReason::Eof => state.status = Ended,
            EndReason::Stop | EndReason::Quit | EndReason::Redirect => {
                *state = PlaybackState::idle(state.volume);
            }
        },
        PlayerEvent::Stopped => {
            state.status = Error;
            state.error = Some(player_unavailable());
        }
        // Another load's file, progress with no file open, or a warning
        // that does not stop playback.
        PlayerEvent::FileLoaded(_)
        | PlayerEvent::EndFile { .. }
        | PlayerEvent::Position(_)
        | PlayerEvent::Duration(_)
        | PlayerEvent::Error(_) => {}
    }
}

/// Next engine event; `Stopped` once the engine is gone. Pending forever
/// without an engine.
async fn next_event(events: &mut Option<broadcast::Receiver<PlayerEvent>>) -> PlayerEvent {
    let Some(receiver) = events.as_mut() else {
        return std::future::pending().await;
    };
    loop {
        match receiver.recv().await {
            Ok(event) => return event,
            // Positions are most of the traffic and the next one repairs
            // them; a lost end of file would only be repaired by the next one.
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => return PlayerEvent::Stopped,
        }
    }
}

/// Forwards the state to the TV interface. Progress alone is sent at most
/// every `UI_PROGRESS_INTERVAL`, always ending on the latest value; any
/// other change goes out at once.
async fn relay(mut states: watch::Receiver<PlaybackState>, ui: Arc<dyn UiBridge>) {
    let mut last: Option<(PlaybackState, Instant)> = None;
    while states.changed().await.is_ok() {
        loop {
            let state = states.borrow_and_update().clone();
            if let Some((sent, at)) = &last {
                if *sent == state {
                    break;
                }
                let due = *at + UI_PROGRESS_INTERVAL;
                if sent.same_but_progress(&state) && Instant::now() < due {
                    tokio::select! {
                        () = tokio::time::sleep_until(due) => {}
                        changed = states.changed() => if changed.is_err() {
                            return;
                        },
                    }
                    continue;
                }
            }
            ui.send(UiEvent::Playback {
                state: state.clone(),
            });
            last = Some((state, Instant::now()));
            break;
        }
    }
}

impl PlaybackService {
    /// `video_drawn` is the video surface's renderer state (`true` while the
    /// video is drawn); a closed channel holding `false` when there is none.
    pub fn new(
        engine: Option<Arc<dyn PlayerEngine>>,
        video_drawn: watch::Receiver<bool>,
        media: Arc<dyn MediaRepository>,
        sources: Arc<dyn SourceRepository>,
        registry: SourceRegistry,
        gateway: Option<Arc<dyn StreamGateway>>,
        ui: Arc<dyn UiBridge>,
    ) -> Self {
        let events = engine.as_ref().map(|engine| engine.subscribe());
        Self {
            inner: Arc::new(Inner {
                engine,
                media,
                sources,
                registry,
                gateway,
                ui,
                state: watch::channel(PlaybackState::default()).0,
                video_drawn,
                events: Mutex::new(events),
                started: AtomicBool::new(false),
                request: AtomicU64::new(0),
                next_load: AtomicU64::new(0),
                load: Mutex::new(None),
                commands: tokio::sync::Mutex::new(()),
                engine_paused: AtomicBool::new(false),
                stop: watch::channel(false).0,
            }),
        }
    }

    /// Follows the engine and feeds the interface until `shutdown`. The
    /// composition root spawns it once; a second call returns at once.
    pub async fn run(self) {
        if self.inner.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let events = lock(&self.inner.events).take();
        let mut stop = self.inner.stop.subscribe();
        let relay = relay(self.inner.state.subscribe(), Arc::clone(&self.inner.ui));
        tokio::select! {
            ((), ()) = async { tokio::join!(self.follow(events), relay) } => {}
            _ = stop.wait_for(|stopping| *stopping) => {}
        }
    }

    /// Ends `run`. Commands keep working, the state no longer follows the engine.
    pub fn shutdown(&self) {
        self.inner.stop.send_replace(true);
    }

    /// The current state: what a client shows when it (re)subscribes.
    pub fn state(&self) -> PlaybackState {
        self.inner.state.borrow().clone()
    }

    /// Every change of the state. A slow receiver skips values and only
    /// sees the latest one (the control API's WebSocket, #64).
    pub fn subscribe(&self) -> watch::Receiver<PlaybackState> {
        self.inner.state.subscribe()
    }

    /// Plays a work of the library from the start. Fails at once with
    /// `source_unreachable` when the registry already knows its source is
    /// down: no network call, no wait for a deadline (C6).
    pub async fn play(&self, media_item_id: &str) -> Result<(), AppError> {
        let request = self.inner.request.fetch_add(1, Ordering::SeqCst) + 1;
        let engine = self.engine()?;
        let item = self
            .inner
            .media
            .get_item(media_item_id)
            .await?
            .ok_or_else(|| not_found("Média", media_item_id))?;
        let files = self.inner.media.list_item_files(media_item_id).await?;
        let file = self.pick(files)?;
        let target = self.locate(&file).await?;
        let loading = PlaybackState {
            media_item_id: Some(item.id),
            title: Some(item.title),
            kind: Some(item.kind),
            duration_ms: item.duration_ms,
            ..PlaybackState::default()
        };
        self.load(engine, request, target, loading).await
    }

    /// Plays a file outside the library, shown with no work and no title
    /// (development hook `OPEN_MOSAIK_DEV_PLAY`).
    pub async fn play_file(&self, target: PlayTarget) -> Result<(), AppError> {
        let request = self.inner.request.fetch_add(1, Ordering::SeqCst) + 1;
        let engine = self.engine()?;
        self.load(engine, request, target, PlaybackState::default())
            .await
    }

    /// Sends `target` to the engine as a new load, unless a newer `play` or
    /// a `stop` came after `request`. `loading` describes the work.
    async fn load(
        &self,
        engine: &Arc<dyn PlayerEngine>,
        request: u64,
        target: PlayTarget,
        loading: PlaybackState,
    ) -> Result<(), AppError> {
        let _commands = self.inner.commands.lock().await;
        if self.inner.request.load(Ordering::SeqCst) != request {
            // A `stop` may have closed the gateway before this `play` opened
            // its session: that token must not outlive the cancellation.
            if let Some(gateway) = &self.inner.gateway {
                gateway.revoke(&target);
            }
            return Err(AppError::new(PLAYBACK_CANCELLED, "Lecture annulée."));
        }
        let load = LoadId(self.inner.next_load.fetch_add(1, Ordering::SeqCst) + 1);
        // Before the command: from now on, only this load's events count.
        self.update_load(|current, state| {
            *current = Some(load);
            *state = PlaybackState {
                status: PlaybackStatus::Loading,
                volume: state.volume,
                ..loading
            };
        });
        // mpv keeps `pause` from one file to the next: a new file starts playing.
        let sent = match engine.send(PlayerCommand::SetPaused(false)).await {
            Ok(()) => {
                self.inner.engine_paused.store(false, Ordering::SeqCst);
                engine
                    .send(PlayerCommand::Load {
                        load,
                        target,
                        start_s: None,
                    })
                    .await
            }
            Err(e) => Err(e),
        };
        let Err(e) = sent else {
            return Ok(());
        };
        // The previous file, if any, is still open in the engine, but the
        // state no longer follows it: stop it rather than let it play unseen.
        if !matches!(e, PlayerError::EngineStopped) {
            let _ = engine.send(PlayerCommand::Stop).await;
        }
        let error = player_error(e);
        self.update(|state| {
            state.status = PlaybackStatus::Error;
            state.error = Some(error.clone());
        });
        Err(error)
    }

    pub async fn pause(&self) -> Result<(), AppError> {
        self.set_paused(true).await
    }

    pub async fn resume(&self) -> Result<(), AppError> {
        self.set_paused(false).await
    }

    pub async fn toggle_pause(&self) -> Result<(), AppError> {
        // While loading, the state is neither `Playing` nor `Paused`: the
        // engine's own `pause` says which way to toggle.
        let paused = match self.state().status {
            PlaybackStatus::Loading => self.inner.engine_paused.load(Ordering::SeqCst),
            status => status == PlaybackStatus::Paused,
        };
        self.set_paused(!paused).await
    }

    /// The state changes when the engine confirms (`Paused` event).
    async fn set_paused(&self, paused: bool) -> Result<(), AppError> {
        let engine = self.engine()?;
        let state = self.state();
        if !(state.is_open() || state.status == PlaybackStatus::Loading) {
            return Err(not_playing());
        }
        engine
            .send(PlayerCommand::SetPaused(paused))
            .await
            .map_err(player_error)?;
        self.inner.engine_paused.store(paused, Ordering::SeqCst);
        Ok(())
    }

    /// Clamped to the file: before 0 or past the known duration, it stops there.
    pub async fn seek(&self, to: SeekTo) -> Result<(), AppError> {
        let engine = self.engine()?;
        let state = self.state();
        if !state.is_open() {
            return Err(not_playing());
        }
        let seconds = match to {
            SeekTo::Absolute { seconds } => seconds,
            SeekTo::Relative { seconds } => state.position_ms as f64 / 1000.0 + seconds,
        };
        if !seconds.is_finite() {
            return Err(AppError::validation("seconds", "Position invalide."));
        }
        let mut target = seconds.max(0.0);
        if let Some(duration_ms) = state.duration_ms {
            target = target.min(duration_ms as f64 / 1000.0);
        }
        engine
            .send(PlayerCommand::Seek { position_s: target })
            .await
            .map_err(player_error)?;
        // Shown at once; the engine's exact position follows. Two quick
        // relative seeks then add up instead of starting from the same point.
        self.update(|state| {
            if state.is_open() {
                state.position_ms = to_ms(target);
            }
        });
        Ok(())
    }

    /// 0 to 100; above is clamped. The engine reports no volume, so the
    /// state keeps the last value it accepted.
    pub async fn set_volume(&self, volume: u8) -> Result<(), AppError> {
        let volume = volume.min(100);
        self.engine()?
            .send(PlayerCommand::SetVolume(f64::from(volume)))
            .await
            .map_err(player_error)?;
        self.update(|state| state.volume = volume);
        Ok(())
    }

    /// Stops playback and goes back to idle. Also cancels a `play` still
    /// locating its file.
    pub async fn stop(&self) -> Result<(), AppError> {
        self.inner.request.fetch_add(1, Ordering::SeqCst);
        let engine = self.engine()?;
        let _commands = self.inner.commands.lock().await;
        // Before the command: the end of the stopped file, and a `FileLoaded`
        // it may still have queued, must not show it playing again.
        let previous = std::mem::take(&mut *lock(&self.inner.load));
        if let Err(e) = engine.send(PlayerCommand::Stop).await {
            // Still playing: keep following it. No `play` ran meanwhile, it
            // needs the `commands` lock held here.
            *lock(&self.inner.load) = previous;
            return Err(player_error(e));
        }
        if let Some(gateway) = &self.inner.gateway {
            gateway.close();
        }
        self.update(|state| *state = PlaybackState::idle(state.volume));
        Ok(())
    }

    fn engine(&self) -> Result<&Arc<dyn PlayerEngine>, AppError> {
        self.inner.engine.as_ref().ok_or_else(player_unavailable)
    }

    /// A file the last scan saw, on the most reachable source.
    fn pick(&self, files: Vec<MediaFile>) -> Result<MediaFile, AppError> {
        files
            .into_iter()
            .filter(|file| file.missing_since_ms.is_none())
            .min_by_key(|file| {
                (
                    health_rank(self.inner.registry.health(&file.source_id)),
                    file.source_id.clone(),
                    file.rel_path.clone(),
                )
            })
            .ok_or_else(file_missing)
    }

    /// Turns a library file into what mpv may open: an absolute path, or the
    /// loopback gateway for a share (never `smb://`, ADR-0004).
    async fn locate(&self, file: &MediaFile) -> Result<PlayTarget, AppError> {
        // The registry's last known state: no call to the provider (C6).
        match self.inner.registry.health(&file.source_id) {
            Some(SourceHealth::Online | SourceHealth::Slow) => {}
            Some(SourceHealth::Unreachable) | None => return Err(source_unreachable()),
        }
        let provider = self
            .inner
            .registry
            .provider(&file.source_id)
            .ok_or_else(source_unreachable)?;
        // mpv only reads a local disk itself. Without the gateway, any other
        // source is refused from the database, before the provider: asking
        // it would open the file over the network only to refuse it (C6).
        if self.inner.gateway.is_none() {
            match self.inner.sources.get(&file.source_id).await? {
                Some(source) if source.kind == SourceKind::Local => {}
                Some(_) => return Err(smb_unavailable()),
                None => return Err(source_unreachable()),
            }
        }
        let entry = EntryRef::new(file.rel_path.clone()).map_err(locate_error)?;
        match provider.locate(&entry).await.map_err(locate_error)? {
            PlaybackLocator::LocalPath(path) => PlayTarget::file(path).map_err(player_error),
            PlaybackLocator::Gateway(entry) => match &self.inner.gateway {
                Some(gateway) => gateway.open(provider, entry).await,
                None => Err(smb_unavailable()),
            },
        }
    }

    /// `update`, with the current load: both change together.
    fn update_load(&self, change: impl FnOnce(&mut Option<LoadId>, &mut PlaybackState)) {
        let mut load = lock(&self.inner.load);
        self.update(|state| change(&mut load, state));
    }

    /// Applies `change` and publishes the result if it differs.
    fn update(&self, change: impl FnOnce(&mut PlaybackState)) {
        let drawn = *self.inner.video_drawn.borrow();
        self.inner.state.send_if_modified(|state| {
            let before = state.clone();
            change(state);
            // A track has no video to show: the interface stays on screen.
            state.video_active = drawn && state.is_open() && state.kind != Some(MediaKind::Track);
            *state != before
        });
    }

    async fn follow(&self, mut events: Option<broadcast::Receiver<PlayerEvent>>) {
        let mut drawn = self.inner.video_drawn.clone();
        let mut drawn_open = true;
        let mut engine = EngineView::default();
        loop {
            tokio::select! {
                event = next_event(&mut events) => {
                    if event == PlayerEvent::Stopped {
                        events = None;
                    }
                    if let PlayerEvent::Paused(paused) = event {
                        self.inner.engine_paused.store(paused, Ordering::SeqCst);
                    }
                    self.update_load(|current, state| {
                        apply_event(state, &mut engine, *current, event);
                    });
                }
                // A closed channel keeps its last value: stop polling it.
                changed = drawn.changed(), if drawn_open => {
                    drawn_open = changed.is_ok();
                    self.update(|_| {});
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
