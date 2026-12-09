//! Port implementations (SQLite, filesystem, SMB, keyring).

mod clock;
pub mod db;
mod environment;
mod local_source;
mod secret_store;
mod settings_repository;

pub use clock::SystemClock;
pub use environment::ProcessEnvironment;
pub use local_source::LocalFolderProvider;
pub use secret_store::KeyringSecretStore;
pub use settings_repository::SqliteSettingsRepository;
