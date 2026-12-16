export type CardShape = "poster" | "square" | "wide";

/**
 * Height of a non-fluid card's artwork, in rem (its `w-*` width times its ratio, at the
 * 0.375 rem spacing unit): a shelf draws its ledge exactly under the works.
 */
export const ART_HEIGHT_REM: Record<CardShape, number> = {
  poster: 40 * 0.375 * 1.5,
  square: 48 * 0.375,
  wide: (64 * 0.375 * 9) / 16,
};

/** First letter of a title, skipping a leading article (« Le », « L' », « The »…). */
export function initialOf(title: string): string {
  const bare = title.trim().replace(/^(l'|le |la |les |the |a |an |un |une )/i, "");
  return (bare[0] ?? title.trim()[0] ?? "").toUpperCase();
}
