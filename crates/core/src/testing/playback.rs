//! Playback test fixture: a `PlaybackService` over the scripted engine and a
//! manual clock, with a small library, no libmpv and no GTK.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::{self, BoxStream};
use tokio::sync::watch;

use super::{
    DEFAULT_DURATION_S, ManualClock, MemoryEnvironment, MemoryRepositories, MemorySecretStore,
    RecordingUiBridge, ScriptedPlayerEngine,
};
use crate::{
    AppError, EntryRef, EventBus, HealthPolicy, MediaKind, NewMediaFile, NewMediaItem, NewParent,
    NewSource, NewWork, NewWorkKind, PlaybackLocator, PlaybackService, PlaybackState,
    PlaybackStatus, Repositories, SettingValue, Settings, SettingsService, SettingsView,
    SourceEntry, SourceError, SourceHealth, SourceKind, SourceProvider, SourceRegistry,
    StreamGateway, UiEvent,
};

/// Folder the default source stands for: where `LocalPath`s point.
pub const ROOT: &str = "/media/films";
pub const SOURCE_ID: &str = "films";
pub const MOVIE_ID: &str = "m1";
pub const MOVIE_PATH: &str = "Alien (1979).mkv";
pub const MOVIE_DURATION_MS: u64 = 7_000_000;
pub const EPISODE_ID: &str = "e1";
pub const EPISODE_PATH: &str = "Severance/S01E01.mkv";
pub const EPISODE_DURATION_MS: u64 = 3_000_000;
pub const SERIES_NAME: &str = "Severance";

/// Source provider that answers like a local folder (`local`) or a share
/// (`share`), counts every call that reaches it, and can go away or lose a
/// file, like a disk unplugged or a file deleted after the scan.
#[derive(Default)]
pub struct CountingSource {
    root: Option<PathBuf>,
    calls: AtomicUsize,
    unreachable: AtomicBool,
    gone: Mutex<BTreeSet<EntryRef>>,
}

impl CountingSource {
    /// Resolves entries under `ROOT` to absolute paths.
    pub fn local() -> Self {
        Self {
            root: Some(PathBuf::from(ROOT)),
            ..Self::default()
        }
    }

    /// Resolves entries to the stream gateway, like an SMB share.
    pub fn share() -> Self {
        Self::default()
    }

    /// Calls that reached the provider (`health`, `locate`, `read_at`).
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    pub fn set_unreachable(&self, unreachable: bool) {
        self.unreachable.store(unreachable, Ordering::SeqCst);
    }

    /// The file disappears from the source: `locate` says `NotFound`.
    pub fn remove(&self, rel_path: &str) {
        let entry = EntryRef::new(rel_path).expect("valid test path");
        self.gone.lock().unwrap().insert(entry);
    }

    fn call(&self) -> Result<(), SourceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.unreachable.load(Ordering::SeqCst) {
            return Err(SourceError::Unreachable("débranché".into()));
        }
        Ok(())
    }
}

#[async_trait]
impl SourceProvider for CountingSource {
    async fn health(&self) -> SourceHealth {
        match self.call() {
            Ok(()) => SourceHealth::Online,
            Err(_) => SourceHealth::Unreachable,
        }
    }

    fn enumerate(&self) -> BoxStream<'_, Result<SourceEntry, SourceError>> {
        stream::empty().boxed()
    }

    async fn locate(&self, entry: &EntryRef) -> Result<PlaybackLocator, SourceError> {
        self.call()?;
        if self.gone.lock().unwrap().contains(entry) {
            return Err(SourceError::NotFound(entry.clone()));
        }
        Ok(match &self.root {
            Some(root) => PlaybackLocator::LocalPath(
                entry
                    .components()
                    .fold(root.clone(), |path, part| path.join(part)),
            ),
            // Nothing to read: `read_at` always answers end of file.
            None => PlaybackLocator::Gateway {
                entry: entry.clone(),
                size: 0,
            },
        })
    }

    async fn read_at(&self, _: &EntryRef, _: u64, _: &mut [u8]) -> Result<usize, SourceError> {
        self.call()?;
        Ok(0)
    }
}

/// A `PlaybackService` wired to fakes. Fields are public so a test (or a
/// later service sharing the clock and the repositories, like resume) can
/// reach whatever it needs to assert on.
pub struct PlaybackFixture {
    pub service: PlaybackService,
    pub engine: Arc<ScriptedPlayerEngine>,
    /// Drives every time-based behaviour of services built on this fixture.
    pub clock: Arc<ManualClock>,
    pub repos: Repositories,
    pub registry: SourceRegistry,
    /// Receives the service's events only: the registry has its own bridge.
    pub ui: Arc<RecordingUiBridge>,
    /// The default local source `SOURCE_ID`; registered by `new` and
    /// `with_gateway` only, not by `empty`.
    pub disk: Arc<CountingSource>,
    /// Whether the video surface is drawn: flip it to move `video_active`.
    pub drawn: watch::Sender<bool>,
    /// The service reads `playback.auto_resume` from it, hot.
    pub settings: SettingsService,
    gateway: Option<Arc<dyn StreamGateway>>,
}

