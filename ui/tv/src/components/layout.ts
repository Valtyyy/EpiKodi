/*
 * Page frame shared by every screen. Full width with one gutter, so rows can run to the
 * screen edge like shelves; forms (Sources, Réglages) cap their own measure.
 */
export const GUTTER = "px-12";
export const pageClass = `flex flex-col gap-8 ${GUTTER} pt-4 pb-16`;
export const pageTitleClass = "text-tv-xl leading-tight font-bold tracking-tight";
export const sectionTitleClass = "text-tv-lg font-bold tracking-tight";
/** Readable measure for forms and settings, from the left gutter. */
export const formWidthClass = "w-full max-w-5xl";
/**
 * A list row (episode, track) that takes focus: drawn in negative like the pills, with the
 * paper ring. Its inner parts use `group-focus:` to follow.
 */
export const rowClass =
  "group flex w-full rounded-card bg-surface-raised p-5 text-left text-content " +
  "transition-colors duration-200 hover:bg-content/15 " +
  "focus:outline-4 focus:outline-offset-4 focus:outline-focus focus:bg-content focus:text-surface";
