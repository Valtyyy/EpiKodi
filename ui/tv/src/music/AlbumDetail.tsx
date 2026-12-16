import { useEffect, useRef, type KeyboardEvent } from "react";
import {
  artworkUrl,
  formatError,
  useRovingGrid,
  type GridItemProps,
  type TrackView,
} from "@om/shared";
import { useAlbumDetail } from "../api/music";
import {
  Button,
  List,
  PlayIcon,
  pageClass,
  pageTitleClass,
  primaryClass,
  rowClass,
} from "../components";
import { COMPILATION_ARTIST, spokenDuration, trackCountText, trackName } from "./labels";

export interface AlbumDetailProps {
  albumId: string;
  onBack: () => void;
  backLabel?: string;
  /** OK on « Lire l'album ». `App` plays its first track; the music queue (#62) plugs in here. */
  onPlayAlbum?: (albumId: string) => void;
  /** OK on a track, with its `media_item` id. `App` plays it. */
  onPlayTrack?: (mediaItemId: string) => void;
}

function TrackRow({
  track,
  multiDisc,
  onPlay,
  ...rest
}: { track: TrackView; multiDisc: boolean; onPlay: () => void } & GridItemProps) {
  return (
    <Button
      className={`${rowClass} items-baseline gap-5`}
      aria-label={trackName(track, multiDisc)}
      data-track-id={track.id}
      onClick={onPlay}
      {...rest}
    >
      <span className="contents" aria-hidden="true">
        <span className="w-16 text-tv-md font-semibold text-content-muted tabular-nums group-focus:text-surface">
          {multiDisc && track.disc !== null && track.number !== null
            ? `${track.disc}.${track.number}`
            : (track.number ?? "")}
        </span>
        <span className="flex-1 text-tv-md font-semibold">{track.title}</span>
        {track.duration_ms !== null && (
          <span className="text-tv-sm text-content-muted tabular-nums group-focus:text-surface">
            {spokenDuration(track.duration_ms)}
          </span>
        )}
      </span>
    </Button>
  );
}

/**
 * One album: cover, title, artist, year, then its tracks. Focus starts on « Lire l'album »
 * once the data is settled. Back (Escape, or `back` from the remote) leaves, as does the
 * first button.
 */
export function AlbumDetail({
  albumId,
  onBack,
  backLabel = "Retour",
  onPlayAlbum,
  onPlayTrack,
}: AlbumDetailProps) {
  const detail = useAlbumDetail(albumId);
  const data = detail.data;
  const tracks = data?.tracks ?? [];
  const failure = data ? null : detail.error;
  const multiDisc = new Set(tracks.map((t) => t.disc ?? 1)).size > 1;

  // Row 0: back. Row 1: play, or the retry button on failure. Then one row per track.
  const rowLengths = [1];
  if (failure || tracks.length > 0) rowLengths.push(1);
  for (let i = 0; i < tracks.length; i++) rowLengths.push(1);
  const grid = useRovingGrid({ rowLengths });
  const root = useRef<HTMLElement>(null);

  // Back is focused at once so that Escape and OK work while the album loads.
  useEffect(() => {
    root.current?.querySelector<HTMLElement>("[data-back]")?.focus();
  }, []);

  const placed = useRef(false);
  useEffect(() => {
    // Cached data from an earlier visit is shown at once but refetched (staleTime 0): wait
    // for the fresh answer so that focus is not placed on rows it then replaces.
    if (placed.current || !data || detail.isFetching) return;
    placed.current = true;
    // Only when the viewer has not moved on meanwhile.
    const active = document.activeElement;
    if (active && active !== document.body && !active.hasAttribute("data-back")) return;
    root.current?.querySelector<HTMLElement>("[data-play-album]")?.focus();
  }, [data, detail.isFetching]);

  function onKeyDown(e: KeyboardEvent<HTMLElement>) {
    if (e.defaultPrevented || e.key !== "Escape") return;
    e.preventDefault();
    onBack();
  }

  const totalMs = tracks.reduce((sum, t) => sum + (t.duration_ms ?? 0), 0);
  return (
    <main ref={root} onKeyDown={onKeyDown} className={pageClass}>
      <div className="flex items-center gap-3">
        <Button onClick={onBack} data-back="" {...grid.getItemProps(0, 0)}>
          {backLabel}
        </Button>
      </div>

      {failure && (
        <div className="flex flex-col items-start gap-3">
          <p role="alert" className="text-tv-md text-danger">
            {formatError(failure)}
          </p>
          <Button onClick={() => void detail.refetch()} {...grid.getItemProps(1, 0)}>
            Réessayer
          </Button>
        </div>
      )}
      {detail.isPending && (
        <p role="status" className="text-tv-md text-content-muted">
          Chargement…
        </p>
      )}

      {data && (
        <>
          <header className="flex items-end gap-10 rounded-panel bg-surface-raised p-10">
            {data.album.cover !== null ? (
              <img
                src={artworkUrl(data.album.cover)}
                alt=""
                className="aspect-square w-64 shrink-0 rounded-card object-cover shadow-[0_24px_40px_-16px_rgb(0_0_0/0.7)]"
              />
            ) : (
              <span
                aria-hidden="true"
                data-testid="cover-placeholder"
                className="aspect-square w-64 shrink-0 rounded-card bg-surface"
              />
            )}
            <div className="flex flex-col items-start gap-3">
              <h1 className={`${pageTitleClass} text-balance`}>{data.album.title}</h1>
              <p className="text-tv-lg font-semibold">
                {data.album.artist_name ?? COMPILATION_ARTIST}
              </p>
              <p className="text-tv-md text-content-muted">
                {[
                  data.album.year !== null ? String(data.album.year) : null,
                  trackCountText(tracks.length),
                  totalMs > 0 ? spokenDuration(totalMs) : null,
                ]
                  .filter((part) => part !== null)
                  .join(" · ")}
              </p>
              {tracks.length > 0 && (
                <div className="mt-3">
                  <Button
                    data-play-album=""
                    className={primaryClass}
                    onClick={() => onPlayAlbum?.(albumId)}
                    {...grid.getItemProps(1, 0)}
                  >
                    <PlayIcon />
                    Lire l'album
                  </Button>
                </div>
              )}
            </div>
          </header>

          <List
            label="Pistes"
            items={tracks}
            getKey={(t) => t.id}
            empty="Aucune piste dans cet album."
            className="flex max-w-6xl flex-col gap-3"
            renderItem={(track, i) => (
              <TrackRow
                track={track}
                multiDisc={multiDisc}
                onPlay={() => onPlayTrack?.(track.id)}
                {...grid.getItemProps(2 + i, 0)}
              />
            )}
          />
        </>
      )}
    </main>
  );
}