impl PlaybackFixture {
    /// A local source with one movie (`MOVIE_ID`) and one episode
    /// (`EPISODE_ID`, of `SERIES_NAME`), both present, the source online.
    pub async fn new() -> Self {
        let fixture = Self::empty(None).await;
        fixture.seed_library().await;
        fixture
    }

    /// `new`, with a stream gateway.
    pub async fn with_gateway(gateway: Arc<dyn StreamGateway>) -> Self {
        let fixture = Self::empty(Some(gateway)).await;
        fixture.seed_library().await;
        fixture
    }

    /// No source and no work; `gateway` serves the files `new` cannot read
    /// from a disk. The registry opens its circuit at the first failure, so
    /// `take_offline` is enough to make a source unreachable.
    pub async fn empty(gateway: Option<Arc<dyn StreamGateway>>) -> Self {
        let engine = Arc::new(ScriptedPlayerEngine::default());
        let clock = Arc::new(ManualClock::new(0));
        let repos = MemoryRepositories::new(clock.clone()).repositories();
        let registry = SourceRegistry::new(
            SettingsView::fixed(Settings::default()),
            EventBus::new(),
            Arc::new(RecordingUiBridge::default()),
            HealthPolicy {
                max_failures: 1,
                ..HealthPolicy::default()
            },
        );
        let ui = Arc::new(RecordingUiBridge::default());
        let drawn = watch::Sender::new(true);
        let settings = SettingsService::load(
            repos.settings.clone(),
            Arc::new(MemoryEnvironment::default()),
            Arc::new(MemorySecretStore::default()),
        )
        .await;
        Self {
            service: PlaybackService::new(
                Some(engine.clone()),
                drawn.subscribe(),
                repos.media.clone(),
                repos.progress.clone(),
                repos.sources.clone(),
                registry.clone(),
                gateway.clone(),
                settings.view(),
                clock.clone(),
                ui.clone(),
            ),
            engine,
            clock,
            repos,
            registry,
            ui,
            disk: Arc::new(CountingSource::local()),
            drawn,
            settings,
            gateway,
        }
    }

    /// Another service over the same engine, repositories, clock, settings
    /// and interface: the app started again. Only one of them should `run`.
    pub fn restart(&self) -> PlaybackService {
        PlaybackService::new(
            Some(self.engine.clone()),
            self.drawn.subscribe(),
            self.repos.media.clone(),
            self.repos.progress.clone(),
            self.repos.sources.clone(),
            self.registry.clone(),
            self.gateway.clone(),
            self.settings.view(),
            self.clock.clone(),
            self.ui.clone(),
        )
    }

    /// Turns `playback.auto_resume` on or off, as the settings screen would.
    pub async fn set_auto_resume(&self, on: bool) {
        self.settings
            .update(vec![(
                "playback.auto_resume".to_owned(),
                SettingValue::Bool(on),
            )])
            .await
            .unwrap();
    }

    async fn seed_library(&self) {
        self.add_source(SOURCE_ID, SourceKind::Local, self.disk.clone())
            .await;
        let files = [
            NewMediaFile {
                id: "f-movie".into(),
                rel_path: MOVIE_PATH.into(),
                size: 1,
                mtime_ms: 1,
                audio_tags: None,
            },
            NewMediaFile {
                id: "f-episode".into(),
                rel_path: EPISODE_PATH.into(),
                size: 1,
                mtime_ms: 1,
                audio_tags: None,
            },
        ];
        self.repos
            .media
            .upsert_files(SOURCE_ID, 1, &files)
            .await
            .unwrap();
        let work = |file: &str, item: &str, title: &str, duration_ms, kind| NewWork {
            file_id: file.into(),
            item_id: item.into(),
            key: item.into(),
            title: title.into(),
            sort_title: title.to_lowercase(),
            duration_ms: Some(duration_ms),
            confidence: 1.0,
            kind,
        };
        self.repos
            .library
            .attach_works(&[
                work(
                    "f-movie",
                    MOVIE_ID,
                    "Alien",
                    MOVIE_DURATION_MS,
                    NewWorkKind::Movie { year: Some(1979) },
                ),
                work(
                    "f-episode",
                    EPISODE_ID,
                    "Good News About Hell",
                    EPISODE_DURATION_MS,
                    NewWorkKind::Episode {
                        series: NewParent {
                            id: "s1".into(),
                            key: SERIES_NAME.to_lowercase(),
                            name: SERIES_NAME.into(),
                            sort_name: SERIES_NAME.to_lowercase(),
                            year: Some(2022),
                        },
                        season_id: "s1-1".into(),
                        season: 1,
                        episode: 1,
                    },
                ),
            ])
            .await
            .unwrap();
    }

    /// Inserts a source and registers its provider (online).
    pub async fn add_source(
        &self,
        source_id: &str,
        kind: SourceKind,
        provider: Arc<dyn SourceProvider>,
    ) {
        self.repos
            .sources
            .insert(NewSource {
                id: source_id.into(),
                kind,
                name: source_id.into(),
                location: ROOT.into(),
                credential_ref: None,
            })
            .await
            .unwrap();
        self.registry.register(source_id, provider);
    }

