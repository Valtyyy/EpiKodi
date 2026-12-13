//! Library schema: migrations, WAL, constraints and FTS5 search.

use om_repo::db;
use sqlx::SqlitePool;

const LIBRARY_TABLES: &[&str] = &[
    "source",
    "media_file",
    "media_item",
    "movie",
    "series",
    "season",
    "episode",
    "artist",
    "album",
    "track",
    "playback_progress",
    "match_candidate",
    "enrichment_job",
    "artwork",
    "person",
    "credit",
    "genre",
    "genre_link",
    "paired_device",
    "extension",
    "media_fts",
    "audio_tags",
    "match_key",
];

const MIGRATIONS: &[(&str, &str)] = &[
    ("0002", include_str!("../migrations/0002_library.sql")),
    ("0003", include_str!("../migrations/0003_enrichment.sql")),
    ("0004", include_str!("../migrations/0004_paired_device.sql")),
    ("0005", include_str!("../migrations/0005_media_fts.sql")),
    ("0006", include_str!("../migrations/0006_audio_tags.sql")),
    ("0007", include_str!("../migrations/0007_match_key.sql")),
];

async fn insert_source(pool: &SqlitePool, id: &str) {
    sqlx::query(
        "INSERT INTO source (id, kind, name, location, created_at) \
         VALUES (?1, 'local', 'Films', '/srv/films', 0)",
    )
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
}

async fn insert_item(pool: &SqlitePool, id: &str, kind: &str, title: &str) {
    sqlx::query(
        "INSERT INTO media_item (id, kind, title, sort_title, added_at, updated_at) \
         VALUES (?1, ?2, ?3, ?3, 0, 0)",
    )
    .bind(id)
    .bind(kind)
    .bind(title)
    .execute(pool)
    .await
    .unwrap();
}

async fn insert_file(
    pool: &SqlitePool,
    id: &str,
    source: &str,
    item: Option<&str>,
    path: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO media_file (id, source_id, media_item_id, rel_path, size, mtime, generation) \
         VALUES (?1, ?2, ?3, ?4, 1, 0, 1)",
    )
    .bind(id)
    .bind(source)
    .bind(item)
    .bind(path)
    .execute(pool)
    .await
    .map(|_| ())
}

async fn search(pool: &SqlitePool, query: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT media_item_id FROM media_fts WHERE media_fts MATCH ?1 \
         ORDER BY rank, media_item_id",
    )
    .bind(query)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn migrations_apply_on_an_empty_database_and_are_versioned() {
    let pool = db::open_in_memory().await.unwrap();

    let versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success ORDER BY version")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(versions, vec![1, 2, 3, 4, 5, 6, 7]);

    for table in LIBRARY_TABLES {
        let found: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        )
        .bind(table)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(found, 1, "missing table {table}");
    }
}

#[tokio::test]
async fn migration_scripts_are_idempotent() {
    let pool = db::open_in_memory().await.unwrap();
    insert_item(&pool, "m1", "movie", "Amélie").await;

    for (version, sql) in MIGRATIONS {
        sqlx::raw_sql(*sql)
            .execute(&pool)
            .await
            .unwrap_or_else(|e| panic!("migration {version} is not idempotent: {e}"));
    }

    // Re-running must neither drop data nor duplicate triggers.
    assert_eq!(search(&pool, "amelie").await, vec!["m1"]);
    let fts_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM media_fts")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(fts_rows, 1);
}

#[tokio::test]
async fn file_database_uses_wal_and_reopens_without_reapplying() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("open-mosaik.db");

    let pool = db::open(&path).await.unwrap();
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(mode, "wal");
    insert_source(&pool, "s1").await;
    pool.close().await;

    let pool = db::open(&path).await.unwrap();
    let applied: i64 = sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(applied, MIGRATIONS.len() as i64 + 1);
    let sources: i64 = sqlx::query_scalar("SELECT count(*) FROM source")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(sources, 1);
}

