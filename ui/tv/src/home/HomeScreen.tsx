import { useEffect, useRef } from "react";
import {
  artworkUrl,
  formatError,
  useRovingGrid,
  type AlbumView,
  type GridItemProps,
  type MovieView,
  type SeriesView,
} from "@om/shared";
import { useHomeAlbums, useRecentMovies, useRecentSeries, useResumeMovies } from "../api/home";
import {
  Button,
  Card,
  GUTTER,
  PlayIcon,
  Shelf,
  ghostClass,
  initialOf,
  pageTitleClass,
  primaryClass,
} from "../components";
import { COMPILATION_ARTIST } from "../music/labels";
import { NEEDS_REVIEW_BADGE, seriesSubtitle } from "../series/labels";
import {
  ALBUMS_SHELF,
  EMPTY_LIBRARY_TEXT,
  EMPTY_LIBRARY_TITLE,
  HOME_TITLE,
  RECENT_MOVIES_SHELF,
  RECENT_SERIES_SHELF,
  RESUME_SHELF,
  billboardMeta,
  resumeLeftText,
  resumeProgress,
} from "./labels";

export interface HomeScreenProps {
  /** OK on a movie or on the billboard's play button. `App` plays it, from its resume point. */
  onPlay?: (movieId: string) => void;
  onOpenSeries?: (seriesId: string) => void;
  onOpenAlbum?: (albumId: string) => void;
  /** The billboard's « Tous les films » and the empty library's « Ajouter une source ». */
  onBrowse?: (tab: "movies" | "sources") => void;
}

type ShelfRow =
  | { kind: "resume"; items: MovieView[] }
  | { kind: "movies"; items: MovieView[] }
  | { kind: "series"; items: SeriesView[] }
  | { kind: "albums"; items: AlbumView[] };

/**
 * The work the billboard puts forward: the last one left off, else the latest addition that
 * has a backdrop to show, else the latest addition.
 */
function featured(resume: MovieView[], recent: MovieView[]): MovieView | undefined {
  return resume[0] ?? recent.find((m) => m.backdrop !== null) ?? recent[0];
}

/**
 * Home: one work on the billboard, then the shelves (« Reprendre », latest films, latest
 * series, albums). Everything comes from the database (C6). Each shelf is a row of the
 * roving grid; a shelf with nothing on it is left out, so arrows never land on an empty row.
 */
export function HomeScreen({ onPlay, onOpenSeries, onOpenAlbum, onBrowse }: HomeScreenProps) {
  const resume = useResumeMovies();
  const recent = useRecentMovies();
  const series = useRecentSeries();
  const albums = useHomeAlbums();
  const queries = [resume, recent, series, albums];

  const shelves: ShelfRow[] = [
    { kind: "resume" as const, items: resume.data?.items ?? [] },
    { kind: "movies" as const, items: recent.data?.items ?? [] },
    { kind: "series" as const, items: series.data?.items ?? [] },
    { kind: "albums" as const, items: albums.data?.items ?? [] },
  ].filter((s) => s.items.length > 0);

  const hero = featured(resume.data?.items ?? [], recent.data?.items ?? []);
  const loading = queries.some((q) => q.isPending);
  // Only a first load that failed is fatal for a shelf: a failed refetch keeps it.
  const failure = queries.find((q) => q.error && !q.data)?.error ?? null;
  const empty = !loading && !failure && shelves.length === 0;

  // Row 0: the billboard's two buttons, or the empty library's or the failure's one.
  const firstRow = hero ? 2 : empty || failure ? 1 : 0;
  const rowLengths = [...(firstRow > 0 ? [firstRow] : []), ...shelves.map((s) => s.items.length)];
  const grid = useRovingGrid({ rowLengths });
  const shelfRow = (i: number) => i + (firstRow > 0 ? 1 : 0);

  return (
    <main aria-labelledby="home-title" className="flex flex-col gap-4 pt-4 pb-16">
      <h1 id="home-title" className="sr-only">
        {HOME_TITLE}
      </h1>

      {loading && !hero && (
        <p role="status" className={`${GUTTER} text-tv-md text-content-muted`}>
          Chargement…
        </p>
      )}

      {failure && (
        <div className={`${GUTTER} flex flex-col items-start gap-4`}>
          <p role="alert" className="text-tv-md text-danger">
            {formatError(failure)}
          </p>
          <Button
            onClick={() => queries.forEach((q) => void q.refetch())}
            {...grid.getItemProps(0, 0)}
          >
            Réessayer
          </Button>
        </div>
      )}

      {empty && (
        <section className={`${GUTTER} flex max-w-4xl flex-col items-start gap-5`}>
          <h2 className={pageTitleClass}>{EMPTY_LIBRARY_TITLE}</h2>
          <p className="text-tv-md text-content-muted">{EMPTY_LIBRARY_TEXT}</p>
          <Button
            className={primaryClass}
            onClick={() => onBrowse?.("sources")}
            {...grid.getItemProps(0, 0)}
          >
            Ajouter une source
          </Button>
        </section>
      )}

      {hero && !failure && (
        <Billboard
          movie={hero}
          playProps={grid.getItemProps(0, 0)}
          browseProps={grid.getItemProps(0, 1)}
          onPlay={() => onPlay?.(hero.id)}
          onBrowse={() => onBrowse?.("movies")}
        />
      )}

      {shelves.map((shelf, i) => {
        const row = shelfRow(i);
        switch (shelf.kind) {
          case "resume":
            return (
              <Shelf
                key="resume"
                shape="wide"
                title={RESUME_SHELF}
                detail={`${shelf.items.length} en cours`}
              >
                {shelf.items.map((movie, col) => (
                  <li key={movie.id}>
                    <Card
                      shape="wide"
                      title={movie.title}
                      subtitle={movie.resume ? resumeLeftText(movie.resume) : undefined}
                      imageSrc={
                        movie.backdrop
                          ? artworkUrl(movie.backdrop)
                          : movie.poster
                            ? artworkUrl(movie.poster)
                            : undefined
                      }
                      progress={resumeProgress(movie.resume)}
                      onClick={() => onPlay?.(movie.id)}
                      {...grid.getItemProps(row, col)}
                    />
                  </li>
                ))}
              </Shelf>
            );
          case "movies":
            return (
              <Shelf key="movies" title={RECENT_MOVIES_SHELF}>
                {shelf.items.map((movie, col) => (
                  <li key={movie.id}>
                    <Card
                      title={movie.title}
                      subtitle={movie.year === null ? undefined : String(movie.year)}
                      imageSrc={movie.poster ? artworkUrl(movie.poster) : undefined}
                      badge={movie.needs_review ? NEEDS_REVIEW_BADGE : undefined}
                      onClick={() => onPlay?.(movie.id)}
                      {...grid.getItemProps(row, col)}
                    />
                  </li>
                ))}
              </Shelf>
            );
          case "series":
            return (
              <Shelf key="series" title={RECENT_SERIES_SHELF}>
                {shelf.items.map((s, col) => (
                  <li key={s.id}>
                    <Card
                      title={s.title}
                      subtitle={seriesSubtitle(s)}
                      imageSrc={s.poster ? artworkUrl(s.poster) : undefined}
                      badge={s.needs_review ? NEEDS_REVIEW_BADGE : undefined}
                      onClick={() => onOpenSeries?.(s.id)}
                      {...grid.getItemProps(row, col)}
                    />
                  </li>
                ))}
              </Shelf>
            );
          case "albums":
            return (
              <Shelf key="albums" shape="square" title={ALBUMS_SHELF}>
                {shelf.items.map((album, col) => (
                  <li key={album.id}>
                    <Card
                      shape="square"
                      title={album.title}
                      subtitle={album.artist_name ?? COMPILATION_ARTIST}
                      imageSrc={album.cover ? artworkUrl(album.cover) : undefined}
                      onClick={() => onOpenAlbum?.(album.id)}
                      {...grid.getItemProps(row, col)}
                    />
                  </li>
                ))}
              </Shelf>
            );
        }
      })}
    </main>
  );
}

