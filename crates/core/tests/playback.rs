//! Playback through the fixture, from outside the crate, offline, with no
//! libmpv and no GTK: the scripted engine plays, the manual clock paces the
//! resume position (§5.1, #60).

use std::time::Duration;

use om_core::testing::{
    EPISODE_DURATION_MS, EPISODE_ID, MOVIE_DURATION_MS, MOVIE_ID, PlaybackFixture,
};
use om_core::{
    EndReason, MediaKind, PROGRESS_SAVE_INTERVAL_MS, PlayTarget, PlaybackStatus, PlayerCommand,
};

/// The stored resume position of a work, in ms.
async fn saved(f: &PlaybackFixture, media_item_id: &str) -> Option<u64> {
    f.repos
        .progress
        .get(media_item_id)
        .await
        .unwrap()
        .map(|p| p.position_ms)
}

async fn watched(f: &PlaybackFixture, media_item_id: &str) -> bool {
    f.repos
        .media
        .get_item(media_item_id)
        .await
        .unwrap()
        .unwrap()
        .watched
}

/// Where the engine was asked to start the latest file, in seconds.
fn start_s(f: &PlaybackFixture) -> Option<f64> {
    f.engine
        .commands()
        .into_iter()
        .rev()
        .find_map(|command| match command {
            PlayerCommand::Load { start_s, .. } => Some(start_s),
            _ => None,
        })
        .expect("a Load was sent")
}

/// The engine reports `seconds`, and the service applies it.
async fn at(f: &PlaybackFixture, seconds: f64) {
    f.engine.advance_to(seconds);
    f.settle().await;
}

fn interval() -> Duration {
    Duration::from_millis(PROGRESS_SAVE_INTERVAL_MS)
}

#[tokio::test]
async fn a_scripted_playback_runs_from_play_to_the_end() {
    let f = PlaybackFixture::new().await;
    f.start();

    let state = f.play_until_playing(EPISODE_ID).await;
    assert_eq!(
        (state.kind, state.duration_ms),
        (Some(MediaKind::Episode), Some(EPISODE_DURATION_MS))
    );

    let end_ms = EPISODE_DURATION_MS - 1_000;
    f.engine.advance_to(end_ms as f64 / 1000.0);
    f.reach(|s| s.position_ms == end_ms).await;
    f.engine.finish(EndReason::Eof);
    let state = f.reach_status(PlaybackStatus::Ended).await;
    assert_eq!(state.media_item_id.as_deref(), Some(EPISODE_ID));
    // Played to the end: watched, and nothing left to resume.
    f.service.shutdown().await;
    assert!(watched(&f, EPISODE_ID).await);
    assert_eq!(saved(&f, EPISODE_ID).await, None);
}

#[tokio::test(start_paused = true)]
async fn the_position_is_saved_every_ten_seconds_and_not_more_often() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.play_until_playing(MOVIE_ID).await;

    // Positions arrive four times a second: time, not their count, decides.
    for second in 1..=40 {
        at(&f, f64::from(second)).await;
    }
    f.advance_clock(interval() - Duration::from_millis(1)).await;
    at(&f, 41.0).await;
    assert_eq!(saved(&f, MOVIE_ID).await, None);

    f.advance_clock(Duration::from_millis(1)).await;
    at(&f, 42.0).await;
    let first = f.repos.progress.get(MOVIE_ID).await.unwrap().unwrap();
    assert_eq!(
        (first.position_ms, first.updated_at_ms),
        (42_000, PROGRESS_SAVE_INTERVAL_MS)
    );

    at(&f, 43.0).await;
    f.advance_clock(interval() / 2).await;
    at(&f, 44.0).await;
    assert_eq!(saved(&f, MOVIE_ID).await, Some(42_000));

    f.advance_clock(interval() / 2).await;
    at(&f, 52.0).await;
    assert_eq!(saved(&f, MOVIE_ID).await, Some(52_000));
}

#[tokio::test(start_paused = true)]
async fn no_periodic_save_while_paused() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.play_until_playing(MOVIE_ID).await;
    at(&f, 30.0).await;
    f.engine.set_paused(true);
    f.reach_status(PlaybackStatus::Paused).await;
    f.settle().await;
    let paused = f.repos.progress.get(MOVIE_ID).await.unwrap().unwrap();

    f.advance_clock(interval() * 3).await;
    // mpv sends the exact position again on pause.
    at(&f, 30.0).await;
    assert_eq!(f.repos.progress.get(MOVIE_ID).await.unwrap(), Some(paused));
}

