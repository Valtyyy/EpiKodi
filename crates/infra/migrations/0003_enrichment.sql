-- Enrichment: persistent job queue, match candidates, artwork, cast and genres.

CREATE TABLE IF NOT EXISTS match_candidate (
    id TEXT PRIMARY KEY NOT NULL,
    media_item_id TEXT NOT NULL REFERENCES media_item (id) ON DELETE CASCADE,
    provider TEXT NOT NULL CHECK (provider IN ('tmdb', 'musicbrainz', 'extension')),
    external_id TEXT NOT NULL,
    title TEXT NOT NULL,
    year INTEGER,
    score REAL NOT NULL CHECK (score BETWEEN 0.0 AND 1.0),
    -- Provider details kept so that a manual correction needs no new request.
    payload TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(payload)),
    created_at INTEGER NOT NULL,
    UNIQUE (media_item_id, provider, external_id)
) STRICT;

CREATE TABLE IF NOT EXISTS enrichment_job (
    id TEXT PRIMARY KEY NOT NULL,
    media_item_id TEXT NOT NULL REFERENCES media_item (id) ON DELETE CASCADE,
    provider TEXT NOT NULL CHECK (provider IN ('tmdb', 'musicbrainz')),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'running', 'done', 'failed')),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    next_attempt_at INTEGER NOT NULL,
    last_error TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (media_item_id, provider)
) STRICT;

CREATE INDEX IF NOT EXISTS enrichment_job_due_idx ON enrichment_job (status, next_attempt_at);

CREATE TABLE IF NOT EXISTS person (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    tmdb_id INTEGER
) STRICT;

CREATE UNIQUE INDEX IF NOT EXISTS person_tmdb_idx ON person (tmdb_id) WHERE tmdb_id IS NOT NULL;

-- Owners below are nullable foreign keys with an "exactly one" check rather than an
-- untyped owner id, so that ON DELETE CASCADE still applies.

CREATE TABLE IF NOT EXISTS credit (
    id TEXT PRIMARY KEY NOT NULL,
    person_id TEXT NOT NULL REFERENCES person (id) ON DELETE CASCADE,
    media_item_id TEXT REFERENCES media_item (id) ON DELETE CASCADE,
    series_id TEXT REFERENCES series (id) ON DELETE CASCADE,
    job TEXT NOT NULL CHECK (job IN ('actor', 'director', 'writer', 'creator', 'composer')),
    character TEXT,
    ord INTEGER NOT NULL DEFAULT 0,
    CHECK ((media_item_id IS NOT NULL) + (series_id IS NOT NULL) = 1)
) STRICT;

CREATE INDEX IF NOT EXISTS credit_person_idx ON credit (person_id);
CREATE INDEX IF NOT EXISTS credit_item_idx ON credit (media_item_id, ord) WHERE media_item_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS credit_series_idx ON credit (series_id, ord) WHERE series_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS artwork (
    id TEXT PRIMARY KEY NOT NULL,
    media_item_id TEXT REFERENCES media_item (id) ON DELETE CASCADE,
    series_id TEXT REFERENCES series (id) ON DELETE CASCADE,
    season_id TEXT REFERENCES season (id) ON DELETE CASCADE,
    album_id TEXT REFERENCES album (id) ON DELETE CASCADE,
    artist_id TEXT REFERENCES artist (id) ON DELETE CASCADE,
    person_id TEXT REFERENCES person (id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('poster', 'backdrop', 'thumb', 'cover', 'photo')),
    -- Content hash; also the file name under $XDG_DATA_HOME/open-mosaik/artwork/.
    hash TEXT NOT NULL,
    width INTEGER NOT NULL CHECK (width > 0),
    height INTEGER NOT NULL CHECK (height > 0),
    source_url TEXT,
    CHECK (
        (media_item_id IS NOT NULL) + (series_id IS NOT NULL) + (season_id IS NOT NULL)
        + (album_id IS NOT NULL) + (artist_id IS NOT NULL) + (person_id IS NOT NULL) = 1
    )
) STRICT;

CREATE INDEX IF NOT EXISTS artwork_item_idx ON artwork (media_item_id) WHERE media_item_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS artwork_series_idx ON artwork (series_id) WHERE series_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS artwork_season_idx ON artwork (season_id) WHERE season_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS artwork_album_idx ON artwork (album_id) WHERE album_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS artwork_artist_idx ON artwork (artist_id) WHERE artist_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS artwork_person_idx ON artwork (person_id) WHERE person_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS artwork_hash_idx ON artwork (hash);

CREATE TABLE IF NOT EXISTS genre (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE
) STRICT;

CREATE TABLE IF NOT EXISTS genre_link (
    genre_id INTEGER NOT NULL REFERENCES genre (id) ON DELETE CASCADE,
    media_item_id TEXT REFERENCES media_item (id) ON DELETE CASCADE,
    series_id TEXT REFERENCES series (id) ON DELETE CASCADE,
    album_id TEXT REFERENCES album (id) ON DELETE CASCADE,
    CHECK ((media_item_id IS NOT NULL) + (series_id IS NOT NULL) + (album_id IS NOT NULL) = 1)
) STRICT;

CREATE UNIQUE INDEX IF NOT EXISTS genre_link_item_idx ON genre_link (media_item_id, genre_id)
    WHERE media_item_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS genre_link_series_idx ON genre_link (series_id, genre_id)
    WHERE series_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS genre_link_album_idx ON genre_link (album_id, genre_id)
    WHERE album_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS genre_link_genre_idx ON genre_link (genre_id);
