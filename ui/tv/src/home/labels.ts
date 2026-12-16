import type { EpisodeResume, MovieView } from "@om/shared";
import { spokenPosition } from "../series/labels";

/** Share watched, 0 to 1; `undefined` when the duration is unknown and no bar can be drawn. */
export function resumeProgress(resume: EpisodeResume | null): number | undefined {
  if (!resume || !resume.duration_ms) return undefined;
  return Math.min(1, resume.position_ms / resume.duration_ms);
}

/** « 1 h 12 restantes », or where it stopped when the duration is unknown. */
export function resumeLeftText(resume: EpisodeResume): string {
  if (!resume.duration_ms) return `Reprise à ${spokenPosition(resume.position_ms)}`;
  const left = Math.max(0, resume.duration_ms - resume.position_ms);
  return `${spokenPosition(left)} restantes`;
}

/** « 2022 · 1 h 12 restantes »: what the billboard says under the title. */
export function billboardMeta(movie: MovieView): string {
  const parts: string[] = [];
  if (movie.year !== null) parts.push(String(movie.year));
  if (movie.resume) parts.push(resumeLeftText(movie.resume));
  return parts.join(" · ");
}

export const HOME_TITLE = "Accueil";
export const RESUME_SHELF = "Reprendre";
export const RECENT_MOVIES_SHELF = "Films ajoutés";
export const RECENT_SERIES_SHELF = "Séries ajoutées";
export const ALBUMS_SHELF = "Albums";
export const EMPTY_LIBRARY_TITLE = "Votre médiathèque est vide";
export const EMPTY_LIBRARY_TEXT =
  "Ajoutez un dossier ou un partage réseau dans Sources : ses films, séries et albums apparaîtront ici après l'analyse.";
