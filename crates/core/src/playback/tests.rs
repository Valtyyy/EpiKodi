use std::sync::atomic::AtomicUsize;

use super::*;
use crate::SourceKind;
use crate::testing::{
    CountingSource, EPISODE_ID, MOVIE_ID, MOVIE_PATH, MemorySourceProvider, PlaybackFixture,
    SOURCE_ID,
};

fn load(load: LoadId, path: &str) -> PlayerCommand {
    PlayerCommand::Load {
        load,
        target: PlayTarget::file(path).unwrap(),
        start_s: None,
    }
}

/// Stands in for the loopback gateway: hands out one fixed target.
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
    async fn open(
        &self,
        _: Arc<dyn SourceProvider>,
        _: EntryRef,
        _: u64,
    ) -> Result<PlayTarget, AppError> {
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

#[tokio::test]
async fn playing_a_local_work_loads_its_absolute_path() {
    let f = PlaybackFixture::new().await;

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
    let f = PlaybackFixture::new().await;
    f.start();
    f.service.play("m1").await.unwrap();

    f.engine.open_current();
    let state = f.reach(|s| s.status == PlaybackStatus::Playing).await;
    assert!(state.video_active);
    f.engine.emit(PlayerEvent::Duration(120.0));
    f.engine.advance_to(1.5);
    let state = f.reach(|s| s.position_ms == 1_500).await;
    assert_eq!(state.duration_ms, Some(120_000));
    f.engine.emit(PlayerEvent::Paused(true));
    f.reach(|s| s.status == PlaybackStatus::Paused).await;
    f.engine.emit(PlayerEvent::Paused(false));
    f.reach(|s| s.status == PlaybackStatus::Playing).await;
    f.engine.finish(EndReason::Eof);
    let state = f.reach(|s| s.status == PlaybackStatus::Ended).await;
    assert_eq!(state.media_item_id.as_deref(), Some("m1"));
    assert!(!state.video_active);
}

#[tokio::test]
async fn an_engine_failure_ends_in_an_error_state_and_stop_resets_it() {
    let f = PlaybackFixture::new().await;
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

#[tokio::test(start_paused = true)]
async fn stop_resets_the_state_but_keeps_the_volume() {
    let gateway = Arc::new(StubGateway::default());
    let f = PlaybackFixture::with_gateway(gateway.clone()).await;
    f.start();
    f.service.set_volume(40).await.unwrap();
    f.service.play("m1").await.unwrap();
    f.engine.open_current();
    f.reach(|s| s.status == PlaybackStatus::Playing).await;

    f.service.stop().await.unwrap();
    assert_eq!(f.service.state(), PlaybackState::idle(40));
    assert_eq!(gateway.closed.load(Ordering::SeqCst), 1);
    // The engine's own end of file comes later and changes nothing.
    f.engine.finish(EndReason::Stop);
    f.engine.advance_to(3.0);
    f.settle().await;
    assert_eq!(f.service.state(), PlaybackState::idle(40));
}

#[tokio::test(start_paused = true)]
async fn stopping_while_loading_ignores_the_file_the_engine_still_opens() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.service.play("m1").await.unwrap();

    f.service.stop().await.unwrap();
    // Queued before mpv applied `stop`: shown, it would flash the video in.
    f.engine.open_current();
    f.engine.finish(EndReason::Stop);
    f.settle().await;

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
    let f = PlaybackFixture::new().await;
    // Otherwise the second play resumes at 50 s, and a position kept from
    // the first file would look the same.
    f.set_auto_resume(false).await;
    f.start();
    f.service.play("m1").await.unwrap();
    let first = f.engine.last_load();
    f.engine.open_current();
    f.engine.advance_to(50.0);
    f.reach(|s| s.position_ms == 50_000).await;

    f.service.play("m1").await.unwrap();
    f.engine.emit(PlayerEvent::EndFile {
        load: first,
        reason: EndReason::Stop,
        error: None,
    });
    f.engine.open_current();
    let state = f.reach(|s| s.status == PlaybackStatus::Playing).await;
    assert_eq!(
        (state.media_item_id.as_deref(), state.position_ms),
        (Some("m1"), 0)
    );
}

#[tokio::test(start_paused = true)]
async fn two_quick_plays_keep_the_second_work() {
    let f = PlaybackFixture::new().await;
    f.start();

    f.service.play(MOVIE_ID).await.unwrap();
    let first = f.engine.last_load();
    f.service.play(EPISODE_ID).await.unwrap();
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
    f.settle().await;
    let state = f.service.state();
    assert_eq!(
        (state.status, state.media_item_id.as_deref()),
        (PlaybackStatus::Loading, Some(EPISODE_ID))
    );

    f.engine.emit(PlayerEvent::FileLoaded(second));
    f.settle().await;
    let state = f.service.state();
    assert_eq!(
        (state.status, state.media_item_id.as_deref(), state.kind),
        (
            PlaybackStatus::Playing,
            Some(EPISODE_ID),
            Some(MediaKind::Episode)
        )
    );
}

#[tokio::test]
async fn an_unknown_work_is_not_found() {
    let f = PlaybackFixture::new().await;
    let error = f.service.play("nope").await.unwrap_err();
    assert_eq!(error.code, crate::repository::NOT_FOUND);
    assert!(f.engine.commands().is_empty());
    assert_eq!(f.service.state(), PlaybackState::default());
}

#[tokio::test]
async fn an_unreachable_source_is_refused_without_calling_its_provider() {
    let f = PlaybackFixture::new().await;
    f.take_offline(SOURCE_ID, &f.disk).await;
    let calls = f.disk.calls();

    let error = f.play_error(MOVIE_ID).await;

    assert_eq!(error.code, SOURCE_UNREACHABLE);
    assert_eq!(error.message, "La source de ce média est injoignable.");
    assert_eq!(f.disk.calls(), calls);
    assert!(f.engine.commands().is_empty());
    assert_eq!(f.service.state(), PlaybackState::default());
}

#[tokio::test]
async fn a_source_that_comes_back_plays_again() {
    let f = PlaybackFixture::new().await;
    f.take_offline(SOURCE_ID, &f.disk).await;
    assert_eq!(f.play_error(MOVIE_ID).await.code, SOURCE_UNREACHABLE);

    f.bring_online(SOURCE_ID, f.disk.clone());

    f.play(MOVIE_ID).await;
    assert_eq!(f.service.state().status, PlaybackStatus::Loading);
}

#[tokio::test]
async fn a_source_that_fails_while_locating_is_unreachable() {
    let f = PlaybackFixture::new().await;
    // The registry still believes it is online: only `locate` finds out.
    f.disk.set_unreachable(true);

    let error = f.play_error(MOVIE_ID).await;

    assert_eq!(error.code, SOURCE_UNREACHABLE);
    assert!(f.engine.commands().is_empty());
    assert_eq!(f.service.state(), PlaybackState::default());
}

#[tokio::test]
async fn a_file_deleted_since_the_scan_is_missing_and_leaves_the_engine_alone() {
    let f = PlaybackFixture::new().await;
    f.disk.remove(MOVIE_PATH);

    let error = f.play_error(MOVIE_ID).await;

    assert_eq!(error.code, FILE_MISSING);
    assert!(f.engine.commands().is_empty());
    assert_eq!(f.service.state(), PlaybackState::default());
    // The failure is the file's: another work of the source still plays.
    f.play(EPISODE_ID).await;
    assert_eq!(f.service.state().status, PlaybackStatus::Loading);
}

#[tokio::test]
async fn a_file_the_scan_marked_missing_is_refused_without_calling_the_source() {
    let f = PlaybackFixture::new().await;
    f.repos
        .media
        .mark_missing(SOURCE_ID, &["f-movie".into()])
        .await
        .unwrap();
    let calls = f.disk.calls();

    assert_eq!(f.play_error(MOVIE_ID).await.code, FILE_MISSING);

    assert_eq!(f.disk.calls(), calls);
    assert!(f.engine.commands().is_empty());
}

#[tokio::test]
async fn an_engine_error_mid_playback_shows_an_error_and_a_new_play_recovers() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.play_until_playing(MOVIE_ID).await;
    f.engine.advance_to(30.0);
    f.reach(|s| s.position_ms == 30_000).await;

    f.engine.fail("flux illisible");
    let state = f.reach_status(PlaybackStatus::Error).await;
    let error = state.error.unwrap();
    assert_eq!(error.code, PLAYBACK_FAILED);
    assert!(error.message.contains("flux illisible"), "{error:?}");
    assert!(!state.video_active);

    let state = f.play_until_playing(EPISODE_ID).await;
    assert_eq!(
        (
            state.error,
            state.position_ms,
            state.media_item_id.as_deref()
        ),
        (None, 0, Some(EPISODE_ID))
    );
}

