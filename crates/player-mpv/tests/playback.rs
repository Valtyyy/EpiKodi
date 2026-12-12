//! Real playback of a generated WAV file, with no audio device (`ao=null`)
//! and no display.

use std::path::{Path, PathBuf};
use std::time::Duration;

use om_core::{EndReason, PlayTarget, PlayerCommand, PlayerEngine, PlayerError, PlayerEvent};
use player_mpv::{MpvEngine, MpvOptions};
use tokio::sync::broadcast;

const WAIT: Duration = Duration::from_secs(10);
const RATE: u32 = 8_000;

fn engine() -> MpvEngine {
    MpvEngine::start(MpvOptions::default().with("ao", "null")).expect("mpv starts")
}

/// Silent 16-bit mono PCM WAV of `seconds` seconds.
fn wav(dir: &Path, seconds: f64) -> PathBuf {
    let data_len = (f64::from(RATE) * seconds) as u32 * 2;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&RATE.to_le_bytes());
    bytes.extend_from_slice(&(RATE * 2).to_le_bytes()); // byte rate
    bytes.extend_from_slice(&2u16.to_le_bytes()); // block align
    bytes.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    bytes.resize(44 + data_len as usize, 0);
    let path = dir.join(format!("silence-{seconds}.wav"));
    std::fs::write(&path, bytes).unwrap();
    path
}

/// Events up to and including the first one matching `last`.
async fn until(
    events: &mut broadcast::Receiver<PlayerEvent>,
    last: impl Fn(&PlayerEvent) -> bool,
) -> Vec<PlayerEvent> {
    let mut seen = Vec::new();
    tokio::time::timeout(WAIT, async {
        loop {
            match events.recv().await {
                Ok(event) => {
                    let done = last(&event);
                    seen.push(event);
                    if done {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out, events so far: {seen:?}"));
    seen
}

fn load(path: &Path, start_s: Option<f64>) -> PlayerCommand {
    PlayerCommand::Load {
        target: PlayTarget::file(path).unwrap(),
        start_s,
    }
}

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
