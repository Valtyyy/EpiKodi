import { useQuery } from "@tanstack/react-query";
import { useTvApi } from "@om/shared";

/** Cards per shelf: past what one screen shows, short of a page nobody scrolls through. */
export const SHELF_SIZE = 20;

/*
 * The home shelves, read from the database only (C6). Their keys start with the listing's
 * own (`movies`, `series`, `music`): what invalidates a listing after playback or a scan
 * refreshes the shelf too. Stale at once, like the grids.
 */

/** « Reprendre »: started and unfinished movies, the last played first. */
export function useResumeMovies() {
  const api = useTvApi();
  return useQuery({
    queryKey: ["movies", "home", "resume"],
    queryFn: () =>
      api.listMovies({
        sort: "last_played",
        order: "desc",
        filter: "in_progress",
        limit: SHELF_SIZE,
        offset: 0,
      }),
    staleTime: 0,
  });
}

export function useRecentMovies() {
  const api = useTvApi();
  return useQuery({
    queryKey: ["movies", "home", "recent"],
    queryFn: () =>
      api.listMovies({ sort: "added", order: "desc", filter: "all", limit: SHELF_SIZE, offset: 0 }),
    staleTime: 0,
  });
}

export function useRecentSeries() {
  const api = useTvApi();
  return useQuery({
    queryKey: ["series", "home", "recent"],
    queryFn: () => api.listSeries({ sort: "added", order: "desc", limit: SHELF_SIZE, offset: 0 }),
    staleTime: 0,
  });
}

export function useHomeAlbums() {
  const api = useTvApi();
  return useQuery({
    queryKey: ["music", "home", "albums"],
    queryFn: () =>
      api.listAlbums({
        artist_id: null,
        sort: "title",
        order: "asc",
        limit: SHELF_SIZE,
        offset: 0,
      }),
    staleTime: 0,
  });
}
