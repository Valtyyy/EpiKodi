import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import {
  artworkUrl,
  formatError,
  useRovingGrid,
  type EpisodeView,
  type GridItemProps,
} from "@om/shared";
import { useEpisodes, useSeriesDetail } from "../api/series";
import {
  Button,
  CheckIcon,
  List,
  pageClass,
  pageTitleClass,
  rowClass,
  sectionTitleClass,
  toggleClass,
  useAnnounce,
} from "../components";
import {
  NEEDS_REVIEW_BADGE,
  episodeCountText,
  episodeName,
  progressRatio,
  resumeText,
  seasonLabel,
} from "./labels";

export interface SeriesDetailProps {
  seriesId: string;
  onBack: () => void;
  onPlay?: (mediaItemId: string) => void;
}

const episodeAttr = "data-episode-id";

function EpisodeRow({
  episode,
  onPlay,
  ...rest
}: { episode: EpisodeView; onPlay: () => void } & GridItemProps) {
  const ratio = progressRatio(episode);
  const resume = resumeText(episode);
  return (
    <Button
      className={`${rowClass} flex-col gap-3`}
      aria-label={episodeName(episode)}
      {...{ [episodeAttr]: episode.id }}
      onClick={onPlay}
      {...rest}
    >
      <span className="flex items-baseline gap-5" aria-hidden="true">
        <span className="w-12 text-tv-md font-semibold text-content-muted tabular-nums group-focus:text-surface">
          {episode.number}
        </span>
        <span className="flex-1 text-tv-md font-semibold">{episode.title}</span>
        {episode.watched && (
          <span className="flex items-center gap-2 text-tv-sm text-content-muted group-focus:text-surface">
            <CheckIcon />
            Vu
          </span>
        )}
        {resume && <span className="text-tv-sm">{resume}</span>}
        {episode.needs_review && (
          <span className="rounded-full bg-content px-3 py-0.5 text-tv-sm font-semibold text-surface group-focus:bg-surface group-focus:text-content">
            {NEEDS_REVIEW_BADGE}
          </span>
        )}
      </span>
      {episode.overview && (
        <span
          aria-hidden="true"
          className="line-clamp-2 pl-17 text-tv-sm text-content-muted group-focus:text-surface"
        >
          {episode.overview}
        </span>
      )}
      {ratio !== null && (
        <span
          aria-hidden="true"
          className="ml-17 block h-2 overflow-hidden rounded-full bg-surface"
        >
          <span
            data-testid="episode-progress"
            className="block h-full rounded-full bg-accent"
            style={{ width: `${Math.round(ratio * 100)}%` }}
          />
        </span>
      )}
    </Button>
  );
}

/**
 * One series: a season selector, then the episodes of the selected season. Focus starts on
 * the episode to resume (the one left off, else the first unwatched) so that OK plays on.
 * Back (Escape, or `back` from the remote) leaves, as does the first button.
 */
