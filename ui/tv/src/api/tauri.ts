import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { toAppError, type TvApiClient, type UiEvent } from "@om/shared";

/** Same name as `UI_EVENT` in src-tauri/src/ui_bridge.rs. */
const UI_EVENT = "ui-event";

/**
 * Tauri rejects with a plain string when a command is unknown or its arguments do not
 * deserialize: normalized here so every rejection really is the `AppError` the query
 * cache and the components are typed against.
 */
function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  return invoke<T>(command, args).catch((err: unknown) => {
    throw toAppError(err);
  });
}

/**
 * This module is the only one allowed to import `@tauri-apps/*` (ESLint): components
 * reach the backend through `useApi`/`useTvApi`, so they also run on the fake client.
 */
export function createTauriApiClient(): TvApiClient {
  return {
    sendInput: (action) => call("send_input", { action }),
    getSettings: () => call("get_settings"),
    updateSettings: (patch) => call("update_settings", { patch }),
    setSecret: (key, value) => call("set_secret", { key, value }),
    clearSecret: (key) => call("clear_secret", { key }),
    getSourceHealth: () => call("get_source_health"),
    rescanSource: (sourceId) => call("rescan_source", { sourceId }),
    listSources: () => call("list_sources"),
    // `undefined` arguments are dropped by JSON: they reach Rust as `None`.
    testSource: (draft, password, sourceId) => call("test_source", { draft, password, sourceId }),
    createSource: (draft, password) => call("create_source", { draft, password }),
    updateSource: (sourceId, draft, password) =>
      call("update_source", { sourceId, draft, password }),
    deleteSource: (sourceId) => call("delete_source", { sourceId }),
    listMovies: (query) => call("list_movies", { query }),
    listSeries: (query) => call("list_series", { query }),
    seriesDetail: (seriesId) => call("series_detail", { seriesId }),
    listEpisodes: (seasonId) => call("list_episodes", { seasonId }),
    listArtists: (query) => call("list_artists", { query }),
    listAlbums: (query) => call("list_albums", { query }),
    albumDetail: (albumId) => call("album_detail", { albumId }),
    getPlaybackState: () => call("get_playback_state"),
    play: (mediaItemId) => call("play", { mediaItemId }),
    pause: () => call("pause"),
    resume: () => call("resume"),
    togglePause: () => call("toggle_pause"),
    stop: () => call("stop"),
    seek: (to) => call("seek", { to }),
    // `u8` on the Rust side: a fraction or an out-of-range number would not deserialize.
    setVolume: (volume) =>
      call("set_volume", { volume: Math.round(Math.min(Math.max(volume, 0), 100)) }),
    readClipboardText: () => call("read_clipboard_text"),
    onUiEvent: (listener) => {
      // Rejects outside Tauri (`pnpm dev` in a browser): no backend, so no events.
      const unlisten = listen<UiEvent>(UI_EVENT, (e) => listener(e.payload)).catch(() => undefined);
      return Object.assign(() => void unlisten.then((stop) => stop?.()), {
        ready: unlisten.then(() => undefined),
      });
    },
  };
}