#[tokio::test]
async fn fts_finds_titles_by_word_prefix_and_without_accents() {
    let pool = db::open_in_memory().await.unwrap();
    insert_item(&pool, "m1", "movie", "Le Fabuleux Destin d'Amélie Poulain").await;
    insert_item(&pool, "m2", "movie", "L'Été meurtrier").await;
    insert_item(&pool, "t1", "track", "Comptine d'un autre été").await;

    assert_eq!(search(&pool, "destin").await, vec!["m1"]);
    assert_eq!(search(&pool, "ame*").await, vec!["m1"]);
    assert_eq!(search(&pool, "ete").await, vec!["m2", "t1"]);
    assert!(search(&pool, "inconnu").await.is_empty());
}

#[tokio::test]
async fn fts_follows_title_updates_and_deletions() {
    let pool = db::open_in_memory().await.unwrap();
    insert_item(&pool, "m1", "movie", "Brouillon").await;

    sqlx::query("UPDATE media_item SET title = 'Delicatessen' WHERE id = 'm1'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(search(&pool, "brouillon").await.is_empty());
    assert_eq!(search(&pool, "delicatessen").await, vec!["m1"]);

    sqlx::query("DELETE FROM media_item WHERE id = 'm1'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(search(&pool, "delicatessen").await.is_empty());
}

#[tokio::test]
async fn deleting_a_work_keeps_its_file_and_deleting_a_source_removes_its_files() {
    let pool = db::open_in_memory().await.unwrap();
    insert_source(&pool, "s1").await;
    insert_item(&pool, "m1", "movie", "Amélie").await;
    insert_file(&pool, "f1", "s1", Some("m1"), "amelie.mkv")
        .await
        .unwrap();

    sqlx::query("DELETE FROM media_item WHERE id = 'm1'")
        .execute(&pool)
        .await
        .unwrap();
    let item: Option<String> =
        sqlx::query_scalar("SELECT media_item_id FROM media_file WHERE id = 'f1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(item, None);

    sqlx::query("DELETE FROM source WHERE id = 's1'")
        .execute(&pool)
        .await
        .unwrap();
    let files: i64 = sqlx::query_scalar("SELECT count(*) FROM media_file")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(files, 0);
}

#[tokio::test]
async fn constraints_reject_invalid_rows() {
    let pool = db::open_in_memory().await.unwrap();
    insert_source(&pool, "s1").await;
    insert_file(&pool, "f1", "s1", None, "a.mkv").await.unwrap();

    assert!(
        insert_file(&pool, "f2", "s1", None, "a.mkv").await.is_err(),
        "duplicate path in the same source"
    );
    assert!(
        insert_file(&pool, "f3", "unknown", None, "b.mkv")
            .await
            .is_err(),
        "unknown source"
    );

    let rejected = [
        "INSERT INTO media_item (id, kind, title, sort_title, added_at, updated_at) \
         VALUES ('x', 'podcast', 't', 't', 0, 0)",
        "INSERT INTO media_item (id, kind, title, sort_title, match_confidence, added_at, updated_at) \
         VALUES ('x', 'movie', 't', 't', 1.5, 0, 0)",
        "INSERT INTO source (id, kind, name, location, created_at) \
         VALUES ('x', 'extension', 'n', 'l', 0)",
        "INSERT INTO extension (id, name, version, granted_permissions, installed_at, updated_at) \
         VALUES ('x', 'n', '1.0.0', 'not json', 0, 0)",
        "INSERT INTO artwork (id, kind, hash, width, height) VALUES ('x', 'poster', 'h', 1, 1)",
        // STRICT: text in an INTEGER column is a type error, not a silent coercion.
        "INSERT INTO media_item (id, kind, title, sort_title, duration_ms, added_at, updated_at) \
         VALUES ('x', 'movie', 't', 't', 'long', 0, 0)",
    ];
    for sql in rejected {
        assert!(
            sqlx::query(sql).execute(&pool).await.is_err(),
            "accepted: {sql}"
        );
    }
}
