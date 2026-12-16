import type { KeyboardEvent } from "react";

type Keys = Pick<KeyboardEvent, "key" | "ctrlKey" | "shiftKey" | "altKey" | "metaKey">;

/** Ctrl+V (Ctrl+Shift+V too, the terminal habit) or Shift+Insert. */
export function isPasteKey(e: Keys): boolean {
  if (e.altKey || e.metaKey) return false;
  if (e.ctrlKey) return e.key.toLowerCase() === "v";
  return e.shiftKey && e.key === "Insert";
}

/**
 * Key handler of a text field's button: the paste keys call `onPaste` (which opens the
 * keyboard and pastes there), any other key goes on to `next` (roving-grid navigation).
 */
export function pasteKeyHandler(
  onPaste: (() => void) | undefined,
  next?: (e: KeyboardEvent<HTMLElement>) => void,
): (e: KeyboardEvent<HTMLElement>) => void {
  return (e) => {
    if (onPaste && !e.defaultPrevented && isPasteKey(e)) {
      e.preventDefault();
      onPaste();
      return;
    }
    next?.(e);
  };
}
