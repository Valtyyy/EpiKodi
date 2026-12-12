import { useEffect, useState } from "react";
import { useTvApi } from "@om/shared";

/**
 * Whether a file is open in the player (`playback` events). While it is, the page marks
 * `<html data-playback="active">`: the video is drawn under the webview, so nothing
 * opaque may cover it (ADR-0002, plan A).
 */
export function usePlaybackActive(): boolean {
  const api = useTvApi();
  const [active, setActive] = useState(false);
  useEffect(
    () =>
      api.onUiEvent((event) => {
        if (event.type === "playback") setActive(event.active);
      }),
    [api],
  );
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
