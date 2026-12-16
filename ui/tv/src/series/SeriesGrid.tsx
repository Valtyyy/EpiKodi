import { useEffect, useRef } from "react";
import { artworkUrl, formatError, useRovingGrid, type SeriesView } from "@om/shared";
import { flattenSeries, useSeries } from "../api/series";
import { Button, Card, List, pageClass, pageTitleClass, useAnnounce } from "../components";
import { NEEDS_REVIEW_BADGE, SERIES_SORTS, seriesCountText, seriesSubtitle } from "./labels";

/** Cards per row: the `grid-cols-5` of the list and the arrow navigation must agree on it. */
const COLUMNS = 5;
/** The next page is requested when focus gets this close to the end of what is loaded. */
const PREFETCH_CARDS = 2 * COLUMNS;

export interface SeriesGridProps {
  onSelect: (series: SeriesView) => void;
  /** The series the viewer comes back from: its card takes focus again on mount. */
  restoreId?: string;
  /** Index in `SERIES_SORTS`. Owned by the parent: the grid is remounted on the way back. */
  sortIndex: number;
  onSortChange: (index: number) => void;
}

/** Poster grid of the series, read from the database only (C6). Same shape as the movies'. */
export function SeriesGrid({ onSelect, restoreId, sortIndex, onSortChange }: SeriesGridProps) {
  const announce = useAnnounce();
  const sort = SERIES_SORTS[sortIndex];
  const series = useSeries(sort.query);

  const list = flattenSeries(series.data?.pages);
  const total = series.data?.pages[series.data.pages.length - 1].total ?? 0;
  // Only a first load that failed is fatal: a failed refetch keeps the grid on screen.
  const failure = series.data ? null : series.error;
  const restoreIndex = restoreId === undefined ? -1 : list.findIndex((s) => s.id === restoreId);
  // Row 0 holds the sort button; row 1 the retry button on a failed load, or else the first
  // row of cards (the two never coexist).
  const rowLengths = [1];
  if (failure) rowLengths.push(1);
  for (let i = 0; i < list.length; i += COLUMNS)
    rowLengths.push(Math.min(COLUMNS, list.length - i));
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
  const settled = series.data !== undefined && !series.isPlaceholderData;

  const restored = useRef(false);
  const restoreCard = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (restored.current || restoreId === undefined) return;
    if (restoreIndex >= 0) {
      restored.current = true;
      // The card itself rather than `focusActive`: when the cache was collected while the
      // series was open, the list arrives after mount and `initial` was not applied.
      restoreCard.current?.focus();
    } else if (settled) {
      // Gone from the library, or not on a loaded page: the sort button rather than nowhere,
      // as the back button that had focus is unmounted.
      restored.current = true;
      grid.focusActive();
    }
  }, [restoreId, restoreIndex, settled, grid]);
  useEffect(() => {
    if (pending.current === null) return;
    if (settled) announce(`${pending.current}, ${seriesCountText(total)}`);
    if (settled || failure) pending.current = null;
  }, [settled, failure, total, announce, sortIndex]);

  function nextSort() {
    const next = (sortIndex + 1) % SERIES_SORTS.length;
    onSortChange(next);
    pending.current = `Tri : ${SERIES_SORTS[next].spoken}`;
  }

  function onCardFocus(index: number) {
    if (index >= list.length - PREFETCH_CARDS && series.hasNextPage && !series.isFetchingNextPage) {
      void series.fetchNextPage();
    }
  }

  return (
    <main className={pageClass}>
      <h1 className={pageTitleClass}>Séries</h1>
      <div className="flex flex-wrap items-center gap-3">
        <Button onClick={nextSort} {...grid.getItemProps(0, 0)}>
          Tri : {sort.label}
        </Button>
        {settled && <p className="text-tv-md text-content-muted">{seriesCountText(total)}</p>}
      </div>

      {failure && (
        <div className="flex flex-col items-start gap-3">
          <p role="alert" className="text-tv-md text-danger">
            {formatError(failure)}
          </p>
          <Button onClick={() => void series.refetch()} {...grid.getItemProps(1, 0)}>
            Réessayer
          </Button>
        </div>
      )}
      {series.isPending && (
        <p role="status" className="text-tv-md text-content-muted">
          Chargement…
        </p>
      )}
      {series.data && list.length === 0 && (
        <p className="text-tv-md text-content-muted">
          Aucune série pour le moment. Ajoutez une source dans l'onglet Sources, puis lancez son
          analyse.
        </p>
      )}
      {list.length > 0 && (
        <div aria-busy={series.isPlaceholderData}>
          <List
            label="Séries"
            items={list}
            getKey={(s) => s.id}
            empty=""
            className="-mx-3 grid grid-cols-5 gap-y-10 [&>li]:px-3 [&>li]:pt-5"
            renderItem={(show, i) => {
              const item = grid.getItemProps(1 + Math.floor(i / COLUMNS), i % COLUMNS);
              return (
                <Card
                  fluid
                  ledge
                  title={show.title}
                  subtitle={seriesSubtitle(show)}
                  imageSrc={show.poster === null ? undefined : artworkUrl(show.poster)}
                  badge={show.needs_review ? NEEDS_REVIEW_BADGE : undefined}
                  onClick={() => onSelect(show)}
                  {...item}
                  ref={(el: HTMLElement | null) => {
                    item.ref(el);
                    if (show.id === restoreId) restoreCard.current = el;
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
      {series.isFetchingNextPage && (
        <p role="status" className="text-tv-md text-content-muted">
          Chargement de la suite…
        </p>
      )}
      {series.isFetchNextPageError && series.error && (
        <p role="alert" className="text-tv-md text-danger">
          La suite n'a pas pu être chargée : {formatError(series.error)}
        </p>
      )}
    </main>
  );
}
