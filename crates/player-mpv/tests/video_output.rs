//! The `Load` gate of `VideoOutput` (ADR-0002 rule 3), without GL: the real
//! renderer needs a GL context, checked by hand (README, issue #57).

mod common;

use std::time::Duration;

use common::{LOAD, engine, load, until, wav};
use om_core::{EndReason, PlayerCommand, PlayerEngine, PlayerEvent};
use tokio::sync::broadcast;

/// Long enough for mpv to open a local WAV file if it had been asked to.
const QUIET: Duration = Duration::from_millis(700);

/// Every event received during `QUIET`.
async fn quiet(events: &mut broadcast::Receiver<PlayerEvent>) -> Vec<PlayerEvent> {
    let mut seen = Vec::new();
    let _ = tokio::time::timeout(QUIET, async {
        while let Ok(event) = events.recv().await {
            seen.push(event);
        }
    })
    .await;
    seen
}

#[tokio::test]
async fn the_video_output_is_handed_out_once() {
    let engine = engine();
    assert!(engine.video_output().is_some());
    assert!(engine.video_output().is_none());
}

#[tokio::test]
async fn a_load_waits_for_the_renderer_then_plays_without_video_if_the_surface_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let file = wav(dir.path(), 0.5);
    let engine = engine();
    let mut events = engine.subscribe();
    let output = engine.video_output().unwrap();

    engine.send(load(&file, None)).await.unwrap();
    let seen = quiet(&mut events).await;
    assert!(
        !seen.iter().any(|e| matches!(e, PlayerEvent::FileLoaded(_))),
        "{seen:?}"
    );

    drop(output);
    let seen = until(&mut events, |e| matches!(e, PlayerEvent::FileLoaded(_))).await;
    assert!(
        seen.iter()
            .any(|e| matches!(e, PlayerEvent::Error(m) if m.contains("surface"))),
        "{seen:?}"
    );
    // No renderer ever existed: the interface must not turn transparent.
    assert!(!*engine.video_drawn().borrow());
}

#[tokio::test]
async fn a_deferred_load_that_fails_ends_with_its_identity() {
    // `send` returned `Ok` long before the file was tried: the failure must
    // come back as the end of that load, or its caller waits forever.
    let dir = tempfile::tempdir().unwrap();
    let engine = engine();
    let mut events = engine.subscribe();
    let output = engine.video_output().unwrap();

    engine
        .send(load(&dir.path().join("absent.wav"), None))
        .await
        .unwrap();
    drop(output);

    let seen = until(&mut events, |e| matches!(e, PlayerEvent::EndFile { .. })).await;
    assert!(
        matches!(
            seen.last(),
            Some(PlayerEvent::EndFile {
                load: LOAD,
                reason: EndReason::Error,
                error: Some(_),
            })
        ),
        "{seen:?}"
    );
}

#[tokio::test]
async fn only_the_latest_deferred_load_is_played() {
    let dir = tempfile::tempdir().unwrap();
    let first = wav(dir.path(), 0.5);
    let second = wav(dir.path(), 1.5);
    let engine = engine();
    let mut events = engine.subscribe();
    let output = engine.video_output().unwrap();

    engine.send(load(&first, None)).await.unwrap();
    engine.send(load(&second, None)).await.unwrap();
    drop(output);

    let seen = until(&mut events, |e| matches!(e, PlayerEvent::Duration(_))).await;
    assert!(
        matches!(seen.last(), Some(PlayerEvent::Duration(d)) if (d - 1.5).abs() < 0.05),
        "{seen:?}"
    );
    assert_eq!(
        engine.property("path").await.unwrap(),
        second.display().to_string()
    );
}

#[tokio::test]
async fn stop_cancels_a_deferred_load() {
    let dir = tempfile::tempdir().unwrap();
    let file = wav(dir.path(), 0.5);
    let engine = engine();
    let mut events = engine.subscribe();
    let output = engine.video_output().unwrap();

    engine.send(load(&file, None)).await.unwrap();
    engine.send(PlayerCommand::Stop).await.unwrap();
    drop(output);

    let seen = quiet(&mut events).await;
    assert!(
        !seen.iter().any(|e| matches!(e, PlayerEvent::FileLoaded(_))),
        "{seen:?}"
    );
    assert!(
        !seen.iter().any(|e| matches!(e, PlayerEvent::Error(_))),
        "nothing was waiting: {seen:?}"
    );
}

#[tokio::test]
async fn without_a_video_output_a_load_is_immediate() {
    let dir = tempfile::tempdir().unwrap();
    let file = wav(dir.path(), 0.5);
    let engine = engine();
    let mut events = engine.subscribe();

    engine.send(load(&file, None)).await.unwrap();
    until(&mut events, |e| matches!(e, PlayerEvent::FileLoaded(_))).await;
}

#[tokio::test]
async fn dropping_the_engine_is_clean_whether_the_output_is_taken_or_not() {
    let dir = tempfile::tempdir().unwrap();
    let file = wav(dir.path(), 0.5);

    let idle = engine();
    let mut events = idle.subscribe();
    drop(idle);
    until(&mut events, |e| *e == PlayerEvent::Stopped).await;

    // The output outlives the engine: its render client keeps the core alive
    // until it goes too.
    let waiting = engine();
    let mut events = waiting.subscribe();
    let output = waiting.video_output().unwrap();
    waiting.send(load(&file, None)).await.unwrap();
    drop(waiting);
    until(&mut events, |e| *e == PlayerEvent::Stopped).await;
    drop(output);
}
