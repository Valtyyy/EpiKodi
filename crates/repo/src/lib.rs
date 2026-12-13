//! SQLite persistence (ARCHITECTURE §10): schema migrations and the
//! repositories of `om_core::repository`, all over one pool.

pub mod db;
mod device;
mod enrichment;
mod extension;
mod library;
mod media;
mod progress;
mod settings;
mod source;

use std::path::Path;
use std::sync::Arc;

use om_core::{AppError, Clock, Repositories};
use sqlx::SqlitePool;

pub use device::SqliteDeviceRepository;
pub use enrichment::SqliteEnrichmentRepository;
pub use extension::SqliteExtensionRepository;
pub use library::SqliteLibraryRepository;
pub use media::SqliteMediaRepository;
pub use progress::SqliteProgressRepository;
pub use settings::SqliteSettingsRepository;
pub use source::SqliteSourceRepository;

/// Opens the application database (WAL, migrations) and builds every repository on it.
pub async fn open(path: &Path, clock: Arc<dyn Clock>) -> Result<Repositories, AppError> {
    Ok(repositories(db::open(path).await?, clock))
}

/// Same over a throw-away `:memory:` database: tests, and the startup fallback
/// when the database file cannot be opened.
pub async fn open_in_memory(clock: Arc<dyn Clock>) -> Result<Repositories, AppError> {
    Ok(repositories(db::open_in_memory().await?, clock))
}

/// Builds every repository over an already-migrated pool.
pub fn repositories(pool: SqlitePool, clock: Arc<dyn Clock>) -> Repositories {
    Repositories {
        settings: Arc::new(SqliteSettingsRepository::new(pool.clone(), clock.clone())),
        sources: Arc::new(SqliteSourceRepository::new(pool.clone(), clock.clone())),
        media: Arc::new(SqliteMediaRepository::new(pool.clone(), clock.clone())),
        library: Arc::new(SqliteLibraryRepository::new(pool.clone(), clock.clone())),
        enrichment: Arc::new(SqliteEnrichmentRepository::new(pool.clone(), clock.clone())),
        progress: Arc::new(SqliteProgressRepository::new(pool.clone(), clock.clone())),
        devices: Arc::new(SqliteDeviceRepository::new(pool.clone(), clock.clone())),
        extensions: Arc::new(SqliteExtensionRepository::new(pool, clock)),
    }
}
