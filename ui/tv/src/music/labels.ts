import type { AlbumSort, AlbumView, ArtistView, SortOrder, TrackView } from "@om/shared";

export const ARTIST_SORTS: readonly {
  label: string;
  spoken: string;
  query: { order: SortOrder };
}[] = [
  { label: "Nom (A à Z)", spoken: "nom, de A à Z", query: { order: "asc" } },
  { label: "Nom (Z à A)", spoken: "nom, de Z à A", query: { order: "desc" } },
];

export const ALBUM_SORTS: readonly {
  label: string;
  spoken: string;
  query: { sort: AlbumSort; order: SortOrder };
}[] = [
  { label: "Titre (A à Z)", spoken: "titre, de A à Z", query: { sort: "title", order: "asc" } },
  {
    label: "Année (récents d'abord)",
    spoken: "année, des plus récents aux plus anciens",
    query: { sort: "year", order: "desc" },
  },
  {
    label: "Année (anciens d'abord)",
    spoken: "année, des plus anciens aux plus récents",
    query: { sort: "year", order: "asc" },
  },
];

/** Shown and spoken for an album with no album artist. */
export const COMPILATION_ARTIST = "Artistes divers";

const plural = (n: number, one: string, many: string) => `${n} ${n > 1 ? many : one}`;

export const artistCountText = (n: number) => plural(n, "artiste", "artistes");
export const albumCountText = (n: number) => plural(n, "album", "albums");
export const trackCountText = (n: number) => plural(n, "piste", "pistes");

export function artistSubtitle(artist: ArtistView): string {
  return `${albumCountText(artist.album_count)} · ${trackCountText(artist.track_count)}`;
}

/** « Daft Punk · 2001 »: the artist is dropped under an artist's own screen. */
export function albumSubtitle(album: AlbumView, withArtist = true): string {
  const parts: string[] = [];
  if (withArtist) parts.push(album.artist_name ?? COMPILATION_ARTIST);
  if (album.year !== null) parts.push(String(album.year));
  return parts.join(" · ");
}

/** « 3 min 45 », « 1 h 02 min »: short enough to speak and to read. */
export function spokenDuration(ms: number): string {
  const totalSeconds = Math.round(ms / 1000);
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  if (hours > 0) return `${hours} h ${String(minutes).padStart(2, "0")} min`;
  if (minutes > 0) return seconds > 0 ? `${minutes} min ${seconds}` : `${minutes} min`;
  return `${seconds} s`;
}

/** « Piste 3, Titre, 3 min 45 »; « Disque 2, piste 1, … » on a multi-disc album. */
export function trackName(track: TrackView, multiDisc: boolean): string {
  const parts: string[] = [];
  if (track.number !== null) {
    const label = multiDisc && track.disc !== null ? `Disque ${track.disc}, piste` : "Piste";
    parts.push(`${label} ${track.number}`);
  }
  parts.push(track.title);
  if (track.duration_ms !== null) parts.push(spokenDuration(track.duration_ms));
  return parts.join(", ");
}