#[tokio::test]
async fn a_share_file_fails_cleanly_without_the_gateway() {
    let f = PlaybackFixture::empty(None).await;
    let share = Arc::new(CountingSource::share());
    f.seed(
        "nas",
        SourceKind::Smb,
        share.clone(),
        MOVIE_ID,
        &[("f1", "Films/heat.mkv", false)],
    )
    .await;
    let calls = share.calls();

    let error = f.play_error(MOVIE_ID).await;

    assert_eq!(error.code, SMB_PLAYBACK_UNAVAILABLE);
    // Refused from the database: the share was not asked to open the file.
    assert_eq!(share.calls(), calls);
    // Nothing reached mpv, so in particular no `smb://` URL.
    assert!(f.engine.commands().is_empty());
    assert_eq!(f.service.state().status, PlaybackStatus::Idle);
}

#[tokio::test]
async fn a_share_file_plays_through_the_loopback_gateway() {
    let f = PlaybackFixture::empty(Some(Arc::new(StubGateway::default()))).await;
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
async fn a_local_file_after_a_share_file_revokes_its_session() {
    let gateway = Arc::new(StubGateway::default());
    let f = PlaybackFixture::empty(Some(gateway.clone())).await;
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
    assert!(gateway.revoked.lock().unwrap().is_empty());

    f.service
        .play_file(PlayTarget::file("/media/clip.mkv").unwrap())
        .await
        .unwrap();

    assert_eq!(*gateway.revoked.lock().unwrap(), [gateway_target()]);
}

#[tokio::test]
async fn stop_revokes_the_session_of_the_stopped_share_file() {
    let gateway = Arc::new(StubGateway::default());
    let f = PlaybackFixture::empty(Some(gateway.clone())).await;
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

    f.service.stop().await.unwrap();

    // Revoked by target, not only by `close`: a newer `play` may skip the
    // close and then fail before opening its own session.
    assert_eq!(*gateway.revoked.lock().unwrap(), [gateway_target()]);
}

#[tokio::test]
async fn a_stop_during_the_gateway_open_revokes_the_new_session() {
    let gateway = Arc::new(StubGateway::default());
    let f = PlaybackFixture::empty(Some(gateway.clone())).await;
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

    // `stop` waits for the open in progress (both take `opening`), so it
    // runs beside it: the session opened after the stop is revoked by the
    // cancelled `play`, then `stop` closes the gateway.
    let stop = tokio::spawn({
        let service = f.service.clone();
        async move { service.stop().await }
    });
    tokio::task::yield_now().await;
    drop(held);

    assert_eq!(play.await.unwrap().unwrap_err().code, PLAYBACK_CANCELLED);
    stop.await.unwrap().unwrap();
    assert_eq!(*gateway.revoked.lock().unwrap(), [gateway_target()]);
    assert_eq!(f.engine.commands(), [PlayerCommand::Stop]);
    assert_eq!(f.service.state(), PlaybackState::default());
}

#[tokio::test]
async fn the_file_is_a_present_one_on_the_most_reachable_source() {
    let f = PlaybackFixture::empty(None).await;
    let down = Arc::new(CountingSource::local());
    f.seed(
        "a-down",
        SourceKind::Local,
        down.clone(),
        MOVIE_ID,
        &[("d1", "alien.mkv", false)],
    )
    .await;
    f.take_offline("a-down", &down).await;
    f.seed(
        "b-up",
        SourceKind::Local,
        Arc::new(CountingSource::local()),
        MOVIE_ID,
        &[
            ("u1", "a-gone.mkv", true),
            ("u2", "b.mkv", false),
            ("u3", "c.mkv", false),
        ],
    )
    .await;

    f.play(MOVIE_ID).await;

    assert_eq!(
        f.engine.commands()[1],
        load(f.engine.last_load(), "/media/films/b.mkv")
    );
}

#[tokio::test]
async fn a_work_without_a_present_file_is_missing() {
    let f = PlaybackFixture::empty(None).await;
    f.seed(
        SOURCE_ID,
        SourceKind::Local,
        Arc::new(CountingSource::local()),
        MOVIE_ID,
        &[("f1", "alien.mkv", true)],
    )
    .await;
    assert_eq!(f.play_error(MOVIE_ID).await.code, FILE_MISSING);
    assert!(f.engine.commands().is_empty());
}

#[tokio::test]
async fn without_an_engine_playback_is_unavailable() {
    let f = PlaybackFixture::empty(None).await;
    let service = PlaybackService::new(
        None,
        watch::channel(false).1,
        f.repos.media.clone(),
        f.repos.progress.clone(),
        f.repos.sources.clone(),
        f.registry.clone(),
        None,
        f.settings.view(),
        f.clock.clone(),
        f.ui.clone(),
    );
    assert_eq!(
        service.play("m1").await.unwrap_err().code,
        PLAYER_UNAVAILABLE
    );
    assert_eq!(service.stop().await.unwrap_err().code, PLAYER_UNAVAILABLE);
}

#[tokio::test]
async fn a_dead_engine_shows_as_unavailable() {
    let f = PlaybackFixture::new().await;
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
    let f = PlaybackFixture::new().await;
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
    let f = PlaybackFixture::new().await;
    f.start();
    f.service.play("m1").await.unwrap();
    f.engine.open_current();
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
    let f = PlaybackFixture::new().await;
    f.start();
    f.service.play("m1").await.unwrap();
    f.engine.open_current();
    f.engine.emit(PlayerEvent::Duration(100.0));
    f.engine.advance_to(30.0);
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
    let f = PlaybackFixture::new().await;
    f.service.set_volume(150).await.unwrap();
    assert_eq!(f.engine.commands(), [PlayerCommand::SetVolume(100.0)]);
    f.service.set_volume(30).await.unwrap();
    assert_eq!(f.service.state().volume, 30);
}

#[tokio::test]
async fn a_slow_subscriber_only_sees_the_latest_state() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.service.play("m1").await.unwrap();
    f.engine.open_current();
    f.reach(|s| s.is_open()).await;
    let mut slow = f.service.subscribe();
    slow.borrow_and_update();

    for second in 1..=200 {
        f.engine.advance_to(f64::from(second));
    }
    f.reach(|s| s.position_ms == 200_000).await;

    // One pending change, holding the last value: no backlog to catch up on.
    assert!(slow.has_changed().unwrap());
    assert_eq!(slow.borrow_and_update().position_ms, 200_000);
    assert!(!slow.has_changed().unwrap());
}

