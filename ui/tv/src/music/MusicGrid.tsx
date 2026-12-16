import { useEffect, useRef, type KeyboardEvent } from "react";
import { artworkUrl, formatError, useRovingGrid } from "@om/shared";
import { flattenPages, useAlbums, useArtists } from "../api/music";
import {
  Button,
  Card,
  List,
  pageClass,
  pageTitleClass,
  toggleClass,
  useAnnounce,
} from "../components";
import {
  ALBUM_SORTS,
  ARTIST_SORTS,
  albumCountText,
  albumSubtitle,
  artistCountText,
  artistSubtitle,
} from "./labels";

/** Cards per row: the `grid-cols-5` of the list and the arrow navigation must agree on it. */
const COLUMNS = 5;
/** The next page is requested when focus gets this close to the end of what is loaded. */
const PREFETCH_CARDS = 2 * COLUMNS;

export type MusicMode = "artists" | "albums";

/** Sort choices, as an index into `ARTIST_SORTS` / `ALBUM_SORTS`. */
export interface MusicSorts {
  artists: number;
  albums: number;
  /** The albums of one artist. */
  artist: number;
}

export interface MusicGridProps {
  mode: MusicMode;
  onModeChange: (mode: MusicMode) => void;
  /** Set on an artist's screen: only their albums, no mode toggle, and a back button. */
  artist?: { id: string; name: string };
  sorts: MusicSorts;
  /** Owned by the parent: the grid is remounted on the way back, and keeps the sort. */
  onSortChange: (key: keyof MusicSorts, index: number) => void;
  onSelectArtist: (artist: { id: string; name: string }) => void;
  onSelectAlbum: (albumId: string) => void;
  onBack?: () => void;
  backLabel?: string;
  /** The artist or album the viewer comes back from: its card takes focus again on mount. */
  restoreId?: string;
}

interface Tile {
  id: string;
  title: string;
  subtitle: string;
  cover: string | null;
}

/**
 * The music grids, read from the database only (C6): artists, all albums, or the albums of
 * one artist. Artists and albums are both browsable from the top because a compilation has
 * no artist to reach it by. Same shape as the series grid.
 */
