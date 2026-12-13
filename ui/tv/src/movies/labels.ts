import type { MovieFilter, MovieQuery } from "@om/shared";

type Ordering = Pick<MovieQuery, "sort" | "order">;

/** The sorts the grid cycles through, each with the direction that makes sense for it. */
export const SORTS: readonly { label: string; spoken: string; query: Ordering }[] = [
  {
    label: "Titre (A à Z)",
    spoken: "titre, de A à Z",
    query: { sort: "title", order: "asc" },
  },
  {
    label: "Année (récents d'abord)",
    spoken: "année, des plus récents aux plus anciens",
    query: { sort: "year", order: "desc" },
  },
  {
    label: "Ajout (récents d'abord)",
    spoken: "date d'ajout, des plus récents aux plus anciens",
    query: { sort: "added", order: "desc" },
  },
];

export const FILTERS: readonly { value: MovieFilter; label: string }[] = [
  { value: "all", label: "Tous" },
  { value: "needs_review", label: "À vérifier" },
];

export const NEEDS_REVIEW_BADGE = "À vérifier";

export function countText(total: number, filter: MovieFilter): string {
  const films = `${total} ${total > 1 ? "films" : "film"}`;
  return filter === "needs_review" ? `${films} à vérifier` : films;
}