#[tokio::test(start_paused = true)]
async fn time_spent_paused_does_not_count_toward_the_next_save() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.play_until_playing(MOVIE_ID).await;
    at(&f, 30.0).await;
    f.engine.set_paused(true);
    f.reach_status(PlaybackStatus::Paused).await;
    f.settle().await;

    f.advance_clock(interval() * 3).await;
    f.engine.set_paused(false);
    f.reach_status(PlaybackStatus::Playing).await;
    at(&f, 35.0).await;
    assert_eq!(saved(&f, MOVIE_ID).await, Some(30_000));

    f.advance_clock(interval()).await;
    at(&f, 40.0).await;
    assert_eq!(saved(&f, MOVIE_ID).await, Some(40_000));
}

#[tokio::test(start_paused = true)]
async fn playing_the_work_already_playing_resumes_where_it_is() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.play_until_playing(MOVIE_ID).await;
    at(&f, 30.0).await;
    f.advance_clock(interval()).await;
    at(&f, 31.0).await;
    at(&f, 37.0).await;
    assert_eq!(saved(&f, MOVIE_ID).await, Some(31_000));

    f.play(MOVIE_ID).await;
    assert_eq!(start_s(&f), Some(37.0));
}

#[tokio::test(start_paused = true)]
async fn pausing_saves_at_once() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.play_until_playing(MOVIE_ID).await;
    at(&f, 42.0).await;

    f.service.pause().await.unwrap();
    f.engine.set_paused(true);
    f.settle().await;
    assert_eq!(saved(&f, MOVIE_ID).await, Some(42_000));
}

#[tokio::test(start_paused = true)]
async fn stopping_saves_at_once() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.play_until_playing(MOVIE_ID).await;
    at(&f, 42.0).await;

    f.service.stop().await.unwrap();
    f.settle().await;
    assert_eq!(saved(&f, MOVIE_ID).await, Some(42_000));
}

#[tokio::test(start_paused = true)]
async fn playing_another_work_saves_the_one_left() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.play_until_playing(MOVIE_ID).await;
    at(&f, 42.0).await;

    f.play_until_playing(EPISODE_ID).await;
    f.settle().await;
    assert_eq!(saved(&f, MOVIE_ID).await, Some(42_000));
    assert_eq!(saved(&f, EPISODE_ID).await, None);
}

#[tokio::test(start_paused = true)]
async fn an_engine_failure_saves_the_last_position() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.play_until_playing(MOVIE_ID).await;
    at(&f, 42.0).await;

    f.engine.fail("décodeur perdu");
    f.reach_status(PlaybackStatus::Error).await;
    f.settle().await;
    assert_eq!(saved(&f, MOVIE_ID).await, Some(42_000));
}

#[tokio::test(start_paused = true)]
async fn closing_saves_and_the_next_run_resumes_there() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.play_until_playing(MOVIE_ID).await;
    at(&f, 1_234.5).await;

    // No periodic save yet: only the close stores this position.
    f.service.shutdown().await;
    assert_eq!(saved(&f, MOVIE_ID).await, Some(1_234_500));

    let service = f.restart();
    tokio::spawn(service.clone().run());
    service.play(MOVIE_ID).await.unwrap();
    assert_eq!(start_s(&f), Some(1_234.5));
    assert_eq!(service.state().resume_from_ms, Some(1_234_500));

    f.engine.set_paused(false);
    f.engine.open_current();
    f.settle().await;
    let state = service.state();
    assert_eq!(
        (state.status, state.position_ms),
        (PlaybackStatus::Playing, 1_234_500)
    );
    // Stopped before the engine's first position: the resume point stays.
    service.stop().await.unwrap();
    f.settle().await;
    assert_eq!(saved(&f, MOVIE_ID).await, Some(1_234_500));
}

#[tokio::test(start_paused = true)]
async fn without_auto_resume_playback_starts_over_and_the_position_is_kept() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.repos.progress.save(MOVIE_ID, 600_000).await.unwrap();
    f.set_auto_resume(false).await;

    f.play_until_playing(MOVIE_ID).await;
    assert_eq!(start_s(&f), None);
    assert_eq!(f.service.state().resume_from_ms, None);
    // A few seconds from the start never erase where the user left off.
    at(&f, 3.0).await;
    f.service.stop().await.unwrap();
    f.settle().await;
    assert_eq!(saved(&f, MOVIE_ID).await, Some(600_000));

    // Applied hot, from the next play.
    f.set_auto_resume(true).await;
    f.play(MOVIE_ID).await;
    assert_eq!(start_s(&f), Some(600.0));
}

