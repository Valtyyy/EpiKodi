//! Playback engine port (ARCHITECTURE §5.1). The real engine is libmpv on its
//! own thread (`player-mpv`); commands go in and events come out through
//! channels, so no caller ever blocks on mpv.

use std::fmt;
use std::path::PathBuf;

use async_trait::async_trait;
use tokio::sync::broadcast;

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

/// Identity of one `Load`, chosen by the caller and echoed by the engine on
/// that load's `FileLoaded` and `EndFile`. Loads overlap (a `Load` replaces a
/// file whose end is still to come, a deferred `Load` may never run): only
/// this identity tells which file an event is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LoadId(pub u64);

impl fmt::Display for LoadId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// Commands accepted by the engine. Track selection comes with #59.
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerCommand {
    /// Replaces the current file. `start_s` resumes at that position. Every
    /// accepted `Load` ends with an `EndFile` carrying `load`, unless a later
    /// `Load` or a `Stop` replaces it before it opens.
    Load {
        load: LoadId,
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
    /// The file of this load is open.
    FileLoaded(LoadId),
    /// Current position, in seconds. Rate-limited by the engine.
    Position(f64),
    /// Duration of the current file, in seconds.
    Duration(f64),
    Paused(bool),
    /// The file of this load stopped, or could not be opened. `error` says
    /// why (unreadable file, decoder error...) when `reason` is `Error`.
    EndFile {
        load: LoadId,
        reason: EndReason,
        error: Option<String>,
    },
    /// A problem tied to no load (the video surface went away...): playback
    /// goes on. A failed load is reported by its `EndFile`.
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

#[cfg(test)]
mod tests {
    use super::*;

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
