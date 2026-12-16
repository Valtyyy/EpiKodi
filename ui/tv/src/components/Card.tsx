import { Button, type ButtonProps } from "./Button";
import { initialOf, type CardShape } from "./cardShape";

const SHAPE: Record<CardShape, { ratio: string; width: string }> = {
  poster: { ratio: "aspect-2/3", width: "w-40" },
  square: { ratio: "aspect-square", width: "w-48" },
  wide: { ratio: "aspect-video", width: "w-64" },
};

/*
 * The focus cue sits on the artwork, not on the whole button: the work is pulled off the
 * shelf (lifted, ringed in paper, shadow cast on the ledge) and its caption brightens.
 * `focus:` rather than `focus-visible:`, as everywhere on the TV (see `focusRing`).
 */
const cardClass =
  "group relative flex shrink-0 flex-col gap-4 rounded-card text-left text-content " +
  "outline-none aria-disabled:opacity-70";
const artClass =
  "relative block w-full overflow-hidden rounded-card bg-surface-raised " +
  "transition-[transform,box-shadow] duration-300 ease-out-expo " +
  "group-hover:-translate-y-1 " +
  "group-focus:-translate-y-3 group-focus:outline-4 group-focus:outline-offset-4 " +
  "group-focus:outline-focus group-focus:shadow-[0_28px_32px_-18px_rgb(0_0_0/0.85)]";

export interface CardProps extends Omit<ButtonProps, "children" | "title"> {
  title: string;
  subtitle?: string;
  imageSrc?: string;
  /** Short flag over the image, such as « À vérifier ». It is part of the accessible name. */
  badge?: string;
  /** Fill the width of its container (a grid cell) instead of the shape's own width. */
  fluid?: boolean;
  /** Poster (2:3, the default), album cover (square) or still (16:9, « Reprendre »). */
  shape?: CardShape;
  /** Share already watched, 0 to 1: a bar along the bottom of the image. */
  progress?: number;
  /**
   * Stand the work on a ledge, in a grid cell: the band runs under the artwork and across
   * the cell's side padding, so neighbouring cells join into one shelf.
   */
  ledge?: boolean;
}

/**
 * A media tile. It is one button, so its accessible name is the visible text (title,
 * then subtitle, then badge) and the screen reader reads it in one go when focus lands on it.
 */
export function Card({
  title,
  subtitle,
  imageSrc,
  badge,
  fluid,
  shape = "poster",
  progress,
  ledge,
  ...rest
}: CardProps) {
  const { ratio, width } = SHAPE[shape];
  return (
    <Button className={`${cardClass} ${fluid ? "w-full" : width}`} {...rest}>
      <span className="relative block">
        {ledge && (
          <span
            aria-hidden="true"
            className="absolute inset-x-[-1.125rem] top-full h-3 bg-surface-raised"
          />
        )}
        <span className={`${artClass} ${ratio}`}>
          {/* Decorative: the title already names the media, alt text would be read twice. */}
          {imageSrc ? (
            <img
              src={imageSrc}
              alt=""
              // A library has hundreds of tiles: only those near the viewport are fetched.
              loading="lazy"
              decoding="async"
              className="absolute inset-0 size-full object-cover"
            />
          ) : (
            // No artwork yet (no TMDB key, not enriched): a quiet initial, since the caption
            // already names the work. Generated content, so it is neither text nor name.
            <span
              aria-hidden="true"
              data-initial={initialOf(title)}
              className="absolute inset-0 flex items-center justify-center text-tv-display font-extrabold text-content/25 before:content-[attr(data-initial)]"
            />
          )}
          {progress !== undefined && (
            <span
              aria-hidden="true"
              className="absolute inset-x-4 bottom-4 h-2 rounded-full bg-surface/70"
            >
              <span
                className="block h-full rounded-full bg-accent"
                style={{ width: `${Math.round(Math.min(Math.max(progress, 0), 1) * 100)}%` }}
              />
            </span>
          )}
        </span>
      </span>
      <span className={`flex flex-col gap-1 px-1 ${ledge ? "pt-3" : ""}`}>
        <span className="line-clamp-2 text-tv-sm leading-snug font-semibold text-content-muted group-focus:text-content">
          {title}
        </span>
        {/* Without this space the accessible name would read "Dune2021". */}
        {subtitle && " "}
        {subtitle && <span className="text-tv-sm text-content-muted">{subtitle}</span>}
      </span>
      {badge && " "}
      {/* Last in the DOM so the name reads title first, but drawn over the image corner. */}
      {badge && (
        <span className="absolute top-3 left-3 rounded-full bg-content px-3 py-1 text-tv-sm font-semibold text-surface transition-transform duration-300 ease-out-expo group-hover:-translate-y-1 group-focus:-translate-y-3">
          {badge}
        </span>
      )}
    </Button>
  );
}