#[tokio::test(start_paused = true)]
async fn progress_reaches_the_interface_rate_limited_and_ends_on_the_latest() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.service.play("m1").await.unwrap();
    f.engine.open_current();
    f.reach(|s| s.is_open()).await;
    tokio::time::sleep(UI_PROGRESS_INTERVAL).await;
    let before = f.playback_events().len();

    for tenth in 1..=20 {
        f.engine.advance_to(f64::from(tenth) / 10.0);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(UI_PROGRESS_INTERVAL).await;

    let progress = &f.playback_events()[before..];
    // 200 ms of positions: the first at once, then at most one per interval.
    assert!(progress.len() <= 2, "{progress:?}");
    assert_eq!(progress.last().unwrap().position_ms, 2_000);

    // Any other change goes out at once.
    f.engine.advance_to(2.1);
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
    let f = PlaybackFixture::new().await;
    f.drawn.send_replace(false);
    f.start();
    f.service.play("m1").await.unwrap();
    f.engine.open_current();
    f.settle().await;
    assert!(!f.service.state().video_active);

    f.drawn.send_replace(true);
    f.settle().await;
    assert!(f.service.state().video_active);
    f.drawn.send_replace(false);
    f.settle().await;
    assert!(!f.service.state().video_active);
    f.drawn.send_replace(true);
    f.settle().await;
    f.engine.finish(EndReason::Eof);
    f.settle().await;

    let active: Vec<bool> = f.playback_events().iter().map(|s| s.video_active).collect();
    let mut changes = active.clone();
    changes.dedup();
    assert_eq!(changes, [false, true, false, true, false]);
}

#[tokio::test]
async fn a_file_outside_the_library_plays_without_a_work() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.service
        .play_file(PlayTarget::file("/tmp/essai.mkv").unwrap())
        .await
        .unwrap();
    assert_eq!(
        f.engine.commands()[1],
        load(f.engine.last_load(), "/tmp/essai.mkv")
    );
    f.engine.open_current();
    let state = f.reach(|s| s.status == PlaybackStatus::Playing).await;
    assert_eq!((state.media_item_id, state.title), (None, None));
}

#[tokio::test(start_paused = true)]
async fn a_file_the_service_did_not_load_changes_nothing() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.engine.emit(PlayerEvent::FileLoaded(LoadId(99)));
    f.settle().await;
    assert_eq!(f.service.state(), PlaybackState::default());
}

#[tokio::test]
async fn shutdown_ends_run() {
    let f = PlaybackFixture::new().await;
    let run = tokio::spawn(f.service.clone().run());
    f.service.shutdown().await;
    tokio::time::timeout(Duration::from_secs(5), run)
        .await
        .expect("run ended")
        .unwrap();
    // A second run is refused rather than doubling the interface events.
    tokio::time::timeout(Duration::from_secs(5), f.service.clone().run())
        .await
        .expect("second run returns");
}