interface BillboardProps {
  movie: MovieView;
  playProps: GridItemProps;
  browseProps: GridItemProps;
  onPlay: () => void;
  onBrowse: () => void;
}

/**
 * The work pulled off the shelf and turned to face the room: its poster in front, its
 * backdrop behind, the one action that matters in the accent color.
 */
function Billboard({ movie, playProps, browseProps, onPlay, onBrowse }: BillboardProps) {
  const meta = billboardMeta(movie);
  const started = movie.resume !== null;
  const root = useRef<HTMLElement>(null);

  // At start-up nothing has focus, and the remote's first press would do nothing: the play
  // button takes it, so OK plays at once. Never taken from a control the viewer is on.
  useEffect(() => {
    const active = document.activeElement;
    if (active === null || active === document.body) {
      root.current?.querySelector<HTMLElement>("[data-play]")?.focus();
    }
  }, []);

  return (
    <section
      ref={root}
      aria-labelledby="billboard-title"
      className="relative mx-12 flex min-h-[21rem] overflow-hidden rounded-panel bg-surface-raised"
    >
      {movie.backdrop && (
        <img
          src={artworkUrl(movie.backdrop)}
          alt=""
          decoding="async"
          className="absolute inset-y-0 right-0 h-full w-3/4 object-cover"
        />
      )}
      {/* Keeps the text readable over any backdrop: the panel color fades into the image. */}
      <div
        aria-hidden="true"
        className="absolute inset-0 bg-linear-to-r from-surface-raised from-35% via-surface-raised/85 via-55% to-transparent"
      />
      <div className="relative flex items-center gap-10 p-8">
        <div className="aspect-2/3 h-[17rem] shrink-0 overflow-hidden rounded-card bg-surface shadow-[0_24px_40px_-16px_rgb(0_0_0/0.7)]">
          {movie.poster ? (
            <img
              src={artworkUrl(movie.poster)}
              alt=""
              decoding="async"
              className="size-full object-cover"
            />
          ) : (
            <span
              aria-hidden="true"
              data-initial={initialOf(movie.title)}
              className="flex size-full items-center justify-center text-[6rem] font-extrabold text-content/25 before:content-[attr(data-initial)]"
            />
          )}
        </div>
        <div className="flex max-w-[44rem] flex-col items-start gap-3">
          <h2
            id="billboard-title"
            className="line-clamp-1 text-tv-display leading-[1.02] font-extrabold tracking-[-0.025em] text-balance"
          >
            {movie.title}
          </h2>
          {meta && <p className="text-tv-md font-semibold text-content-muted">{meta}</p>}
          {movie.overview && (
            <p className="line-clamp-2 max-w-[40ch] text-tv-md leading-snug text-content/90">
              {movie.overview}
            </p>
          )}
          <div className="mt-3 flex flex-wrap gap-4">
            <Button className={primaryClass} onClick={onPlay} data-play="" {...playProps}>
              <PlayIcon />
              {started ? "Reprendre" : "Lecture"}
            </Button>
            <Button className={ghostClass} onClick={onBrowse} {...browseProps}>
              Tous les films
            </Button>
          </div>
        </div>
      </div>
    </section>
  );
}