export function MusicGrid({
  mode,
  onModeChange,
  artist,
  sorts,
  onSortChange,
  onSelectArtist,
  onSelectAlbum,
  onBack,
  backLabel = "Retour",
  restoreId,
}: MusicGridProps) {
  const announce = useAnnounce();
  const showsArtists = artist === undefined && mode === "artists";
  const sortKey: keyof MusicSorts = artist ? "artist" : mode;
  const sortIndex = sorts[sortKey];
  const artistSort = ARTIST_SORTS[sorts.artists];
  const albumSort = ALBUM_SORTS[artist ? sorts.artist : sorts.albums];
  const artists = useArtists(artistSort.query, showsArtists);
  const albums = useAlbums({ ...albumSort.query, artistId: artist?.id }, !showsArtists);
  const active = showsArtists ? artists : albums;
  const sortLabel = showsArtists ? artistSort.label : albumSort.label;
  const sortCount = showsArtists ? ARTIST_SORTS.length : ALBUM_SORTS.length;

  const tiles: Tile[] = showsArtists
    ? flattenPages(artists.data?.pages).map((a) => ({
        id: a.id,
        title: a.name,
        subtitle: artistSubtitle(a),
        cover: a.cover,
      }))
    : flattenPages(albums.data?.pages).map((a) => ({
        id: a.id,
        title: a.title,
        subtitle: albumSubtitle(a, artist === undefined),
        cover: a.cover,
      }));
  const total = active.data?.pages[active.data.pages.length - 1].total ?? 0;
  const countText = showsArtists ? artistCountText(total) : albumCountText(total);
  // Only a first load that failed is fatal: a failed refetch keeps the grid on screen.
  const failure = active.data ? null : active.error;
  const restoreIndex = restoreId === undefined ? -1 : tiles.findIndex((t) => t.id === restoreId);

  // Row 0 holds the controls (back or mode toggle, then the sort button); row 1 the retry
  // button on a failed load, or else the first row of cards (the two never coexist).
  const controls = artist ? 2 : 3;
  const sortCol = controls - 1;
  const rowLengths = [controls];
  if (failure) rowLengths.push(1);
  for (let i = 0; i < tiles.length; i += COLUMNS)
    rowLengths.push(Math.min(COLUMNS, tiles.length - i));
  const grid = useRovingGrid({
    rowLengths,
    // The list comes from the query cache on the way back, so it is there on first render.
    initial:
      restoreIndex >= 0
        ? { row: 1 + Math.floor(restoreIndex / COLUMNS), col: restoreIndex % COLUMNS }
        : undefined,
  });

  // The count of a new listing is only known once it arrives: announced then, not on press.
  const pending = useRef<string | null>(null);
  const settled = active.data !== undefined && !active.isPlaceholderData;

  const restored = useRef(false);
  const restoreCard = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (restored.current || restoreId === undefined) return;
    if (restoreIndex >= 0) {
      restored.current = true;
      // The card itself rather than `focusActive`: when the cache was collected while the
      // detail was open, the list arrives after mount and `initial` was not applied.
      restoreCard.current?.focus();
    } else if (settled) {
      // Gone from the library, or not on a loaded page: a control rather than nowhere, as
      // the button that had focus is unmounted.
      restored.current = true;
      grid.focusActive();
    }
  }, [restoreId, restoreIndex, settled, grid]);
  useEffect(() => {
    if (pending.current === null) return;
    if (settled) announce(`${pending.current}, ${countText}`);
    if (settled || failure) pending.current = null;
  }, [settled, failure, countText, announce, sortIndex, mode]);

  function nextSort() {
    const next = (sortIndex + 1) % sortCount;
    onSortChange(sortKey, next);
    const spoken = showsArtists ? ARTIST_SORTS[next].spoken : ALBUM_SORTS[next].spoken;
    pending.current = `Tri : ${spoken}`;
  }

  function chooseMode(next: MusicMode) {
    if (next === mode) return;
    onModeChange(next);
    pending.current = next === "artists" ? "Artistes" : "Albums";
  }

  function onCardFocus(index: number) {
    if (
      index >= tiles.length - PREFETCH_CARDS &&
      active.hasNextPage &&
      !active.isFetchingNextPage
    ) {
      void active.fetchNextPage();
    }
  }

  function onKeyDown(e: KeyboardEvent<HTMLElement>) {
    if (!onBack || e.defaultPrevented || e.key !== "Escape") return;
    e.preventDefault();
    onBack();
  }

  const label = artist ? `Albums de ${artist.name}` : showsArtists ? "Artistes" : "Albums";
  return (
    <main onKeyDown={onKeyDown} className={pageClass}>
      <h1 className={pageTitleClass}>{artist ? artist.name : "Musique"}</h1>
      <div className="flex flex-wrap items-center gap-3">
        {artist ? (
          <Button onClick={onBack} {...grid.getItemProps(0, 0)}>
            {backLabel}
          </Button>
        ) : (
          <div role="group" aria-label="Affichage" className="flex gap-3">
            {(["artists", "albums"] as const).map((m, i) => (
              <Button
                key={m}
                aria-pressed={m === mode}
                className={toggleClass}
                onClick={() => chooseMode(m)}
                {...grid.getItemProps(0, i)}
              >
                {m === "artists" ? "Artistes" : "Albums"}
              </Button>
            ))}
          </div>
        )}
        <Button onClick={nextSort} {...grid.getItemProps(0, sortCol)}>
          Tri : {sortLabel}
        </Button>
        {settled && <p className="text-tv-md text-content-muted">{countText}</p>}
      </div>

      {failure && (
        <div className="flex flex-col items-start gap-3">
          <p role="alert" className="text-tv-md text-danger">
            {formatError(failure)}
          </p>
          <Button onClick={() => void active.refetch()} {...grid.getItemProps(1, 0)}>
            Réessayer
          </Button>
        </div>
      )}
      {active.isPending && active.fetchStatus !== "idle" && (
        <p role="status" className="text-tv-md text-content-muted">
          Chargement…
        </p>
      )}
      {active.data && tiles.length === 0 && (
        <p className="text-tv-md text-content-muted">
          Aucune musique pour le moment. Ajoutez une source dans l'onglet Sources, puis lancez son
          analyse.
        </p>
      )}
      {tiles.length > 0 && (
        <div aria-busy={active.isPlaceholderData}>
          <List
            label={label}
            items={tiles}
            getKey={(t) => t.id}
            empty=""
            className="-mx-3 grid grid-cols-5 gap-y-10 [&>li]:px-3 [&>li]:pt-5"
            renderItem={(tile, i) => {
              const item = grid.getItemProps(1 + Math.floor(i / COLUMNS), i % COLUMNS);
              return (
                <Card
                  fluid
                  ledge
                  shape="square"
                  title={tile.title}
                  subtitle={tile.subtitle}
                  imageSrc={tile.cover === null ? undefined : artworkUrl(tile.cover)}
                  onClick={() =>
                    showsArtists
                      ? onSelectArtist({ id: tile.id, name: tile.title })
                      : onSelectAlbum(tile.id)
                  }
                  {...item}
                  ref={(el: HTMLElement | null) => {
                    item.ref(el);
                    if (tile.id === restoreId) restoreCard.current = el;
                  }}
                  onFocus={() => {
                    item.onFocus();
                    onCardFocus(i);
                  }}
                />
              );
            }}
          />
        </div>
      )}
      {active.isFetchingNextPage && (
        <p role="status" className="text-tv-md text-content-muted">
          Chargement de la suite…
        </p>
      )}
      {active.isFetchNextPageError && active.error && (
        <p role="alert" className="text-tv-md text-danger">
          La suite n'a pas pu être chargée : {formatError(active.error)}
        </p>
      )}
    </main>
  );
}
