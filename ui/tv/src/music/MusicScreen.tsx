import { useState } from "react";
import { AlbumDetail } from "./AlbumDetail";
import { MusicGrid, type MusicMode, type MusicSorts } from "./MusicGrid";

export interface MusicScreenProps {
  /** OK on « Lire l'album ». `App` plays its first track; the music queue (#62) plugs in here. */
  onPlayAlbum?: (albumId: string) => void;
  /** OK on a track, with its `media_item` id. `App` plays it. */
  onPlayTrack?: (mediaItemId: string) => void;
  /** Opens on this album, above the album grid (an album picked on the home screen). */
  openAlbumId?: string;
}

type Route = { kind: "artist"; id: string; name: string } | { kind: "album"; id: string };

/**
 * The music grids (artists or albums), and behind them an artist's albums, then an album.
 * Back returns to the screen it came from with focus on the card it left. The screens are
 * remounted rather than kept hidden: a hidden grid would stay in the tab bar's « first
 * focusable » lookup. Mode and sorts live here for that reason: they survive the remount.
 */
export function MusicScreen({ onPlayAlbum, onPlayTrack, openAlbumId }: MusicScreenProps) {
  // Back from an album opened from home lands on the album grid, where that album lives.
  const [mode, setMode] = useState<MusicMode>(openAlbumId ? "albums" : "artists");
  const [sorts, setSorts] = useState<MusicSorts>({ artists: 0, albums: 0, artist: 0 });
  const [stack, setStack] = useState<Route[]>(
    openAlbumId ? [{ kind: "album", id: openAlbumId }] : [],
  );
  // Kept after leaving a screen: it is what the screen below restores focus to.
  const [restoreId, setRestoreId] = useState<string | undefined>(undefined);

  const top = stack[stack.length - 1];
  const below = stack[stack.length - 2];

  function push(route: Route) {
    setRestoreId(undefined);
    setStack((s) => [...s, route]);
  }
  function pop() {
    setRestoreId(top?.id);
    setStack((s) => s.slice(0, -1));
  }
  const onSortChange = (key: keyof MusicSorts, index: number) =>
    setSorts((s) => ({ ...s, [key]: index }));

  const selectArtist = (artist: { id: string; name: string }) =>
    push({ kind: "artist", ...artist });
  const selectAlbum = (id: string) => push({ kind: "album", id });

  if (top?.kind === "album") {
    return (
      <AlbumDetail
        albumId={top.id}
        backLabel={below?.kind === "artist" ? `Retour à ${below.name}` : "Retour aux albums"}
        onBack={pop}
        onPlayAlbum={onPlayAlbum}
        onPlayTrack={onPlayTrack}
      />
    );
  }
  if (top?.kind === "artist") {
    return (
      <MusicGrid
        // A fresh grid per artist: its focus and pages are its own.
        key={top.id}
        mode={mode}
        onModeChange={setMode}
        artist={top}
        sorts={sorts}
        onSortChange={onSortChange}
        onSelectArtist={selectArtist}
        onSelectAlbum={selectAlbum}
        onBack={pop}
        backLabel="Retour aux artistes"
        restoreId={restoreId}
      />
    );
  }
  return (
    <MusicGrid
      mode={mode}
      onModeChange={setMode}
      sorts={sorts}
      onSortChange={onSortChange}
      onSelectArtist={selectArtist}
      onSelectAlbum={selectAlbum}
      restoreId={restoreId}
    />
  );
}
