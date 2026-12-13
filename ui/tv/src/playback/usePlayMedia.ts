import { useCallback, useRef, useState } from "react";
import { formatError, toAppError, useTvApi } from "@om/shared";
import { useAnnounce } from "../components";

export interface PlayMedia {
  /** Why the last attempt failed, until the next one; the library stays on screen. */
  error: string | null;
  clearError: () => void;
  /** A movie, an episode or a track, by `media_item` id. */
  playMedia: (mediaItemId: string) => Promise<void>;
  /**
   * The album's first track. There is no queue yet (#62): the rest of the album does not
   * follow.
   */
  playAlbum: (albumId: string) => Promise<void>;
}

/**
 * Starts playback from the library screens. The playback screen itself appears from the
 * backend's `playback` events; a start that is refused (`source_unreachable`,
 * `smb_playback_unavailable`, `file_missing`...) produces no state change, so its error is
 * shown and announced here.
 */
export function usePlayMedia(): PlayMedia {
  const api = useTvApi();
  const announce = useAnnounce();
  const [error, setError] = useState<string | null>(null);
  const attempt = useRef(0);

  const start = useCallback(
    async (mediaItemId: () => Promise<string>) => {
      const current = ++attempt.current;
      setError(null);
      try {
        await api.play(await mediaItemId());
      } catch (e) {
        const err = toAppError(e);
        // A later start, or a stop, replaced this one: nothing failed.
        if (current !== attempt.current || err.code === "playback_cancelled") return;
        // A file that failed once loading has an error state: the playback screen already
        // shows and announces it, and the library must not keep a copy behind it.
        const state = await api.getPlaybackState().catch(() => null);
        if (current !== attempt.current || state?.status === "error") return;
        const text = formatError(err);
        setError(text);
        announce(text, "assertive");
      }
    },
    [api, announce],
  );

  const playMedia = useCallback((id: string) => start(async () => id), [start]);
  const playAlbum = useCallback(
    (albumId: string) =>
      start(async () => {
        const { tracks } = await api.albumDetail(albumId);
        const first = tracks[0];
        if (!first) throw { code: "not_found", message: "Cet album ne contient aucune piste." };
        return first.id;
      }),
    [api, start],
  );
  const clearError = useCallback(() => setError(null), []);

  return { error, clearError, playMedia, playAlbum };
}
