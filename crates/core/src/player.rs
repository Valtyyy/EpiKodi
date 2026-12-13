//! Playback engine port (ARCHITECTURE §5.1). The real engine is libmpv on its
//! own thread (`player-mpv`); commands go in and events come out through
//! channels, so no caller ever blocks on mpv.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::{broadcast, watch};

use crate::{UiBridge, UiEvent};

/// What the engine may open: a local file or the loopback stream gateway.
///
/// The field is private: `file` and `loopback` are the only ways to build one,
/// so mpv never receives a URL it would resolve by itself (§5.1, no `smb://`,
/// no extension URL, §5.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayTarget(Target);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    /// Absolute UTF-8 path, read directly by mpv.
    File(String),
    /// `http://127.0.0.1:<port>/<path>`, served by the stream gateway (ADR-0004).
    Loopback { port: u16, path: String },
}

impl PlayTarget {
    /// The path must be absolute and valid UTF-8: `loadfile` takes a string,
    /// and a lossy conversion would point mpv at a file that does not exist.
    pub fn file(path: impl Into<PathBuf>) -> Result<Self, PlayerError> {
        let path = path.into();
        match path.to_str() {
            Some(text) if path.is_absolute() && !text.contains('\0') => {
                Ok(Self(Target::File(text.to_owned())))
            }
            _ => Err(PlayerError::InvalidTarget(
                path.to_string_lossy().into_owned(),
            )),
        }
    }

    /// `path` is the part after the port, without the leading `/`
    /// (e.g. `stream/<token>`).
    pub fn loopback(port: u16, path: impl Into<String>) -> Result<Self, PlayerError> {
        let path = path.into();
        let valid = port != 0
            && !path.is_empty()
            && !path.starts_with('/')
            && path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/-_.~".contains(&b))
            && path.split('/').all(|part| part != "..");
        if valid {
            Ok(Self(Target::Loopback { port, path }))
        } else {
            Err(PlayerError::InvalidTarget(format!("{port}/{path}")))
        }
    }

    /// The argument given to mpv's `loadfile`.
    pub fn to_mpv_arg(&self) -> String {
        match &self.0 {
            Target::File(path) => path.clone(),
            Target::Loopback { port, path } => format!("http://127.0.0.1:{port}/{path}"),
        }
    }
}

impl fmt::Display for PlayTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_mpv_arg())
    }
}

/// Commands accepted by the engine. Track selection comes with #59.
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerCommand {
    /// Replaces the current file. `start_s` resumes at that position.
    Load {
        target: PlayTarget,
        start_s: Option<f64>,
    },
    SetPaused(bool),
    /// Absolute position, in seconds. Negative values seek to the start.
    Seek {
        position_s: f64,
    },
    /// Stops playback; the engine stays alive for the next `Load`.
    Stop,
    /// 0 to 100, clamped by the engine.
    SetVolume(f64),
}

/// Why a file stopped playing. Only `Eof` may chain to the next episode (#61).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    Eof,
    Stop,
    Quit,
    Error,
    Redirect,
}

