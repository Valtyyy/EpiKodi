import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { ART_HEIGHT_REM, type CardShape } from "./cardShape";
import { ChevronIcon } from "./icons";
import { GUTTER } from "./layout";

/** Room above the cards for the lifted, ringed one: `pt-5` of the list, in rem. */
const LIFT_ROOM_REM = 5 * 0.375;

export interface ShelfProps {
  title: string;
  /** Count or hint next to the title, such as « 3 en cours ». */
  detail?: string;
  /** Shape of the row's cards: the ledge is drawn right under their artwork. */
  shape?: CardShape;
  /** The row's `<li>` items. */
  children: ReactNode;
}

/**
 * One shelf of the home screen: a titled row of works standing on a ledge, scrolled sideways
 * by focus (the browser brings the focused card into view) or by the pointer arrows. The
 * arrows are pointer-only: they take no focus and are hidden from the screen reader, which
 * reaches every card through the list itself.
 */
export function Shelf({ title, detail, shape = "poster", children }: ShelfProps) {
  const id = useId();
  const row = useRef<HTMLUListElement>(null);
  const section = useRef<HTMLElement>(null);
  const [room, setRoom] = useState({ left: false, right: false });

  // Each arrow shows only when there is something that way.
  useEffect(() => {
    const el = row.current;
    if (!el) return;
    const update = () =>
      setRoom({
        left: el.scrollLeft > 1,
        right: el.scrollLeft + el.clientWidth < el.scrollWidth - 1,
      });
    update();
    el.addEventListener("scroll", update, { passive: true });
    const resize = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(update);
    resize?.observe(el);
    return () => {
      el.removeEventListener("scroll", update);
      resize?.disconnect();
    };
  }, []);

  const scroll = (sign: 1 | -1) => {
    const el = row.current;
    el?.scrollBy?.({ left: sign * el.clientWidth * 0.8, behavior: "smooth" });
  };
  const arrow =
    "absolute z-10 hidden w-12 items-center justify-center rounded-full text-tv-lg text-content " +
    "bg-surface/85 opacity-0 transition-opacity duration-200 " +
    "pointer-fine:flex group-hover/shelf:opacity-100 hover:bg-surface";
  const artTop = `${LIFT_ROOM_REM}rem`;
  const artHeight = `${ART_HEIGHT_REM[shape]}rem`;

  return (
    <section
      ref={section}
      aria-labelledby={`${id}-title`}
      className="flex scroll-my-6 flex-col"
      // The browser only scrolls the focused card into view: bring the whole shelf, title
      // and ledge included, so the viewer sees which row they are on.
      onFocus={() => section.current?.scrollIntoView?.({ block: "nearest" })}
    >
      <h2
        id={`${id}-title`}
        className={`${GUTTER} flex items-baseline gap-4 text-tv-lg font-bold tracking-tight`}
      >
        {title}
        {detail && <span className="text-tv-sm font-medium text-content-muted">{detail}</span>}
      </h2>
      <div className="group/shelf relative">
        {/* The ledge the works stand on, right under their artwork, edge to edge. */}
        <div
          aria-hidden="true"
          className="absolute inset-x-0 h-3 bg-surface-raised"
          style={{ top: `calc(${artTop} + ${artHeight})` }}
        />
        <ul
          ref={row}
          role="list"
          aria-label={title}
          // Top room for the lifted, ringed card; side room so the ring never clips.
          className={`relative no-scrollbar flex items-start gap-6 overflow-x-auto scroll-smooth ${GUTTER} scroll-px-12 pt-5 pb-4`}
        >
          {children}
        </ul>
        {(["left", "right"] as const).map(
          (side) =>
            room[side] && (
              <button
                key={side}
                type="button"
                tabIndex={-1}
                aria-hidden="true"
                className={`${arrow} ${side === "left" ? "left-2" : "right-2"}`}
                style={{ top: artTop, height: artHeight }}
                // A click must not move DOM focus onto a control the screen reader cannot see.
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => scroll(side === "left" ? -1 : 1)}
              >
                <ChevronIcon direction={side} />
              </button>
            ),
        )}
      </div>
    </section>
  );
}
