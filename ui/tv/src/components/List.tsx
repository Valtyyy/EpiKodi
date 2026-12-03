import type { Key, ReactNode } from "react";

export interface ListProps<T> {
  /** Read by the screen reader on entering the list, with its item count. */
  label: string;
  items: readonly T[];
  getKey: (item: T) => Key;
  renderItem: (item: T, index: number) => ReactNode;
  /** Shown instead of an empty list, which would only be read as "list, 0 items". */
  empty: string;
  className?: string;
}

export function List<T>({ label, items, getKey, renderItem, empty, className }: ListProps<T>) {
  if (items.length === 0) {
    return <p className="text-tv-md text-content-muted">{empty}</p>;
  }
  return (
    // role="list" is not redundant: WebKit drops the list semantics of a <ul> whose
    // list-style is none, which Tailwind's preflight sets on every list.
    <ul role="list" aria-label={label} className={className}>
      {items.map((item, i) => (
        <li key={getKey(item)}>{renderItem(item, i)}</li>
      ))}
    </ul>
  );
}