export function SeriesDetail({ seriesId, onBack, onPlay }: SeriesDetailProps) {
  const announce = useAnnounce();
  const detail = useSeriesDetail(seriesId);
  const [chosen, setChosen] = useState<string | null>(null);
  const seasons = detail.data?.seasons ?? [];
  const seasonId =
    chosen && seasons.some((s) => s.id === chosen)
      ? chosen
      : (detail.data?.next_episode?.season_id ?? seasons[0]?.id);
  const season = seasons.find((s) => s.id === seasonId);
  const episodes = useEpisodes(seasonId);
  const list = episodes.data ?? [];
  const failure = detail.data ? null : detail.error;
  const episodesFailure = detail.data && !episodes.data ? episodes.error : null;

  // Row 0: back, then one button per season. Then a retry row on failure, or one row per
  // episode.
  const rowLengths = [1 + seasons.length];
  if (failure || episodesFailure) rowLengths.push(1);
  else for (let i = 0; i < list.length; i++) rowLengths.push(1);
  const grid = useRovingGrid({ rowLengths });
  const root = useRef<HTMLElement>(null);
  const back = grid.getItemProps(0, 0);

  // Back is focused at once so that Escape and OK work while the series loads.
  useEffect(() => {
    root.current?.querySelector<HTMLElement>("[data-back]")?.focus();
  }, []);

  const placed = useRef(false);
  useEffect(() => {
    // Cached data from an earlier visit is shown at once but refetched (staleTime 0): placing
    // focus on it could pick a season the fresh answer then swaps out, unmounting the focused
    // row. Wait for both answers to settle.
    if (placed.current || !detail.data || !episodes.data) return;
    if (detail.isFetching || episodes.isFetching) return;
    placed.current = true;
    // Only when the viewer has not moved on meanwhile.
    const active = document.activeElement;
    if (active && active !== document.body && !active.hasAttribute("data-back")) return;
    const next = detail.data.next_episode?.media_item_id;
    const target = episodes.data.find((e) => e.id === next) ?? episodes.data[0];
    if (!target) return;
    root.current
      ?.querySelector<HTMLElement>(`[${episodeAttr}="${CSS.escape(target.id)}"]`)
      ?.focus();
  }, [detail.data, episodes.data, detail.isFetching, episodes.isFetching]);

  function onKeyDown(e: KeyboardEvent<HTMLElement>) {
    if (e.defaultPrevented || e.key !== "Escape") return;
    e.preventDefault();
    onBack();
  }

  function chooseSeason(id: string) {
    const picked = seasons.find((s) => s.id === id);
    if (!picked || id === seasonId) return;
    setChosen(id);
    announce(`${seasonLabel(picked)}, ${episodeCountText(picked.episode_count)}`);
  }

  const data = detail.data;
  return (
    <main ref={root} onKeyDown={onKeyDown} className={pageClass}>
      <div className="flex items-center gap-3">
        <Button onClick={onBack} data-back="" {...back}>
          Retour aux séries
        </Button>
      </div>

      {failure && (
        <div className="flex flex-col items-start gap-3">
          <p role="alert" className="text-tv-md text-danger">
            {formatError(failure)}
          </p>
          <Button onClick={() => void detail.refetch()} {...grid.getItemProps(1, 0)}>
            Réessayer
          </Button>
        </div>
      )}
      {detail.isPending && (
        <p role="status" className="text-tv-md text-content-muted">
          Chargement…
        </p>
      )}

      {data && (
        <>
          <header className="relative flex min-h-[22rem] overflow-hidden rounded-panel bg-surface-raised">
            {data.backdrop !== null && (
              <img
                src={artworkUrl(data.backdrop)}
                alt=""
                className="absolute inset-y-0 right-0 h-full w-3/4 object-cover"
              />
            )}
            {/* Keeps the text readable over any backdrop. */}
            <div
              aria-hidden="true"
              className="absolute inset-0 bg-linear-to-r from-surface-raised from-35% via-surface-raised/85 via-55% to-transparent"
            />
            <div className="relative flex items-center gap-10 p-10">
              {data.poster !== null && (
                <img
                  src={artworkUrl(data.poster)}
                  alt=""
                  className="aspect-2/3 w-52 shrink-0 rounded-card object-cover shadow-[0_24px_40px_-16px_rgb(0_0_0/0.7)]"
                />
              )}
              <div className="flex max-w-[44rem] flex-col gap-3">
                <h1 className={`${pageTitleClass} text-balance`}>{data.title}</h1>
                {data.year !== null && (
                  <p className="text-tv-md font-semibold text-content-muted">{data.year}</p>
                )}
                {data.overview && (
                  <p className="line-clamp-4 max-w-[48ch] text-tv-md leading-snug">
                    {data.overview}
                  </p>
                )}
              </div>
            </div>
          </header>

          {/* One season needs no chooser: the heading below already names it. */}
          {seasons.length > 1 && (
            <div role="group" aria-label="Saisons" className="flex flex-wrap gap-3">
              {seasons.map((s, i) => (
                <Button
                  key={s.id}
                  aria-pressed={s.id === seasonId}
                  className={toggleClass}
                  onClick={() => chooseSeason(s.id)}
                  {...grid.getItemProps(0, 1 + i)}
                >
                  {seasonLabel(s)}
                </Button>
              ))}
            </div>
          )}

          {seasons.length === 0 && (
            <p className="text-tv-md text-content-muted">Aucun épisode pour cette série.</p>
          )}
          {season && (
            <h2 className={sectionTitleClass}>
              {seasonLabel(season)}
              <span className="ml-4 text-tv-sm font-medium text-content-muted">
                {episodeCountText(season.episode_count)}
              </span>
            </h2>
          )}
          {episodes.isPending && seasonId !== undefined && (
            <p role="status" className="text-tv-md text-content-muted">
              Chargement des épisodes…
            </p>
          )}
          {episodesFailure && (
            <div className="flex flex-col items-start gap-3">
              <p role="alert" className="text-tv-md text-danger">
                {formatError(episodesFailure)}
              </p>
              <Button onClick={() => void episodes.refetch()} {...grid.getItemProps(1, 0)}>
                Réessayer
              </Button>
            </div>
          )}
          {episodes.data && (
            <List
              label={season ? `Épisodes, ${seasonLabel(season)}` : "Épisodes"}
              items={list}
              getKey={(e) => e.id}
              empty="Aucun épisode dans cette saison."
              className="flex max-w-6xl flex-col gap-3"
              renderItem={(episode, i) => (
                <EpisodeRow
                  episode={episode}
                  onPlay={() => onPlay?.(episode.id)}
                  {...grid.getItemProps(1 + i, 0)}
                />
              )}
            />
          )}
        </>
      )}
    </main>
  );
}
