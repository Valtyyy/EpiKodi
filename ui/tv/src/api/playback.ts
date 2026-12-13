import { useEffect, useState } from "react";
import { useTvApi, type PlaybackState } from "@om/shared";

/** Same as Rust's `PlaybackState::default()`, shown until the backend answers. */
export const IDLE_PLAYBACK: PlaybackState = {
  status: "idle",
  media_item_id: null,
  title: null,
  kind: null,
  position_ms: 0,
  duration_ms: null,
  volume: 100,
  video_active: false,
  error: null,
  resume_from_ms: null,
};

/**
 * The shared playback state (`PlaybackService`). Starts from the backend's snapshot, so a
 * page that subscribes after playback started (reload, late mount) still shows it, then
 * follows the `playback` events. The snapshot is asked for once the listener is registered,
 * so no change falls between the two; an event received before the snapshot answers is
 * newer than it, and the snapshot is then dropped.
 */
export function usePlaybackState(): PlaybackState {
  const api = useTvApi();
  const [state, setState] = useState<PlaybackState>(IDLE_PLAYBACK);
  useEffect(() => {
    let live = true;
    let pushed = false;
    const subscription = api.onUiEvent((event) => {
      if (event.type !== "playback") return;
      pushed = true;
      setState(event.state);
    });
    subscription.ready
      .then(() => (live ? api.getPlaybackState() : undefined))
      .then((snapshot) => {
        if (snapshot && live && !pushed) setState(snapshot);
      })
      // Without a snapshot the events still keep the state, from idle.
      .catch(() => undefined);
    return () => {
      live = false;
      subscription();
    };
  }, [api]);
  return state;
}

/**
 * Whether a file is open and its video drawn under the webview. While it is, the page marks
 * `<html data-playback="active">`: nothing opaque may cover the video (ADR-0002, plan A).
 */
export function usePlaybackActive(): boolean {
  const active = usePlaybackState().video_active;
  useEffect(() => {
    const root = document.documentElement;
    if (!active) return;
    root.dataset.playback = "active";
    return () => {
      delete root.dataset.playback;
    };
  }, [active]);
  return active;
}
