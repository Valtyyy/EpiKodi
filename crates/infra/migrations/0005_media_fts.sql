-- Full-text search over media items.
--
-- Standalone FTS5 table rather than external content: media_item has a TEXT primary
-- key, and the implicit rowid of such a table may change on VACUUM.
-- `title` is kept in sync by the triggers below; `context` (series name, artist,
-- album) is written by the library repository, which knows those relations.

CREATE VIRTUAL TABLE IF NOT EXISTS media_fts USING fts5 (
    media_item_id UNINDEXED,
    title,
    context,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

CREATE TRIGGER IF NOT EXISTS media_item_fts_insert AFTER INSERT ON media_item BEGIN
    INSERT INTO media_fts (media_item_id, title, context) VALUES (new.id, new.title, '');
END;

CREATE TRIGGER IF NOT EXISTS media_item_fts_update AFTER UPDATE OF title ON media_item BEGIN
    UPDATE media_fts SET title = new.title WHERE media_item_id = old.id;
END;

CREATE TRIGGER IF NOT EXISTS media_item_fts_delete AFTER DELETE ON media_item BEGIN
    DELETE FROM media_fts WHERE media_item_id = old.id;
END;
