import { focusRing } from "@om/shared";
import { Button, type ButtonProps } from "./Button";

const cardClass =
  "flex w-64 flex-col gap-3 rounded-lg bg-surface-raised p-3 text-left text-content " +
  `${focusRing} focus:bg-accent focus:text-accent-content ` +
  "aria-disabled:opacity-70";

export interface CardProps extends Omit<ButtonProps, "children" | "title"> {
  title: string;
  subtitle?: string;
  imageSrc?: string;
}

/**
 * A media tile. It is one button, so its accessible name is the visible text (title
 * then subtitle) and the screen reader reads it in one go when focus lands on it.
 */
export function Card({ title, subtitle, imageSrc, ...rest }: CardProps) {
  return (
    <Button className={cardClass} {...rest}>
      {/* Decorative: the title already names the media, alt text would be read twice. */}
      {imageSrc ? (
        <img src={imageSrc} alt="" className="aspect-2/3 w-full rounded-md object-cover" />
      ) : (
        <span aria-hidden="true" className="aspect-2/3 w-full rounded-md bg-surface" />
      )}
      <span className="text-tv-md">{title}</span>
      {/* Without this space the accessible name would read "Dune2021". */}
      {subtitle && " "}
      {subtitle && <span className="text-tv-sm text-content-muted">{subtitle}</span>}
    </Button>
  );
}
