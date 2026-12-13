-- Recognition dedupe keys (#50).
--
-- A rescan finds a work, series, artist or album again by what recognition
-- read (normalized name, year, numbers: `om_core::library::keys`), not by its
-- display title, which enrichment rewrites ("Doctor.Who" becomes "Doctor Who",
-- "The Matrix" becomes "Matrix"). The primary key makes a duplicate impossible
-- even for two scans writing at once. Keys are prefixed by kind (`movie:`,
-- `series:`, `episode:`, `track:`, `artist:`, `album:`), so one table serves all.
CREATE TABLE IF NOT EXISTS match_key (
    key TEXT PRIMARY KEY NOT NULL,
    media_item_id TEXT REFERENCES media_item (id) ON DELETE CASCADE,
    series_id TEXT REFERENCES series (id) ON DELETE CASCADE,
    artist_id TEXT REFERENCES artist (id) ON DELETE CASCADE,
    album_id TEXT REFERENCES album (id) ON DELETE CASCADE,
    CHECK (
        (media_item_id IS NOT NULL) + (series_id IS NOT NULL) + (artist_id IS NOT NULL)
        + (album_id IS NOT NULL) = 1
    )
) STRICT;

CREATE INDEX IF NOT EXISTS match_key_item_idx ON match_key (media_item_id)
    WHERE media_item_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS match_key_series_idx ON match_key (series_id) WHERE series_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS match_key_artist_idx ON match_key (artist_id) WHERE artist_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS match_key_album_idx ON match_key (album_id) WHERE album_id IS NOT NULL;
