use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize};

use futures_util::StreamExt;
use futures_util::stream::{self, BoxStream};

use super::*;
use crate::testing::{
    ManualClock, MemoryRepositories, MemorySourceProvider, RecordingUiBridge, ScriptedPlayerEngine,
};
use crate::{
    EventBus, HealthPolicy, NewMediaFile, NewMediaItem, NewSource, Repositories, Settings,
    SettingsView, SourceEntry, SourceKind,
};

const ROOT: &str = "/media/films";

/// Provider whose `locate` answers like a local folder (`root` set) or a
/// share, and which counts every call that reaches it.
#[derive(Default)]
struct CountingProvider {
    root: Option<PathBuf>,
    calls: AtomicUsize,
    unreachable: AtomicBool,
}

impl CountingProvider {
    fn local() -> Self {
        Self {
            root: Some(PathBuf::from(ROOT)),
            ..Self::default()
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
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
impl SourceProvider for CountingProvider {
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
        Ok(match &self.root {
            Some(root) => PlaybackLocator::LocalPath(
                entry
                    .components()
                    .fold(root.clone(), |path, part| path.join(part)),
            ),
            None => PlaybackLocator::Gateway(entry.clone()),
        })
    }

    async fn read_at(&self, _: &EntryRef, _: u64, _: &mut [u8]) -> Result<usize, SourceError> {
        self.call()?;
        Ok(0)
    }
}

/// Stands in for #63: hands out a loopback target per entry.
#[derive(Default)]
struct StubGateway {
    closed: AtomicUsize,
    revoked: Mutex<Vec<PlayTarget>>,
    /// Locked by a test to keep `open` waiting.
    hold: tokio::sync::Mutex<()>,
    opening: tokio::sync::Notify,
}

fn gateway_target() -> PlayTarget {
    PlayTarget::loopback(41234, "stream/token").unwrap()
}

#[async_trait]
impl StreamGateway for StubGateway {
    async fn open(&self, _: Arc<dyn SourceProvider>, _: EntryRef) -> Result<PlayTarget, AppError> {
        self.opening.notify_one();
        let _held = self.hold.lock().await;
        Ok(gateway_target())
    }

    fn close(&self) {
        self.closed.fetch_add(1, Ordering::SeqCst);
    }

    fn revoke(&self, target: &PlayTarget) {
        self.revoked.lock().unwrap().push(target.clone());
    }
}

struct Fixture {
    service: PlaybackService,
    engine: Arc<ScriptedPlayerEngine>,
    repos: Repositories,
    registry: SourceRegistry,
    ui: Arc<RecordingUiBridge>,
    drawn: watch::Sender<bool>,
}

fn registry(policy: HealthPolicy) -> SourceRegistry {
    SourceRegistry::new(
        SettingsView::fixed(Settings::default()),
        EventBus::new(),
        // Apart from the service's bridge: only playback events are asserted.
        Arc::new(RecordingUiBridge::default()),
        policy,
    )
}

fn fixture_with(gateway: Option<Arc<dyn StreamGateway>>, policy: HealthPolicy) -> Fixture {
    let engine = Arc::new(ScriptedPlayerEngine::default());
    let repos = MemoryRepositories::new(Arc::new(ManualClock::new(0))).repositories();
    let registry = registry(policy);
    let ui = Arc::new(RecordingUiBridge::default());
    let (drawn, video_drawn) = watch::channel(true);
    let service = PlaybackService::new(
        Some(engine.clone()),
        video_drawn,
        repos.media.clone(),
        repos.sources.clone(),
        registry.clone(),
        gateway,
        ui.clone(),
    );
    Fixture {
        service,
        engine,
        repos,
        registry,
        ui,
        drawn,
    }
}

fn fixture() -> Fixture {
    fixture_with(None, HealthPolicy::default())
}

impl Fixture {
    /// A source with one work and its files, `(file id, path, missing)`.
    async fn seed(
        &self,
        source_id: &str,
        kind: SourceKind,
        provider: Arc<dyn SourceProvider>,
        item_id: &str,
        files: &[(&str, &str, bool)],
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
        self.repos
            .media
            .upsert_files(source_id, 1, &new_files)
            .await
            .unwrap();
        if self.repos.media.get_item(item_id).await.unwrap().is_none() {
            self.repos
                .media
                .insert_item(NewMediaItem {
                    id: item_id.into(),
                    kind: MediaKind::Movie,
                    title: "Alien".into(),
                    sort_title: "alien".into(),
                    duration_ms: Some(7_000_000),
                })
                .await
                .unwrap();
        }
        for (id, _, _) in files {
            self.repos.media.link_file(id, item_id).await.unwrap();
        }
        let missing: Vec<String> = files
            .iter()
            .filter(|(_, _, missing)| *missing)
            .map(|(id, _, _)| (*id).into())
            .collect();
        self.repos
            .media
            .mark_missing(source_id, &missing)
            .await
            .unwrap();
    }

    async fn seed_local(&self) -> Arc<CountingProvider> {
        let provider = Arc::new(CountingProvider::local());
        self.seed(
            "films",
            SourceKind::Local,
            provider.clone(),
            "m1",
            &[("f1", "Alien (1979).mkv", false)],
        )
        .await;
        provider
    }

    fn start(&self) {
        tokio::spawn(self.service.clone().run());
    }

    /// The engine opened the file of the latest `Load`.
    fn loaded(&self) {
        self.engine
            .emit(PlayerEvent::FileLoaded(self.engine.last_load()));
    }

    /// The file of the latest `Load` ended.
    fn ended(&self, reason: EndReason) {
        self.engine.emit(PlayerEvent::EndFile {
            load: self.engine.last_load(),
            reason,
            error: None,
        });
    }

    async fn reach(&self, mut done: impl FnMut(&PlaybackState) -> bool) -> PlaybackState {
        let mut states = self.service.subscribe();
        tokio::time::timeout(Duration::from_secs(5), states.wait_for(|s| done(s)))
            .await
            .expect("state not reached")
            .unwrap()
            .clone()
    }

    fn playback_events(&self) -> Vec<PlaybackState> {
        self.ui
            .events()
            .into_iter()
            .filter_map(|event| match event {
                UiEvent::Playback { state } => Some(state),
                _ => None,
            })
            .collect()
    }
}

fn load(load: LoadId, path: &str) -> PlayerCommand {
    PlayerCommand::Load {
        load,
        target: PlayTarget::file(path).unwrap(),
        start_s: None,
    }
}

/// With paused time: returns once every task waits, so the event loop has
/// applied every event already emitted.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(20)).await;
}

#[tokio::test]
async fn playing_a_local_work_loads_its_absolute_path() {
    let f = fixture();
    f.seed_local().await;

    f.service.play("m1").await.unwrap();

    assert_eq!(
        f.engine.commands(),
        vec![
            PlayerCommand::SetPaused(false),
            load(f.engine.last_load(), "/media/films/Alien (1979).mkv")
        ]
    );
    let state = f.service.state();
    assert_eq!(state.status, PlaybackStatus::Loading);
    assert_eq!(state.media_item_id.as_deref(), Some("m1"));
    assert_eq!(
        (state.title.as_deref(), state.kind),
        (Some("Alien"), Some(MediaKind::Movie))
    );
    assert_eq!(state.duration_ms, Some(7_000_000));
}

#[tokio::test]
async fn the_state_follows_the_engine_events() {
    let f = fixture();
    f.seed_local().await;
    f.start();
    f.service.play("m1").await.unwrap();

    f.loaded();
    let state = f.reach(|s| s.status == PlaybackStatus::Playing).await;
    assert!(state.video_active);
    f.engine.emit(PlayerEvent::Duration(120.0));
    f.engine.emit(PlayerEvent::Position(1.5));
    let state = f.reach(|s| s.position_ms == 1_500).await;
    assert_eq!(state.duration_ms, Some(120_000));
    f.engine.emit(PlayerEvent::Paused(true));
    f.reach(|s| s.status == PlaybackStatus::Paused).await;
    f.engine.emit(PlayerEvent::Paused(false));
    f.reach(|s| s.status == PlaybackStatus::Playing).await;
    f.ended(EndReason::Eof);
    let state = f.reach(|s| s.status == PlaybackStatus::Ended).await;
    assert_eq!(state.media_item_id.as_deref(), Some("m1"));
    assert!(!state.video_active);
}

#[tokio::test]
async fn an_engine_failure_ends_in_an_error_state_and_stop_resets_it() {
    let f = fixture();
    f.seed_local().await;
    f.start();
    f.service.play("m1").await.unwrap();

    // Before the file opened: also how the engine reports a deferred load
    // that fails once the renderer is there, long after `send` returned.
    f.engine
        .emit(PlayerEvent::Error("surface vidéo indisponible".into()));
    f.engine.emit(PlayerEvent::EndFile {
        load: f.engine.last_load(),
        reason: EndReason::Error,
        error: Some("codec inconnu".into()),
    });
    let state = f.reach(|s| s.status == PlaybackStatus::Error).await;
    let error = state.error.unwrap();
    assert_eq!(error.code, PLAYBACK_FAILED);
    assert!(error.message.contains("codec inconnu"), "{error:?}");

    f.service.stop().await.unwrap();
    assert_eq!(f.engine.commands().last(), Some(&PlayerCommand::Stop));
    assert_eq!(f.service.state(), PlaybackState::default());
}

#[tokio::test]
async fn stop_resets_the_state_but_keeps_the_volume() {
    let gateway = Arc::new(StubGateway::default());
    let f = fixture_with(Some(gateway.clone()), HealthPolicy::default());
    f.seed_local().await;
    f.start();
    f.service.set_volume(40).await.unwrap();
    f.service.play("m1").await.unwrap();
    f.loaded();
    f.reach(|s| s.status == PlaybackStatus::Playing).await;

    f.service.stop().await.unwrap();
    assert_eq!(f.service.state(), PlaybackState::idle(40));
    assert_eq!(gateway.closed.load(Ordering::SeqCst), 1);
    // The engine's own end of file comes later and changes nothing.
    f.ended(EndReason::Stop);
    f.engine.emit(PlayerEvent::Position(3.0));
    tokio::task::yield_now().await;
    assert_eq!(f.service.state(), PlaybackState::idle(40));
}

#[tokio::test(start_paused = true)]
async fn stopping_while_loading_ignores_the_file_the_engine_still_opens() {
    let f = fixture();
    f.seed_local().await;
    f.start();
    f.service.play("m1").await.unwrap();

    f.service.stop().await.unwrap();
    // Queued before mpv applied `stop`: shown, it would flash the video in.
    f.loaded();
    f.ended(EndReason::Stop);
    settle().await;

    assert_eq!(f.service.state(), PlaybackState::default());
    assert!(
        f.playback_events()
            .iter()
            .all(|s| !s.is_open() && !s.video_active),
        "{:?}",
        f.playback_events()
    );
}

#[tokio::test]
async fn the_end_of_the_previous_file_does_not_end_the_next_one() {
    let f = fixture();
    f.seed_local().await;
    f.start();
    f.service.play("m1").await.unwrap();
    let first = f.engine.last_load();
    f.loaded();
    f.engine.emit(PlayerEvent::Position(50.0));
    f.reach(|s| s.position_ms == 50_000).await;

    f.service.play("m1").await.unwrap();
    f.engine.emit(PlayerEvent::EndFile {
        load: first,
        reason: EndReason::Stop,
        error: None,
    });
    f.loaded();
    let state = f.reach(|s| s.status == PlaybackStatus::Playing).await;
    assert_eq!(
        (state.media_item_id.as_deref(), state.position_ms),
        (Some("m1"), 0)
    );
}

#[tokio::test(start_paused = true)]
async fn two_quick_plays_keep_the_second_work() {
    let f = fixture();
    f.seed_local().await;
    f.seed(
        "films2",
        SourceKind::Local,
        Arc::new(CountingProvider::local()),
        "m2",
        &[("f2", "Heat (1995).mkv", false)],
    )
    .await;
    f.start();

    f.service.play("m1").await.unwrap();
    let first = f.engine.last_load();
    f.service.play("m2").await.unwrap();
    let second = f.engine.last_load();
    assert_ne!(first, second);
    // mpv opened the first file before the second `loadfile` replaced it.
    f.engine.emit(PlayerEvent::FileLoaded(first));
    f.engine.emit(PlayerEvent::EndFile {
        load: first,
        reason: EndReason::Error,
        error: Some("interrompu".into()),
    });
    f.engine.emit(PlayerEvent::EndFile {
        load: first,
        reason: EndReason::Stop,
        error: None,
    });
    settle().await;
    let state = f.service.state();
    assert_eq!(
        (state.status, state.media_item_id.as_deref()),
        (PlaybackStatus::Loading, Some("m2"))
    );

    f.engine.emit(PlayerEvent::FileLoaded(second));
    settle().await;
    let state = f.service.state();
    assert_eq!(
        (
            state.status,
            state.media_item_id.as_deref(),
            state.title.as_deref()
        ),
        (PlaybackStatus::Playing, Some("m2"), Some("Alien"))
    );
}

#[tokio::test]
async fn an_unknown_work_is_not_found() {
    let f = fixture();
    let error = f.service.play("nope").await.unwrap_err();
    assert_eq!(error.code, crate::repository::NOT_FOUND);
    assert!(f.engine.commands().is_empty());
    assert_eq!(f.service.state(), PlaybackState::default());
}

#[tokio::test]
async fn an_unreachable_source_is_refused_without_calling_its_provider() {
    let f = fixture_with(
        None,
        HealthPolicy {
            max_failures: 1,
            ..HealthPolicy::default()
        },
    );
    let provider = f.seed_local().await;
    provider.unreachable.store(true, Ordering::SeqCst);
    // One failed call opens the circuit, as the monitor or a scan would.
    let guarded = f.registry.provider("films").unwrap();
    let _ = guarded
        .read_at(&EntryRef::new("x").unwrap(), 0, &mut [])
        .await;
    assert_eq!(f.registry.health("films"), Some(SourceHealth::Unreachable));
    let calls = provider.calls();

    let error = f.service.play("m1").await.unwrap_err();

    assert_eq!(error.code, SOURCE_UNREACHABLE);
    assert_eq!(error.message, "La source de ce média est injoignable.");
    assert_eq!(provider.calls(), calls);
    assert!(f.engine.commands().is_empty());
}

#[tokio::test]
async fn a_source_that_fails_while_locating_is_unreachable() {
    let f = fixture();
    let provider = f.seed_local().await;
    provider.unreachable.store(true, Ordering::SeqCst);

    let error = f.service.play("m1").await.unwrap_err();

    assert_eq!(error.code, SOURCE_UNREACHABLE);
    assert!(f.engine.commands().is_empty());
}

#[tokio::test]
async fn a_share_file_fails_cleanly_without_the_gateway() {
    let f = fixture();
    let share = Arc::new(CountingProvider::default());
    f.seed(
        "nas",
        SourceKind::Smb,
        share.clone(),
        "m1",
        &[("f1", "Films/heat.mkv", false)],
    )
    .await;
    let calls = share.calls();

    let error = f.service.play("m1").await.unwrap_err();

    assert_eq!(error.code, SMB_PLAYBACK_UNAVAILABLE);
    // Refused from the database: the share was not asked to open the file.
    assert_eq!(share.calls(), calls);
    // Nothing reached mpv, so in particular no `smb://` URL.
    assert!(f.engine.commands().is_empty());
    assert_eq!(f.service.state().status, PlaybackStatus::Idle);
}

#[tokio::test]
async fn a_share_file_plays_through_the_loopback_gateway() {
    let f = fixture_with(
        Some(Arc::new(StubGateway::default())),
        HealthPolicy::default(),
    );
    let share = Arc::new(MemorySourceProvider::default());
    share.put("Films/heat.mkv", b"x", 1);
    f.seed(
        "nas",
        SourceKind::Smb,
        share,
        "m1",
        &[("f1", "Films/heat.mkv", false)],
    )
    .await;

    f.service.play("m1").await.unwrap();

    let commands = f.engine.commands();
    let PlayerCommand::Load { target, .. } = &commands[1] else {
        panic!("{commands:?}");
    };
    assert_eq!(target.to_mpv_arg(), "http://127.0.0.1:41234/stream/token");
}

#[tokio::test]
async fn a_stop_during_the_gateway_open_revokes_the_new_session() {
    let gateway = Arc::new(StubGateway::default());
    let f = fixture_with(Some(gateway.clone()), HealthPolicy::default());
    let share = Arc::new(MemorySourceProvider::default());
    share.put("Films/heat.mkv", b"x", 1);
    f.seed(
        "nas",
        SourceKind::Smb,
        share,
        "m1",
        &[("f1", "Films/heat.mkv", false)],
    )
    .await;
    let held = gateway.hold.lock().await;
    let play = tokio::spawn({
        let service = f.service.clone();
        async move { service.play("m1").await }
    });
    gateway.opening.notified().await;

    // Closes nothing yet: the session is opened after it.
    f.service.stop().await.unwrap();
    drop(held);

    assert_eq!(play.await.unwrap().unwrap_err().code, PLAYBACK_CANCELLED);
    assert_eq!(*gateway.revoked.lock().unwrap(), [gateway_target()]);
    assert_eq!(f.engine.commands(), [PlayerCommand::Stop]);
    assert_eq!(f.service.state(), PlaybackState::default());
}

#[tokio::test]
async fn the_file_is_a_present_one_on_the_most_reachable_source() {
    let f = fixture_with(
        None,
        HealthPolicy {
            max_failures: 1,
            ..HealthPolicy::default()
        },
    );
    let down = Arc::new(CountingProvider::local());
    f.seed(
        "a-down",
        SourceKind::Local,
        down.clone(),
        "m1",
        &[("d1", "alien.mkv", false)],
    )
    .await;
    down.unreachable.store(true, Ordering::SeqCst);
    let guarded = f.registry.provider("a-down").unwrap();
    let _ = guarded
        .read_at(&EntryRef::new("x").unwrap(), 0, &mut [])
        .await;
    f.seed(
        "b-up",
        SourceKind::Local,
        Arc::new(CountingProvider::local()),
        "m1",
        &[
            ("u1", "a-gone.mkv", true),
            ("u2", "b.mkv", false),
            ("u3", "c.mkv", false),
        ],
    )
    .await;

    f.service.play("m1").await.unwrap();

    assert_eq!(
        f.engine.commands()[1],
        load(f.engine.last_load(), "/media/films/b.mkv")
    );
}

#[tokio::test]
async fn a_work_without_a_present_file_is_missing() {
    let f = fixture();
    f.seed(
        "films",
        SourceKind::Local,
        Arc::new(CountingProvider::local()),
        "m1",
        &[("f1", "alien.mkv", true)],
    )
    .await;
    assert_eq!(f.service.play("m1").await.unwrap_err().code, FILE_MISSING);
    assert!(f.engine.commands().is_empty());
}

#[tokio::test]
async fn without_an_engine_playback_is_unavailable() {
    let repos = MemoryRepositories::new(Arc::new(ManualClock::new(0))).repositories();
    let service = PlaybackService::new(
        None,
        watch::channel(false).1,
        repos.media,
        repos.sources,
        registry(HealthPolicy::default()),
        None,
        Arc::new(RecordingUiBridge::default()),
    );
    assert_eq!(
        service.play("m1").await.unwrap_err().code,
        PLAYER_UNAVAILABLE
    );
    assert_eq!(service.stop().await.unwrap_err().code, PLAYER_UNAVAILABLE);
}

#[tokio::test]
async fn a_dead_engine_shows_as_unavailable() {
    let f = fixture();
    f.seed_local().await;
    f.start();
    f.engine.stop();
    let state = f.reach(|s| s.status == PlaybackStatus::Error).await;
    assert_eq!(state.error.unwrap().code, PLAYER_UNAVAILABLE);
    assert_eq!(
        f.service.play("m1").await.unwrap_err().code,
        PLAYER_UNAVAILABLE
    );
}

#[tokio::test]
async fn controls_need_an_open_file() {
    let f = fixture();
    assert_eq!(f.service.pause().await.unwrap_err().code, NOT_PLAYING);
    assert_eq!(
        f.service.toggle_pause().await.unwrap_err().code,
        NOT_PLAYING
    );
    assert_eq!(
        f.service
            .seek(SeekTo::Absolute { seconds: 1.0 })
            .await
            .unwrap_err()
            .code,
        NOT_PLAYING
    );
    assert!(f.engine.commands().is_empty());
}

#[tokio::test]
async fn pause_resume_and_toggle_go_to_the_engine() {
    let f = fixture();
    f.seed_local().await;
    f.start();
    f.service.play("m1").await.unwrap();
    f.loaded();
    f.reach(|s| s.status == PlaybackStatus::Playing).await;

    f.service.pause().await.unwrap();
    f.service.resume().await.unwrap();
    f.service.toggle_pause().await.unwrap();
    assert_eq!(
        f.engine.commands()[2..],
        [
            PlayerCommand::SetPaused(true),
            PlayerCommand::SetPaused(false),
            PlayerCommand::SetPaused(true),
        ]
    );
}

#[tokio::test]
async fn seeking_is_clamped_to_the_file() {
    let f = fixture();
    f.seed_local().await;
    f.start();
    f.service.play("m1").await.unwrap();
    f.loaded();
    f.engine.emit(PlayerEvent::Duration(100.0));
    f.engine.emit(PlayerEvent::Position(30.0));
    f.reach(|s| s.position_ms == 30_000 && s.duration_ms == Some(100_000))
        .await;

    f.service
        .seek(SeekTo::Relative { seconds: 10.0 })
        .await
        .unwrap();
    f.service
        .seek(SeekTo::Relative { seconds: 10.0 })
        .await
        .unwrap();
    f.service
        .seek(SeekTo::Relative { seconds: -500.0 })
        .await
        .unwrap();
    f.service
        .seek(SeekTo::Absolute { seconds: 1e9 })
        .await
        .unwrap();
    let seeks: Vec<_> = f
        .engine
        .commands()
        .into_iter()
        .filter_map(|c| match c {
            PlayerCommand::Seek { position_s } => Some(position_s),
            _ => None,
        })
        .collect();
    assert_eq!(seeks, [40.0, 50.0, 0.0, 100.0]);
    assert_eq!(f.service.state().position_ms, 100_000);
    assert_eq!(
        f.service
            .seek(SeekTo::Absolute { seconds: f64::NAN })
            .await
            .unwrap_err()
            .code,
        "validation"
    );
}

#[tokio::test]
async fn volume_is_clamped_and_kept_in_the_state() {
    let f = fixture();
    f.service.set_volume(150).await.unwrap();
    assert_eq!(f.engine.commands(), [PlayerCommand::SetVolume(100.0)]);
    f.service.set_volume(30).await.unwrap();
    assert_eq!(f.service.state().volume, 30);
}

#[tokio::test]
async fn a_slow_subscriber_only_sees_the_latest_state() {
    let f = fixture();
    f.seed_local().await;
    f.start();
    f.service.play("m1").await.unwrap();
    f.loaded();
    f.reach(|s| s.is_open()).await;
    let mut slow = f.service.subscribe();
    slow.borrow_and_update();

    for second in 1..=200 {
        f.engine.emit(PlayerEvent::Position(f64::from(second)));
    }
    f.reach(|s| s.position_ms == 200_000).await;

    // One pending change, holding the last value: no backlog to catch up on.
    assert!(slow.has_changed().unwrap());
    assert_eq!(slow.borrow_and_update().position_ms, 200_000);
    assert!(!slow.has_changed().unwrap());
}

#[tokio::test(start_paused = true)]
async fn progress_reaches_the_interface_rate_limited_and_ends_on_the_latest() {
    let f = fixture();
    f.seed_local().await;
    f.start();
    f.service.play("m1").await.unwrap();
    f.loaded();
    f.reach(|s| s.is_open()).await;
    tokio::time::sleep(UI_PROGRESS_INTERVAL).await;
    let before = f.playback_events().len();

    for tenth in 1..=20 {
        f.engine
            .emit(PlayerEvent::Position(f64::from(tenth) / 10.0));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(UI_PROGRESS_INTERVAL).await;

    let progress = &f.playback_events()[before..];
    // 200 ms of positions: the first at once, then at most one per interval.
    assert!(progress.len() <= 2, "{progress:?}");
    assert_eq!(progress.last().unwrap().position_ms, 2_000);

    // Any other change goes out at once.
    f.engine.emit(PlayerEvent::Position(2.1));
    tokio::time::sleep(Duration::from_millis(1)).await;
    f.engine.emit(PlayerEvent::Paused(true));
    tokio::time::sleep(Duration::from_millis(1)).await;
    let last = f.playback_events().pop().unwrap();
    assert_eq!(
        (last.status, last.position_ms),
        (PlaybackStatus::Paused, 2_100)
    );
}

#[tokio::test(start_paused = true)]
async fn video_activity_follows_the_open_file_and_the_renderer() {
    let f = fixture();
    f.drawn.send_replace(false);
    f.seed_local().await;
    f.start();
    f.service.play("m1").await.unwrap();
    f.loaded();
    settle().await;
    assert!(!f.service.state().video_active);

    f.drawn.send_replace(true);
    settle().await;
    assert!(f.service.state().video_active);
    f.drawn.send_replace(false);
    settle().await;
    assert!(!f.service.state().video_active);
    f.drawn.send_replace(true);
    settle().await;
    f.ended(EndReason::Eof);
    settle().await;

    let active: Vec<bool> = f.playback_events().iter().map(|s| s.video_active).collect();
    let mut changes = active.clone();
    changes.dedup();
    assert_eq!(changes, [false, true, false, true, false]);
}

#[tokio::test]
async fn a_file_outside_the_library_plays_without_a_work() {
    let f = fixture();
    f.start();
    f.service
        .play_file(PlayTarget::file("/tmp/essai.mkv").unwrap())
        .await
        .unwrap();
    assert_eq!(
        f.engine.commands()[1],
        load(f.engine.last_load(), "/tmp/essai.mkv")
    );
    f.loaded();
    let state = f.reach(|s| s.status == PlaybackStatus::Playing).await;
    assert_eq!((state.media_item_id, state.title), (None, None));
}

#[tokio::test(start_paused = true)]
async fn a_file_the_service_did_not_load_changes_nothing() {
    let f = fixture();
    f.start();
    f.engine.emit(PlayerEvent::FileLoaded(LoadId(99)));
    settle().await;
    assert_eq!(f.service.state(), PlaybackState::default());
}

#[tokio::test]
async fn shutdown_ends_run() {
    let f = fixture();
    let run = tokio::spawn(f.service.clone().run());
    f.service.shutdown();
    tokio::time::timeout(Duration::from_secs(5), run)
        .await
        .expect("run ended")
        .unwrap();
    // A second run is refused rather than doubling the interface events.
    tokio::time::timeout(Duration::from_secs(5), f.service.clone().run())
        .await
        .expect("second run returns");
}
