-- Phones paired with the remote API. Only a hash of the session token is stored.

CREATE TABLE IF NOT EXISTS paired_device (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    token_hash BLOB NOT NULL UNIQUE,
    created_at INTEGER NOT NULL,
    last_seen INTEGER
) STRICT;