/// Engine events, published to every subscriber.
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerEvent {
    FileLoaded,
    /// Current position, in seconds. Rate-limited by the engine.
    Position(f64),
    /// Duration of the current file, in seconds.
    Duration(f64),
    Paused(bool),
    EndFile(EndReason),
    /// A failure reported by the engine (unreadable file, decoder error...).
    Error(String),
    /// The engine is gone: every later command returns `EngineStopped`.
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlayerError {
    #[error("le lecteur est arrêté")]
    EngineStopped,
    #[error("cible de lecture refusée : {0}")]
    InvalidTarget(String),
    #[error("commande du lecteur refusée : {0}")]
    Command(String),
}

/// Implemented over libmpv in `player-mpv`; a scripted fake lives in `testing`.
#[async_trait]
pub trait PlayerEngine: Send + Sync {
    /// Returns once the engine has applied the command. Asynchronous effects
    /// (file opened, end of file) arrive later as events.
    async fn send(&self, command: PlayerCommand) -> Result<(), PlayerError>;

    /// A slow subscriber may lag and skip events; it never blocks the engine.
    fn subscribe(&self) -> broadcast::Receiver<PlayerEvent>;
}

/// Tells the TV interface when a file is open *and* its video is drawn, so
/// that it turns transparent over the video. `video_drawn` is the surface's
/// renderer state: without it (no surface, GL failure, renderer gone) a file
/// plays without video and the interface stays opaque, never showing through
/// the transparent window. Runs until the engine is gone.
pub async fn report_playback_activity(
    mut events: broadcast::Receiver<PlayerEvent>,
    mut video_drawn: watch::Receiver<bool>,
    ui: Arc<dyn UiBridge>,
) {
    let mut file_open = false;
    let mut active = false;
    let mut drawn_open = true;
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Ok(PlayerEvent::FileLoaded) => file_open = true,
                Ok(PlayerEvent::EndFile(_) | PlayerEvent::Stopped) => file_open = false,
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
            // A closed channel keeps its last value: stop polling it.
            changed = video_drawn.changed(), if drawn_open => drawn_open = changed.is_ok(),
        }
        let now = file_open && *video_drawn.borrow_and_update();
        if now != active {
            active = now;
            ui.send(UiEvent::Playback { active });
        }
    }
    if active {
        ui.send(UiEvent::Playback { active: false });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::RecordingUiBridge;

    #[tokio::test]
    async fn playback_activity_follows_the_open_file() {
        let (tx, rx) = broadcast::channel(16);
        let (_drawn, drawn_rx) = watch::channel(true);
        let ui = Arc::new(RecordingUiBridge::default());
        let relay = tokio::spawn(report_playback_activity(rx, drawn_rx, ui.clone()));
        for event in [
            PlayerEvent::FileLoaded,
            PlayerEvent::Position(1.0),
            PlayerEvent::EndFile(EndReason::Eof),
            PlayerEvent::EndFile(EndReason::Stop),
            PlayerEvent::FileLoaded,
            PlayerEvent::FileLoaded,
            PlayerEvent::Stopped,
        ] {
            tx.send(event).unwrap();
        }
        drop(tx);
        relay.await.unwrap();
        assert_eq!(
            ui.events(),
            vec![
                UiEvent::Playback { active: true },
                UiEvent::Playback { active: false },
                UiEvent::Playback { active: true },
                UiEvent::Playback { active: false },
            ]
        );
    }

    #[tokio::test]
    async fn without_drawn_video_the_interface_stays_opaque() {
        let (tx, rx) = broadcast::channel(16);
        let (_drawn, drawn_rx) = watch::channel(false);
        let ui = Arc::new(RecordingUiBridge::default());
        let relay = tokio::spawn(report_playback_activity(rx, drawn_rx, ui.clone()));
        tx.send(PlayerEvent::FileLoaded).unwrap();
        tx.send(PlayerEvent::EndFile(EndReason::Eof)).unwrap();
        drop(tx);
        relay.await.unwrap();
        assert_eq!(ui.events(), vec![]);
    }

    #[tokio::test(start_paused = true)]
    async fn playback_activity_follows_the_renderer_during_a_file() {
        let (tx, rx) = broadcast::channel(16);
        let (drawn, drawn_rx) = watch::channel(false);
        let ui = Arc::new(RecordingUiBridge::default());
        let relay = tokio::spawn(report_playback_activity(rx, drawn_rx, ui.clone()));
        let settle = || tokio::time::sleep(std::time::Duration::from_millis(20));

        tx.send(PlayerEvent::FileLoaded).unwrap();
        settle().await;
        drawn.send(true).unwrap();
        settle().await;
        drawn.send(false).unwrap();
        settle().await;
        drop(drawn);
        drop(tx);
        relay.await.unwrap();
        assert_eq!(
            ui.events(),
            vec![
                UiEvent::Playback { active: true },
                UiEvent::Playback { active: false },
            ]
        );
    }

    #[test]
    fn file_target_must_be_absolute() {
        assert!(PlayTarget::file("films/a.mkv").is_err());
        assert!(PlayTarget::file("smb://nas/films/a.mkv").is_err());
        let target = PlayTarget::file("/media/films/a b.mkv").unwrap();
        assert_eq!(target.to_mpv_arg(), "/media/films/a b.mkv");
        assert!(PlayTarget::file("/media/a\0b.mkv").is_err());
    }

    #[test]
    #[cfg(unix)]
    fn file_target_rejects_a_path_that_is_not_utf8() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let latin1 = OsStr::from_bytes(b"/media/Film\xe9.mkv");
        assert!(matches!(
            PlayTarget::file(latin1),
            Err(PlayerError::InvalidTarget(_))
        ));
    }

    #[test]
    fn loopback_target_only_points_at_127_0_0_1() {
        let target = PlayTarget::loopback(41234, "stream/abc-DEF_1").unwrap();
        assert_eq!(
            target.to_mpv_arg(),
            "http://127.0.0.1:41234/stream/abc-DEF_1"
        );
    }

    #[test]
    fn loopback_target_rejects_anything_that_could_change_the_url() {
        for path in [
            "",
            "/stream/x",
            "stream/../admin",
            "stream/x?y=1",
            "stream/x#frag",
            "@evil.example/x",
            "stream/x y",
        ] {
            assert!(PlayTarget::loopback(8080, path).is_err(), "{path:?}");
        }
        assert!(PlayTarget::loopback(0, "stream/x").is_err());
    }
}
