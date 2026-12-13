import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import {
  artworkUrl,
  focusRing,
  formatError,
  useRovingGrid,
  type EpisodeView,
  type GridItemProps,
} from "@om/shared";
import { useEpisodes, useSeriesDetail } from "../api/series";
import { Button, List, controlClass, useAnnounce } from "../components";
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

const rowClass =
  "flex w-full flex-col gap-2 rounded-lg bg-surface-raised p-4 text-left text-content " +
  `${focusRing} focus:bg-accent focus:text-accent-content`;

function EpisodeRow({
  episode,
  onPlay,
  ...rest
}: { episode: EpisodeView; onPlay: () => void } & GridItemProps) {
  const ratio = progressRatio(episode);
  const resume = resumeText(episode);
  return (
    <Button
      className={rowClass}
      aria-label={episodeName(episode)}
      {...{ [episodeAttr]: episode.id }}
      onClick={onPlay}
      {...rest}
    >
      <span className="flex items-baseline gap-4" aria-hidden="true">
        <span className="w-12 text-tv-md tabular-nums">{episode.number}</span>
        <span className="flex-1 text-tv-md">{episode.title}</span>
        {episode.watched && <span className="text-tv-sm">✓ Vu</span>}
        {resume && <span className="text-tv-sm">{resume}</span>}
        {episode.needs_review && <span className="text-tv-sm">{NEEDS_REVIEW_BADGE}</span>}
      </span>
      {ratio !== null && (
        <span
          aria-hidden="true"
          className="block h-2 w-full overflow-hidden rounded-full bg-surface"
        >
          <span
            data-testid="episode-progress"
            className="block h-full rounded-full bg-content"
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
    <main ref={root} onKeyDown={onKeyDown} className="mx-auto flex max-w-7xl flex-col gap-6 p-8">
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
          <header className="flex gap-6">
            {data.poster !== null && (
              <img
                src={artworkUrl(data.poster)}
                alt=""
                className="aspect-2/3 w-40 rounded-md object-cover"
              />
            )}
            <div className="flex flex-col gap-2">
              <h1 className="text-tv-xl">{data.title}</h1>
              {data.year !== null && <p className="text-tv-md text-content-muted">{data.year}</p>}
              {data.overview && <p className="text-tv-md">{data.overview}</p>}
            </div>
          </header>

          {seasons.length > 0 && (
            <div role="group" aria-label="Saisons" className="flex flex-wrap gap-3">
              {seasons.map((s, i) => (
                <Button
                  key={s.id}
                  aria-pressed={s.id === seasonId}
                  className={`${controlClass} aria-pressed:underline`}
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
            <h2 className="text-tv-lg">
              {seasonLabel(season)}
              <span className="ml-3 text-tv-md text-content-muted">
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
              className="flex flex-col gap-3"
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
