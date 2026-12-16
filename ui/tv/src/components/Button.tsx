import type { ButtonHTMLAttributes, Ref } from "react";
import { focusRing } from "@om/shared";

const pill =
  "inline-flex min-h-14 items-center justify-center gap-3 rounded-full px-7 py-3 text-tv-md " +
  "font-semibold transition-[background-color,color,transform] duration-200 ease-out-expo " +
  `${focusRing} aria-disabled:opacity-70`;

/**
 * Look of every TV control: a raised pill, drawn in negative when it takes focus so the
 * focused control reads from 3 meters even without the ring. The pointer gets a lighter
 * version of the same cue.
 */
export const controlClass =
  `${pill} bg-surface-raised text-content ` +
  "hover:bg-content/15 focus:bg-content focus:text-surface";

/** The one action a screen is for (« Reprendre », « Lire »): the only accent-filled pill. */
export const primaryClass = `${pill} bg-accent text-accent-content hover:brightness-110`;

/** A secondary action on a raised panel (the billboard), where `controlClass` would vanish. */
export const ghostClass =
  `${pill} bg-content/12 text-content ` + "hover:bg-content/20 focus:bg-content focus:text-surface";

/**
 * A pill that stays pressed (a mode, a season): `aria-pressed` carries the state, drawn as
 * the content color so it never competes with the focused control or the primary action.
 */
export const toggleClass =
  `${controlClass} aria-pressed:bg-content/25 ` + "aria-pressed:focus:bg-content";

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
