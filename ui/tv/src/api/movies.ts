import { keepPreviousData, useInfiniteQuery } from "@tanstack/react-query";
import {
  useTvApi,
  type MovieFilter,
  type MovieSort,
  type MovieView,
  type SortOrder,
} from "@om/shared";

/** Rows of the grid are 5 cards wide: 12 rows per page keeps a page well past one screen. */
export const MOVIES_PAGE_SIZE = 60;

export interface MovieListing {
  sort: MovieSort;
  order: SortOrder;
  filter: MovieFilter;
}

/**
 * The movie grid, one page at a time. Reads go through `list_movies`, which only queries
 * the database: no network on a browsing path (C6).
 *
 * Unlike the settings, the library changes behind the client's back (a scan, an enrichment
 * that brings a poster), so the list is stale as soon as it is shown: coming back to the
 * screen refetches it. The previous listing stays on screen while a new sort or filter loads.
 */
export function useMovies(listing: MovieListing) {
  const api = useTvApi();
  return useInfiniteQuery({
    queryKey: ["movies", listing.sort, listing.order, listing.filter],
    queryFn: ({ pageParam }) =>
      api.listMovies({ ...listing, limit: MOVIES_PAGE_SIZE, offset: pageParam }),
    initialPageParam: 0,
    getNextPageParam: (last) => {
      const next = last.offset + last.items.length;
      // An empty page ends the walk even if `total` says more: the library shrank meanwhile.
      return last.items.length > 0 && next < last.total ? next : undefined;
    },
    placeholderData: keepPreviousData,
    staleTime: 0,
  });
}

/**
 * Loaded pages as one list. Offsets drift when a scan adds a work between two pages, which
 * can repeat a row: the first occurrence wins, so React keys stay unique.
 */
export function flattenMovies(pages: readonly { items: MovieView[] }[] | undefined): MovieView[] {
  const seen = new Set<string>();
  const out: MovieView[] = [];
  for (const page of pages ?? []) {
    for (const movie of page.items) {
      if (!seen.has(movie.id)) {
        seen.add(movie.id);
        out.push(movie);
      }
    }
  }
  return out;
}
