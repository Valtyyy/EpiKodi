import { focusRing } from "@om/shared";
import { Button, type ButtonProps } from "./Button";

const cardClass =
  "relative flex flex-col gap-3 rounded-lg bg-surface-raised p-3 text-left text-content " +
  `${focusRing} focus:bg-accent focus:text-accent-content ` +
  "aria-disabled:opacity-70";

export interface CardProps extends Omit<ButtonProps, "children" | "title"> {
  title: string;
  subtitle?: string;
  imageSrc?: string;
  /** Short flag over the image, such as « À vérifier ». It is part of the accessible name. */
  badge?: string;
  /** Fill the width of its container (a grid cell) instead of the fixed 16rem. */
  fluid?: boolean;
  /** Square image (an album cover) instead of a 2:3 poster. */
  square?: boolean;
}

/**
 * A media tile. It is one button, so its accessible name is the visible text (title,
 * then subtitle, then badge) and the screen reader reads it in one go when focus lands on it.
 */
export function Card({ title, subtitle, imageSrc, badge, fluid, square, ...rest }: CardProps) {
  const ratio = square ? "aspect-square" : "aspect-2/3";
  return (
    <Button className={`${cardClass} ${fluid ? "w-full" : "w-64"}`} {...rest}>
      {/* Decorative: the title already names the media, alt text would be read twice. */}
      {imageSrc ? (
        <img
          src={imageSrc}
          alt=""
          // A library has hundreds of tiles: only those near the viewport are fetched.
          loading="lazy"
          decoding="async"
          className={`${ratio} w-full rounded-md object-cover`}
        />
      ) : (
        <span aria-hidden="true" className={`${ratio} w-full rounded-md bg-surface`} />
      )}
      <span className="text-tv-md">{title}</span>
      {/* Without this space the accessible name would read "Dune2021". */}
      {subtitle && " "}
      {subtitle && <span className="text-tv-sm text-content-muted">{subtitle}</span>}
      {badge && " "}
      {/* Last in the DOM so the name reads title first, but drawn over the image corner. */}
      {badge && (
        <span className="absolute top-5 left-5 rounded-md bg-content px-3 py-1 text-tv-sm text-surface">
          {badge}
        </span>
      )}
    </Button>
  );
}
