//! Port towards the TV interface (ARCHITECTURE.md section 3, ADR-0001).

use serde::Serialize;

use crate::{InputAction, SourceHealth};

/// Everything core pushes to the TV interface. Serialised as `{ "type": ..., ... }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum UiEvent {
    /// An input from another device (phone remote), handled like a living-room key.
    Input { action: InputAction },
    /// A source changed state (`SourceRegistry`); the initial states come from
    /// the `get_source_health` command.
    SourceHealth {
        source_id: String,
        health: SourceHealth,
    },
}

/// Implemented with `AppHandle::emit` in `src-tauri`; services never see Tauri.
pub trait UiBridge: Send + Sync {
    /// Fire and forget: no interface listening is not an error.
    fn send(&self, event: UiEvent);
}
