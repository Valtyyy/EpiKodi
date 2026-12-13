import { keepPreviousData, useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { useTvApi, type SeriesSort, type SeriesView, type SortOrder } from "@om/shared";

/** Rows of the grid are 5 cards wide: 12 rows per page keeps a page well past one screen. */
export const SERIES_PAGE_SIZE = 60;

export interface SeriesListing {
  sort: SeriesSort;
  order: SortOrder;
}

/**
 * The series grid, one page at a time, from the database only (C6). Stale as soon as it is
 * shown, like the movies: a scan or a finished episode changes it behind the client's back.
 */
export function useSeries(listing: SeriesListing) {
  const api = useTvApi();
  return useInfiniteQuery({
    queryKey: ["series", listing.sort, listing.order],
    queryFn: ({ pageParam }) =>
      api.listSeries({ ...listing, limit: SERIES_PAGE_SIZE, offset: pageParam }),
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

/** Loaded pages as one list; a row repeated by drifting offsets keeps its first occurrence. */
export function flattenSeries(pages: readonly { items: SeriesView[] }[] | undefined): SeriesView[] {
  const seen = new Set<string>();
  const out: SeriesView[] = [];
  for (const page of pages ?? []) {
    for (const series of page.items) {
      if (!seen.has(series.id)) {
        seen.add(series.id);
        out.push(series);
      }
    }
  }
  return out;
}

/** Refetched on every visit: the resume point and the episode to play next move with playback. */
export function useSeriesDetail(seriesId: string) {
  const api = useTvApi();
  return useQuery({
    queryKey: ["series", "detail", seriesId],
    queryFn: () => api.seriesDetail(seriesId),
    staleTime: 0,
  });
}

export function useEpisodes(seasonId: string | undefined) {
  const api = useTvApi();
  return useQuery({
    queryKey: ["series", "episodes", seasonId],
    queryFn: () => api.listEpisodes(seasonId ?? ""),
    enabled: seasonId !== undefined,
    staleTime: 0,
  });
}
