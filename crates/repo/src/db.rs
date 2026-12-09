//! SQLite pool and schema migrations.

use std::path::Path;
use std::str::FromStr;

use om_core::AppError;
use om_core::repository::STORAGE;
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

pub(crate) fn db_error(e: impl std::fmt::Display) -> AppError {
    AppError::new(STORAGE, format!("Base de données indisponible : {e}"))
}

/// Constraint behind a failed write, so callers can answer `conflict` or
/// `not_found` instead of a generic storage error.
pub(crate) enum Violation {
    Unique,
    ForeignKey,
}

pub(crate) fn violation(e: &sqlx::Error) -> Option<Violation> {
    match e {
        sqlx::Error::Database(d) if d.is_unique_violation() => Some(Violation::Unique),
        sqlx::Error::Database(d) if d.is_foreign_key_violation() => Some(Violation::ForeignKey),
        _ => None,
    }
}

/// SQLite integers are signed 64-bit; saturate rather than wrap.
pub(crate) fn to_sql(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

/// Columns are `CHECK (>= 0)` or written by `to_sql`; a negative value can
/// only come from a hand-edited database and reads as 0.
pub(crate) fn from_sql(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

/// Opens (creating if needed) the application database in WAL mode and
/// applies pending migrations.
pub async fn open(path: &Path) -> Result<SqlitePool, AppError> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true);
    connect(options, SqlitePoolOptions::new().max_connections(5)).await
}

/// Throw-away database: tests, and the startup fallback when the file cannot
/// be opened.
///
/// sqlx maps `sqlite::memory:` to a shared-cache `file:sqlx-in-memory-N`
/// database, which SQLite frees as soon as its last connection closes. The
/// pool therefore keeps exactly one connection forever: the default idle
/// (10 min) and lifetime (30 min) limits would otherwise drop the schema and
/// every row of a running app.
pub async fn open_in_memory() -> Result<SqlitePool, AppError> {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .map_err(db_error)?
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .min_connections(1)
        .max_connections(1)
        .idle_timeout(None)
        .max_lifetime(None);
    connect(options, pool).await
}

async fn connect(
    options: SqliteConnectOptions,
    pool: SqlitePoolOptions,
) -> Result<SqlitePool, AppError> {
    let pool = pool.connect_with(options).await.map_err(db_error)?;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .map_err(db_error)?;
    Ok(pool)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn in_memory_pool_never_drops_its_connection() {
        let options = open_in_memory().await.unwrap().options().clone();
        assert_eq!(options.get_min_connections(), 1);
        assert_eq!(options.get_max_connections(), 1);
        assert_eq!(options.get_idle_timeout(), None);
        assert_eq!(options.get_max_lifetime(), None);
    }
}
