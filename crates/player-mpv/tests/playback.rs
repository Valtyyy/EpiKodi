//! Real playback of a generated WAV file, with no audio device (`ao=null`)
//! and no display.

mod common;

use common::{engine, load, until, wav};
use om_core::{EndReason, PlayerCommand, PlayerEngine, PlayerError, PlayerEvent};

#[tokio::test]
async fn a_file_plays_to_its_end() {
    let dir = tempfile::tempdir().unwrap();
    let file = wav(dir.path(), 0.5);
    let engine = engine();
    let mut events = engine.subscribe();

    engine.send(load(&file, None)).await.unwrap();
    let seen = until(&mut events, |e| matches!(e, PlayerEvent::EndFile(_))).await;

    assert!(seen.contains(&PlayerEvent::FileLoaded), "{seen:?}");
    assert!(
        seen.iter()
            .any(|e| matches!(e, PlayerEvent::Duration(d) if (d - 0.5).abs() < 0.05)),
        "{seen:?}"
    );
    assert_eq!(seen.last(), Some(&PlayerEvent::EndFile(EndReason::Eof)));
}

#[tokio::test]
async fn a_missing_file_ends_with_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine();
    let mut events = engine.subscribe();

    engine
        .send(load(&dir.path().join("absent.wav"), None))
        .await
        .unwrap();
    let seen = until(&mut events, |e| matches!(e, PlayerEvent::EndFile(_))).await;

    assert!(
        seen.iter().any(|e| matches!(e, PlayerEvent::Error(_))),
        "{seen:?}"
    );
    assert_eq!(seen.last(), Some(&PlayerEvent::EndFile(EndReason::Error)));
}

#[tokio::test]
async fn a_playlist_file_is_not_followed() {
    // A local playlist pointing at a playable local file: with
    // `access-references=no` mpv opens neither it nor, a fortiori, a URL.
    let dir = tempfile::tempdir().unwrap();
    let file = wav(dir.path(), 1.0);
    let playlist = dir.path().join("list.m3u");
    std::fs::write(&playlist, format!("#EXTM3U\n{}\n", file.display())).unwrap();
    let engine = engine();
    let mut events = engine.subscribe();

    engine.send(load(&playlist, None)).await.unwrap();
    let seen = until(&mut events, |e| matches!(e, PlayerEvent::EndFile(_))).await;

    assert!(!seen.contains(&PlayerEvent::FileLoaded), "{seen:?}");
    assert_eq!(seen.last(), Some(&PlayerEvent::EndFile(EndReason::Error)));
}

#[tokio::test]
async fn playback_resumes_at_the_start_position() {
    let dir = tempfile::tempdir().unwrap();
    let file = wav(dir.path(), 3.0);
    let engine = engine();
    let mut events = engine.subscribe();

    engine.send(load(&file, Some(2.0))).await.unwrap();
    let seen = until(&mut events, |e| matches!(e, PlayerEvent::Position(_))).await;

    let Some(PlayerEvent::Position(first)) = seen.last() else {
        unreachable!()
    };
    assert!(*first >= 1.9, "first position {first}, events {seen:?}");
}

#[tokio::test]
async fn pause_volume_and_stop_reach_mpv() {
    let dir = tempfile::tempdir().unwrap();
    let file = wav(dir.path(), 3.0);
    let engine = engine();
    let mut events = engine.subscribe();
    engine.send(load(&file, None)).await.unwrap();
    until(&mut events, |e| *e == PlayerEvent::FileLoaded).await;

    engine.send(PlayerCommand::SetPaused(true)).await.unwrap();
    until(&mut events, |e| *e == PlayerEvent::Paused(true)).await;
    assert_eq!(engine.property("pause").await.unwrap(), "yes");

    engine.send(PlayerCommand::SetVolume(150.0)).await.unwrap();
    let volume: f64 = engine.property("volume").await.unwrap().parse().unwrap();
    assert_eq!(volume, 100.0, "volume is clamped");

    assert!(matches!(
        engine
            .send(PlayerCommand::Seek {
                position_s: f64::NAN
            })
            .await,
        Err(PlayerError::Command(_))
    ));

    engine.send(PlayerCommand::Stop).await.unwrap();
    let seen = until(&mut events, |e| matches!(e, PlayerEvent::EndFile(_))).await;
    assert_eq!(seen.last(), Some(&PlayerEvent::EndFile(EndReason::Stop)));
}

#[tokio::test]
async fn dropping_the_engine_publishes_stopped() {
    let engine = engine();
    let mut events = engine.subscribe();
    drop(engine);
    let seen = until(&mut events, |e| *e == PlayerEvent::Stopped).await;
    assert_eq!(seen.last(), Some(&PlayerEvent::Stopped));
}

#[tokio::test]
async fn dropping_the_engine_during_playback_is_clean() {
    // mpv's threads post `time-pos` changes while the engine shuts down: the
    // wakeup callback must be gone before libmpv2 frees it.
    let dir = tempfile::tempdir().unwrap();
    let file = wav(dir.path(), 3.0);
    for _ in 0..5 {
        let engine = engine();
        let mut events = engine.subscribe();
        engine.send(load(&file, None)).await.unwrap();
        until(&mut events, |e| matches!(e, PlayerEvent::Position(_))).await;
        drop(engine);
        let seen = until(&mut events, |e| *e == PlayerEvent::Stopped).await;
        assert_eq!(seen.last(), Some(&PlayerEvent::Stopped));
    }
}
