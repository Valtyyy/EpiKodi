//! libmpv-backed `PlayerEngine` (ARCHITECTURE §5.1, ADR-0002).
//!
//! Threads (ARCHITECTURE §3, execution model):
//! - the `mpv` thread is the only one calling the mpv client API; commands
//!   come in through a channel, events go out on a `broadcast`;
//! - mpv's wakeup callback only posts a message to that channel;
//! - the GL thread (GTK, in `src-tauri`) only uses the render API, through
//!   `VideoOutput` and `VideoRenderer`, never the client API. The render
//!   context hangs off a second client handle created on the `mpv` thread.
//!
//! The locale is set once, by `init_process_locale` before any thread exists;
//! the engine only checks it.

mod engine;
mod locale;
mod options;
mod render;

pub use engine::MpvEngine;
pub use locale::{check_c_numeric, init_process_locale};
pub use options::{ALLOWED_EXTRA, BUILTIN_SCRIPTS_OFF, CLOSED_OPTIONS, MpvOptions};
pub use render::{NativeDisplay, VideoOutput, VideoRenderer};

/// Why the engine could not start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StartError {
    #[error("LC_NUMERIC vaut « {0} » au lieu de « C »")]
    Locale(String),
    #[error("option mpv non autorisée : {0}")]
    ForbiddenOption(String),
    #[error("option mpv {key}={value} refusée : {reason}")]
    Option {
        key: String,
        value: String,
        reason: String,
    },
    #[error("initialisation de mpv impossible : {0}")]
    Init(String),
    #[error("fil mpv : {0}")]
    Thread(String),
}

/// The render context could not be created or could not draw.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("rendu vidéo mpv : {0}")]
pub struct RenderError(pub String);
