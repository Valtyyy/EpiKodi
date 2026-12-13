import type { EpisodeView, SeasonView, SeriesSort, SeriesView, SortOrder } from "@om/shared";

export const SERIES_SORTS: readonly {
  label: string;
  spoken: string;
  query: { sort: SeriesSort; order: SortOrder };
}[] = [
  { label: "Titre (A à Z)", spoken: "titre, de A à Z", query: { sort: "title", order: "asc" } },
  {
    label: "Ajout (récents d'abord)",
    spoken: "date d'ajout, des plus récents aux plus anciens",
    query: { sort: "added", order: "desc" },
  },
];

export const NEEDS_REVIEW_BADGE = "À vérifier";

const plural = (n: number, one: string, many: string) => `${n} ${n > 1 ? many : one}`;

export function seriesCountText(total: number): string {
  return plural(total, "série", "séries");
}

export function episodeCountText(n: number): string {
  return plural(n, "épisode", "épisodes");
}

/** « 2004 · 3 saisons · 4 à voir »: the unwatched count only says something once started. */
export function seriesSubtitle(series: SeriesView): string {
  const parts: string[] = [];
  if (series.year !== null) parts.push(String(series.year));
  parts.push(plural(series.season_count, "saison", "saisons"));
  if (series.unwatched_count > 0 && series.unwatched_count < series.episode_count) {
    parts.push(`${series.unwatched_count} à voir`);
  }
  return parts.join(" · ");
}

export function seasonLabel(season: SeasonView): string {
  if (season.number === 0) return "Épisodes spéciaux";
  return season.title && season.title.trim() !== "" ? season.title : `Saison ${season.number}`;
}

/** « 45 s », « 12 min », « 1 h 05 »: how far a resume point is, short enough to speak. */
export function spokenPosition(ms: number): string {
  const seconds = Math.floor(ms / 1000);
  if (seconds < 60) return `${seconds} s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes} min`;
  return `${Math.floor(minutes / 60)} h ${String(minutes % 60).padStart(2, "0")}`;
}

/** Progress of a started, unfinished episode as 0..1; `null` when no bar can be drawn. */
export function progressRatio(episode: EpisodeView): number | null {
  const { resume } = episode;
  if (episode.watched || !resume || !resume.duration_ms || resume.position_ms <= 0) return null;
  return Math.min(1, resume.position_ms / resume.duration_ms);
}

/** The resume phrase, shown and spoken; `null` for an episode not started or already seen. */
export function resumeText(episode: EpisodeView): string | null {
  if (episode.watched || !episode.resume || episode.resume.position_ms <= 0) return null;
  return `Reprise à ${spokenPosition(episode.resume.position_ms)}`;
}

/** « Épisode 3, Titre, vu, reprise à 12 min, à vérifier »: one string, read in one go. */
export function episodeName(episode: EpisodeView): string {
  const parts = [`Épisode ${episode.number}`, episode.title];
  if (episode.watched) parts.push("vu");
  const resume = resumeText(episode);
  if (resume) parts.push(resume.toLowerCase());
  if (episode.needs_review) parts.push(NEEDS_REVIEW_BADGE.toLowerCase());
  return parts.join(", ");
}
