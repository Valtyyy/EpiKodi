import type { ButtonHTMLAttributes, Ref } from "react";
import { focusRing } from "@om/shared";

/** Look of every TV control: large target, focus visible from 3 meters. */
export const controlClass =
  "min-h-16 rounded-lg bg-surface-raised px-6 py-3 text-tv-md text-content " +
  `${focusRing} focus:bg-accent focus:text-accent-content ` +
  "aria-disabled:opacity-70";

export interface ButtonProps extends Omit<
  ButtonHTMLAttributes<HTMLButtonElement>,
  "type" | "disabled"
> {
  /**
   * Unavailable but still focusable. Native `disabled` would drop the button from the
   * focus order: focus would fall on <body> with no indicator, and a screen reader user
   * could not find the control nor learn why it is unavailable.
   */
  disabled?: boolean;
  ref?: Ref<HTMLButtonElement>;
}

export function Button({ disabled, onClick, className = controlClass, ...rest }: ButtonProps) {
  return (
    <button
      type="button"
      aria-disabled={disabled || undefined}
      className={className}
      onClick={(e) => {
        if (!disabled) onClick?.(e);
      }}
      {...rest}
    />
  );
}
