import { useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { AnnouncerProvider } from "./Announcer";
import { sectionTitleClass } from "./layout";

const FOCUSABLE = ["button", "[href]", "input", "select", "textarea", "[tabindex]"]
  .map((s) => `${s}:not([tabindex="-1"])`)
  .join(", ");

export interface DialogProps {
  /** Visible heading, also the dialog's accessible name. */
  title: string;
  /** Keeps the name for the screen reader when the content already shows it. */
  titleHidden?: boolean;
  /** Read after the name when the dialog opens. */
  description?: string;
  /** Escape, or `back` from the remote (replayed as Escape by the input handler). */
  onClose: () => void;
  children: ReactNode;
}

/**
 * Modal dialog. Rendered in place rather than in a portal: the spatial navigation then
 * keeps arrows inside it (it scopes moves to an `aria-modal` ancestor under its root).
 * Focus goes into the dialog on open and back to the opener on close; Tab cycles inside.
 */
export function Dialog({ title, titleHidden, description, onClose, children }: DialogProps) {
  const id = useId();
  const box = useRef<HTMLDivElement>(null);
  // Read during the first render: children focus themselves in their own effects, which
  // run before this component's.
  const [opener] = useState(() => document.activeElement);

  useEffect(() => {
    const el = box.current;
    if (el && !el.contains(document.activeElement)) {
      el.querySelector<HTMLElement>(FOCUSABLE)?.focus();
    }
    return () => {
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus();
    };
  }, [opener]);

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    // A child that used the key (the virtual keyboard handles Escape itself) keeps it.
    if (e.defaultPrevented) return;
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    } else if (e.key === "Tab") {
      const items = [...e.currentTarget.querySelectorAll<HTMLElement>(FOCUSABLE)];
      const first = items[0];
      const last = items[items.length - 1];
      const leaving = e.shiftKey
        ? document.activeElement === first
        : document.activeElement === last;
      if (items.length === 0 || leaving) {
        e.preventDefault();
        (e.shiftKey ? last : first)?.focus();
      }
    }
  }

  return (
    <div
      ref={box}
      role="dialog"
      aria-modal="true"
      aria-labelledby={`${id}-title`}
      aria-describedby={description ? `${id}-desc` : undefined}
      onKeyDown={onKeyDown}
      // Scrolls when the content is taller than the screen (the SMB source form). Centred
      // with `m-auto` rather than `items-center`, which would push the overflow above the
      // top edge, out of reach of the scroll. Focus moves scroll the focused field into view.
      className="fixed inset-0 z-50 flex overflow-y-auto bg-surface"
    >
      <AnnouncerProvider>
        <div className="m-auto flex w-full max-w-5xl flex-col gap-6 p-10">
          <h2 id={`${id}-title`} className={titleHidden ? "sr-only" : sectionTitleClass}>
            {title}
          </h2>
          {description && (
            <p id={`${id}-desc`} className="text-tv-md text-content-muted">
              {description}
            </p>
          )}
          {children}
        </div>
      </AnnouncerProvider>
    </div>
  );
}
