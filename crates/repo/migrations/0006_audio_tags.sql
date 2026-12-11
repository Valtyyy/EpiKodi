-- Audio tags read by the scan (#42), the input of track recognition (EPIC 06).
--
-- One row per audio file whose tags were read. They describe the file at the
-- size and mtime of its media_file row: a scan that sees the file changed
-- without reading it again drops the row, and the next scan reads it.
CREATE TABLE IF NOT EXISTS audio_tags (
    file_id TEXT PRIMARY KEY NOT NULL REFERENCES media_file (id) ON DELETE CASCADE,
    title TEXT,
    artist TEXT,
    album_artist TEXT,
    album TEXT,
    track INTEGER CHECK (track >= 1),
    disc INTEGER CHECK (disc >= 1),
    duration_ms INTEGER CHECK (duration_ms >= 0)
) STRICT;
