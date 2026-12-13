import { keepPreviousData, useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { useTvApi, type AlbumSort, type SortOrder } from "@om/shared";

/** Rows of the grid are 5 cards wide: 12 rows per page keeps a page well past one screen. */
export const MUSIC_PAGE_SIZE = 60;

export interface ArtistListing {
  order: SortOrder;
}

export interface AlbumListing {
  /** Only the albums of this artist; all albums when absent. */
  artistId?: string;
  sort: AlbumSort;
  order: SortOrder;
}

function nextOffset(last: { items: unknown[]; offset: number; total: number }) {
  const next = last.offset + last.items.length;
  // An empty page ends the walk even if `total` says more: the library shrank meanwhile.
  return last.items.length > 0 && next < last.total ? next : undefined;
}

/**
 * The artist grid, one page at a time, from the database only (C6). Stale as soon as it is
 * shown, like the other grids: a scan or an enrichment that brings a cover changes it.
 * `enabled` is false while the albums are the ones on screen.
 */
export function useArtists(listing: ArtistListing, enabled: boolean) {
  const api = useTvApi();
  return useInfiniteQuery({
    queryKey: ["music", "artists", listing.order],
    queryFn: ({ pageParam }) =>
      api.listArtists({ order: listing.order, limit: MUSIC_PAGE_SIZE, offset: pageParam }),
    initialPageParam: 0,
    getNextPageParam: nextOffset,
    placeholderData: keepPreviousData,
    staleTime: 0,
    enabled,
  });
}

export function useAlbums(listing: AlbumListing, enabled: boolean) {
  const api = useTvApi();
  return useInfiniteQuery({
    queryKey: ["music", "albums", listing.artistId ?? null, listing.sort, listing.order],
    queryFn: ({ pageParam }) =>
      api.listAlbums({
        artist_id: listing.artistId ?? null,
        sort: listing.sort,
        order: listing.order,
        limit: MUSIC_PAGE_SIZE,
        offset: pageParam,
      }),
    initialPageParam: 0,
    getNextPageParam: nextOffset,
    placeholderData: keepPreviousData,
    staleTime: 0,
    enabled,
  });
}

/** Loaded pages as one list; a row repeated by drifting offsets keeps its first occurrence. */
export function flattenPages<T extends { id: string }>(
  pages: readonly { items: T[] }[] | undefined,
): T[] {
  const seen = new Set<string>();
  const out: T[] = [];
  for (const page of pages ?? []) {
    for (const item of page.items) {
      if (!seen.has(item.id)) {
        seen.add(item.id);
        out.push(item);
      }
    }
  }
  return out;
}

export function useAlbumDetail(albumId: string) {
  const api = useTvApi();
  return useQuery({
    queryKey: ["music", "album", albumId],
    queryFn: () => api.albumDetail(albumId),
    staleTime: 0,
  });
}
