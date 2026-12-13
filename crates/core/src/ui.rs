//! Port towards the TV interface (ARCHITECTURE.md section 3, ADR-0001).

use serde::Serialize;

use crate::{InputAction, PlaybackState, SourceHealth};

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
    /// The shared playback state changed (`PlaybackService`). Progress alone
    /// is rate-limited; the current state comes from `get_playback_state`.
    /// While `state.video_active`, the TV interface stays transparent over
    /// the video (ADR-0002, plan A).
    Playback { state: PlaybackState },
}

/// Implemented with `AppHandle::emit` in `src-tauri`; services never see Tauri.
pub trait UiBridge: Send + Sync {
    /// Fire and forget: no interface listening is not an error.
    fn send(&self, event: UiEvent);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_wire_format() {
        let json = serde_json::to_value(UiEvent::Playback {
            state: PlaybackState::default(),
        })
        .unwrap();
        assert_eq!(json["type"], "playback");
        assert_eq!(json["state"]["status"], "idle");
        assert_eq!(json["state"]["video_active"], false);
        assert_eq!(json["state"]["media_item_id"], serde_json::Value::Null);
    }
}