    /// A source with one work and its files, `(file id, path, missing)`.
    /// Files of an existing work are added to it.
    pub async fn seed(
        &self,
        source_id: &str,
        kind: SourceKind,
        provider: Arc<dyn SourceProvider>,
        item_id: &str,
        files: &[(&str, &str, bool)],
    ) {
        self.add_source(source_id, kind, provider).await;
        let new_files: Vec<_> = files
            .iter()
            .map(|(id, path, _)| NewMediaFile {
                id: (*id).into(),
                rel_path: (*path).into(),
                size: 1,
                mtime_ms: 1,
                audio_tags: None,
            })
            .collect();
        let media = &self.repos.media;
        media.upsert_files(source_id, 1, &new_files).await.unwrap();
        if media.get_item(item_id).await.unwrap().is_none() {
            media
                .insert_item(NewMediaItem {
                    id: item_id.into(),
                    kind: MediaKind::Movie,
                    title: "Alien".into(),
                    sort_title: "alien".into(),
                    duration_ms: Some(MOVIE_DURATION_MS),
                })
                .await
                .unwrap();
        }
        for (id, _, _) in files {
            media.link_file(id, item_id).await.unwrap();
        }
        let missing: Vec<String> = files
            .iter()
            .filter(|(_, _, missing)| *missing)
            .map(|(id, _, _)| (*id).into())
            .collect();
        media.mark_missing(source_id, &missing).await.unwrap();
    }

    /// Makes the source unreachable for the registry, like the monitor or a
    /// scan would after a failed call. No later call reaches the provider.
    pub async fn take_offline(&self, source_id: &str, provider: &CountingSource) {
        provider.set_unreachable(true);
        let guarded = self.registry.provider(source_id).expect("registered");
        let _ = guarded
            .read_at(&EntryRef::new("probe").unwrap(), 0, &mut [])
            .await;
        assert_eq!(
            self.registry.health(source_id),
            Some(SourceHealth::Unreachable)
        );
    }

    /// Reverse of `take_offline`: registering again resets the circuit.
    pub fn bring_online(&self, source_id: &str, provider: Arc<CountingSource>) {
        provider.set_unreachable(false);
        self.registry.register(source_id, provider);
    }

    /// Runs the service's event loop in the background.
    pub fn start(&self) {
        tokio::spawn(self.service.clone().run());
    }

    /// `play`, expected to be accepted.
    pub async fn play(&self, media_item_id: &str) {
        self.service.play(media_item_id).await.unwrap();
    }

    /// `play`, then the engine opens the file, as long as the work says:
    /// returns once playing. Needs `start`.
    pub async fn play_until_playing(&self, media_item_id: &str) -> PlaybackState {
        self.play(media_item_id).await;
        // mpv reports `pause` going false after the `SetPaused(false)` of a
        // play; the scripted engine does not, and a file opened while the
        // service still believes the engine paused would stay `Paused`.
        self.engine.set_paused(false);
        let duration_s = self
            .service
            .state()
            .duration_ms
            .map_or(DEFAULT_DURATION_S, |ms| {
                Duration::from_millis(ms).as_secs_f64()
            });
        self.engine.open_current_with(duration_s);
        self.reach_status(PlaybackStatus::Playing).await
    }

    /// Moves the manual clock, then lets every task apply what is pending.
    /// Tokio's own time is not moved by `by`. Needs `start_paused`, like
    /// `settle`.
    pub async fn advance_clock(&self, by: Duration) {
        self.clock
            .advance(u64::try_from(by.as_millis()).expect("a sane duration"));
        self.settle().await;
    }

    /// Returns once every task waits, so the event loop has applied every
    /// event already emitted. Needs `start_paused`: tokio then only moves
    /// its paused clock once every task is idle. Without it this is a real
    /// 20 ms sleep, and a race; use `reach` there instead.
    pub async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    /// The first state, current or future, that `done` accepts.
    pub async fn reach(&self, mut done: impl FnMut(&PlaybackState) -> bool) -> PlaybackState {
        let mut states = self.service.subscribe();
        tokio::time::timeout(Duration::from_secs(5), states.wait_for(|s| done(s)))
            .await
            .expect("state not reached")
            .unwrap()
            .clone()
    }

    pub async fn reach_status(&self, status: PlaybackStatus) -> PlaybackState {
        self.reach(|s| s.status == status).await
    }

    /// Playback states sent to the interface, in order.
    pub fn playback_events(&self) -> Vec<PlaybackState> {
        self.ui
            .events()
            .into_iter()
            .filter_map(|event| match event {
                UiEvent::Playback { state } => Some(state),
                _ => None,
            })
            .collect()
    }

    /// `AppError` code of a `play`, expected to be refused.
    pub async fn play_error(&self, media_item_id: &str) -> AppError {
        self.service.play(media_item_id).await.unwrap_err()
    }
}
