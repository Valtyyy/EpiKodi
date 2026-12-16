import { useEffect, useRef, useState } from "react";
import { artworkUrl, formatError, useRovingGrid, type MovieView } from "@om/shared";
import { flattenMovies, useMovies } from "../api/movies";
import { Button, Card, List, pageClass, pageTitleClass, useAnnounce } from "../components";
import { FILTERS, NEEDS_REVIEW_BADGE, SORTS, countText } from "./labels";

/** Cards per row: the `grid-cols-5` of the list and the arrow navigation must agree on it. */
const COLUMNS = 5;
/** The next page is requested when focus gets this close to the end of what is loaded. */
const PREFETCH_CARDS = 2 * COLUMNS;

export interface MoviesScreenProps {
  /** OK on a card. `App` plays it; the detail screen (#71) plugs in here. */
  onSelect?: (movie: MovieView) => void;
}

/**
 * Poster grid of the library's movies, read from the database only (C6). Sort and filter
 * are two buttons that cycle on OK; pages load as focus nears the end of the list, so a
 * library of a thousand films never renders more than what was walked through.
 */
export function MoviesScreen({ onSelect }: MoviesScreenProps) {
  const announce = useAnnounce();
  const [sortIndex, setSortIndex] = useState(0);
  const [filterIndex, setFilterIndex] = useState(0);
  const sort = SORTS[sortIndex];
  const filter = FILTERS[filterIndex];
  const movies = useMovies({ ...sort.query, filter: filter.value });

  const list = flattenMovies(movies.data?.pages);
  const total = movies.data?.pages[movies.data.pages.length - 1].total ?? 0;
  // Only a first load that failed is fatal: a failed refetch keeps the grid on screen.
  const failure = movies.data ? null : movies.error;
  // Row 0 holds the two controls; row 1 the retry button on a failed load, or else the
  // first row of cards (the two never coexist).
  const rowLengths = [2];
  if (failure) rowLengths.push(1);
  for (let i = 0; i < list.length; i += COLUMNS)
    rowLengths.push(Math.min(COLUMNS, list.length - i));
  const grid = useRovingGrid({ rowLengths });

  // The count of a new listing is only known once it arrives: announced then, not on press.
  // `sortIndex` and `filterIndex` re-run the effect when the listing comes from the cache:
  // `settled` and `total` then never change, and the press would go unannounced.
  const pending = useRef<string | null>(null);
  const settled = movies.data !== undefined && !movies.isPlaceholderData;
  useEffect(() => {
    if (pending.current === null) return;
    if (settled) announce(`${pending.current}, ${countText(total, filter.value)}`);
    if (settled || failure) pending.current = null;
  }, [settled, failure, total, filter.value, announce, sortIndex, filterIndex]);

  function nextSort() {
    const next = (sortIndex + 1) % SORTS.length;
    setSortIndex(next);
    pending.current = `Tri : ${SORTS[next].spoken}`;
  }

  function nextFilter() {
    const next = (filterIndex + 1) % FILTERS.length;
    setFilterIndex(next);
    pending.current = `Affichage : ${FILTERS[next].label}`;
  }

  function onCardFocus(index: number) {
    if (index >= list.length - PREFETCH_CARDS && movies.hasNextPage && !movies.isFetchingNextPage) {
      void movies.fetchNextPage();
    }
  }

  return (
    <main className={pageClass}>
      <h1 className={pageTitleClass}>Films</h1>
      <div className="flex flex-wrap items-center gap-3">
        <Button onClick={nextSort} {...grid.getItemProps(0, 0)}>
          Tri : {sort.label}
        </Button>
        <Button onClick={nextFilter} {...grid.getItemProps(0, 1)}>
          Afficher : {filter.label}
        </Button>
        {settled && (
          <p className="text-tv-md text-content-muted">{countText(total, filter.value)}</p>
        )}
      </div>

      {failure && (
        <div className="flex flex-col items-start gap-3">
          <p role="alert" className="text-tv-md text-danger">
            {formatError(failure)}
          </p>
          <Button onClick={() => void movies.refetch()} {...grid.getItemProps(1, 0)}>
            Réessayer
          </Button>
        </div>
      )}
      {movies.isPending && (
        <p role="status" className="text-tv-md text-content-muted">
          Chargement…
        </p>
      )}
      {movies.data && list.length === 0 && (
        <p className="text-tv-md text-content-muted">
          {filter.value === "all"
            ? "Aucun film pour le moment. Ajoutez une source dans l'onglet Sources, puis lancez son analyse."
            : "Aucun film à vérifier."}
        </p>
      )}
      {list.length > 0 && (
        <div aria-busy={movies.isPlaceholderData}>
          <List
            label="Films"
            items={list}
            getKey={(m) => m.id}
            empty=""
            className="-mx-3 grid grid-cols-5 gap-y-10 [&>li]:px-3 [&>li]:pt-5"
            renderItem={(movie, i) => {
              const item = grid.getItemProps(1 + Math.floor(i / COLUMNS), i % COLUMNS);
              return (
                <Card
                  fluid
                  ledge
                  title={movie.title}
                  subtitle={movie.year === null ? undefined : String(movie.year)}
                  imageSrc={movie.poster === null ? undefined : artworkUrl(movie.poster)}
                  badge={movie.needs_review ? NEEDS_REVIEW_BADGE : undefined}
                  onClick={() => onSelect?.(movie)}
                  {...item}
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
      {movies.isFetchingNextPage && (
        <p role="status" className="text-tv-md text-content-muted">
          Chargement de la suite…
        </p>
      )}
      {movies.isFetchNextPageError && movies.error && (
        <p role="alert" className="text-tv-md text-danger">
          La suite n'a pas pu être chargée : {formatError(movies.error)}
        </p>
      )}
    </main>
  );
}