#[tokio::test(start_paused = true)]
async fn positions_near_the_start_or_the_end_are_not_resumed() {
    let f = PlaybackFixture::new().await;
    f.start();

    f.repos.progress.save(MOVIE_ID, 9_999).await.unwrap();
    f.play(MOVIE_ID).await;
    assert_eq!(start_s(&f), None);

    f.repos
        .progress
        .save(MOVIE_ID, MOVIE_DURATION_MS * 95 / 100)
        .await
        .unwrap();
    f.play(MOVIE_ID).await;
    assert_eq!(start_s(&f), None);
}

#[tokio::test(start_paused = true)]
async fn past_ninety_percent_the_work_is_watched_once_and_starts_over() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.play_until_playing(MOVIE_ID).await;
    let ninety_s = MOVIE_DURATION_MS as f64 * 0.9 / 1000.0;
    at(&f, 600.0).await;
    f.engine.set_paused(true);
    f.settle().await;
    f.engine.set_paused(false);
    at(&f, ninety_s - 1.0).await;
    assert!(!watched(&f, MOVIE_ID).await);
    assert_eq!(saved(&f, MOVIE_ID).await, Some(600_000));

    at(&f, ninety_s).await;
    assert!(watched(&f, MOVIE_ID).await);
    assert_eq!(saved(&f, MOVIE_ID).await, None);

    // Once per playback: unmarked by hand, the credits do not mark it again.
    f.repos.media.set_watched(MOVIE_ID, false).await.unwrap();
    f.advance_clock(interval()).await;
    at(&f, ninety_s + 60.0).await;
    f.engine.set_paused(true);
    f.settle().await;
    f.service.stop().await.unwrap();
    f.settle().await;
    assert!(!watched(&f, MOVIE_ID).await);
    assert_eq!(saved(&f, MOVIE_ID).await, None);

    f.play(MOVIE_ID).await;
    assert_eq!(start_s(&f), None);
}

#[tokio::test(start_paused = true)]
async fn an_end_of_file_well_before_the_end_keeps_the_resume_point() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.repos.progress.save(EPISODE_ID, 600_000).await.unwrap();
    f.play_until_playing(EPISODE_ID).await;
    at(&f, 700.0).await;

    // A cut stream ends with `eof` at 23 % of the episode.
    f.engine.finish(EndReason::Eof);
    f.reach_status(PlaybackStatus::Ended).await;
    f.settle().await;
    assert!(!watched(&f, EPISODE_ID).await);
    assert_eq!(saved(&f, EPISODE_ID).await, Some(700_000));
}

#[tokio::test(start_paused = true)]
async fn the_end_of_the_file_marks_the_work_watched() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.play_until_playing(EPISODE_ID).await;
    let end_s = EPISODE_DURATION_MS as f64 / 1000.0;
    at(&f, end_s - 1.0).await;

    f.engine.finish(EndReason::Eof);
    f.reach_status(PlaybackStatus::Ended).await;
    f.settle().await;
    assert!(watched(&f, EPISODE_ID).await);
    assert_eq!(saved(&f, EPISODE_ID).await, None);

    f.play(EPISODE_ID).await;
    assert_eq!(start_s(&f), None);
}

#[tokio::test(start_paused = true)]
async fn a_file_outside_the_library_stores_nothing() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.service
        .play_file(PlayTarget::file("/tmp/essai.mkv").unwrap())
        .await
        .unwrap();
    f.engine.set_paused(false);
    f.engine.open_current_with(100.0);
    f.reach_status(PlaybackStatus::Playing).await;

    at(&f, 50.0).await;
    f.advance_clock(interval()).await;
    at(&f, 95.0).await;
    f.engine.set_paused(true);
    f.settle().await;
    f.engine.finish(EndReason::Eof);
    f.service.shutdown().await;

    for id in [MOVIE_ID, EPISODE_ID] {
        assert_eq!(saved(&f, id).await, None);
        assert!(!watched(&f, id).await);
    }
}

#[tokio::test(start_paused = true)]
async fn playing_again_right_after_a_stop_resumes_where_it_stopped() {
    let f = PlaybackFixture::new().await;
    f.start();
    f.play_until_playing(MOVIE_ID).await;
    at(&f, 42.0).await;

    // No pause for the writer of `run` in between: `play` waits for the
    // position the `stop` queued.
    f.service.stop().await.unwrap();
    f.play(MOVIE_ID).await;
    assert_eq!(start_s(&f), Some(42.0));
}
