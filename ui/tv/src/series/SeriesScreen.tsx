import { useState } from "react";
import { SeriesDetail } from "./SeriesDetail";
import { SeriesGrid } from "./SeriesGrid";

export interface SeriesScreenProps {
  /** OK on an episode, with its `media_item` id. Playback (#64) plugs in here. */
  onPlay?: (mediaItemId: string) => void;
}

/**
 * Series grid, and behind it one series with its seasons and episodes. Back from the series
 * returns to the grid with focus on the series it came from. The grid is remounted rather
 * than kept hidden: a hidden grid would stay in the tab bar's « first focusable » lookup.
 */
export function SeriesScreen({ onPlay }: SeriesScreenProps) {
  const [selected, setSelected] = useState<string | null>(null);
  // Kept after leaving the series: it is what the grid restores focus to.
  const [lastSelected, setLastSelected] = useState<string | undefined>(undefined);
  // Here rather than in the grid, which is remounted: back from a series keeps the sort.
  const [sortIndex, setSortIndex] = useState(0);

  if (selected !== null) {
    return (
      <SeriesDetail
        seriesId={selected}
        onPlay={onPlay}
        onBack={() => {
          setLastSelected(selected);
          setSelected(null);
        }}
      />
    );
  }
  return (
    <SeriesGrid
      restoreId={lastSelected}
      sortIndex={sortIndex}
      onSortChange={setSortIndex}
      onSelect={(series) => {
        setLastSelected(undefined);
        setSelected(series.id);
      }}
    />
  );
}
