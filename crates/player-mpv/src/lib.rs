//! libmpv-backed `PlayerEngine` (ARCHITECTURE §5.1, ADR-0002).
//!
//! Threads (ARCHITECTURE §3, execution model):
//! - the `mpv` thread is the only one calling the mpv client API; commands
//!   come in through a channel, events go out on a `broadcast`;
//! - mpv's wakeup callback only posts a message to that channel;
//! - the GTK thread will only use the render API (#57), never the client API.

mod engine;
mod locale;
mod options;

pub use engine::MpvEngine;
pub use locale::ensure_c_numeric;
pub use options::{BUILTIN_SCRIPTS_OFF, CLOSED_OPTIONS, MpvOptions};

/// Why the engine could not start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StartError {
    #[error("LC_NUMERIC vaut « {0} » au lieu de « C »")]
    Locale(String),
    #[error("option mpv fermée, non modifiable : {0}")]
    ClosedOption(String),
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
