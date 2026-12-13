//! Helpers shared by the playback integration tests.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use om_core::{EndReason, LoadId, PlayTarget, PlayerCommand, PlayerEvent};
use player_mpv::{MpvEngine, MpvOptions};
use tokio::sync::broadcast;

pub const WAIT: Duration = Duration::from_secs(10);
const RATE: u32 = 8_000;

pub fn engine() -> MpvEngine {
    MpvEngine::start(MpvOptions::default().with("ao", "null")).expect("mpv starts")
}

/// Silent 16-bit mono PCM WAV of `seconds` seconds.
pub fn wav(dir: &Path, seconds: f64) -> PathBuf {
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
pub async fn until(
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

/// The identity `load` gives its command.
pub const LOAD: LoadId = LoadId(1);

pub fn load(path: &Path, start_s: Option<f64>) -> PlayerCommand {
    load_as(LOAD, path, start_s)
}

pub fn load_as(load: LoadId, path: &Path, start_s: Option<f64>) -> PlayerCommand {
    PlayerCommand::Load {
        load,
        target: PlayTarget::file(path).unwrap(),
        start_s,
    }
}

/// The reason of an `EndFile`, `None` for any other event.
pub fn end_reason(event: Option<&PlayerEvent>) -> Option<EndReason> {
    match event {
        Some(PlayerEvent::EndFile { reason, .. }) => Some(*reason),
        _ => None,
    }
}
