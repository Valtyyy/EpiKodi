//! Port implementations (filesystem, SMB, keyring, system clock). SQLite lives in `om-repo`.

mod clock;
mod environment;
mod secret_store;

pub use clock::SystemClock;
pub use environment::ProcessEnvironment;
pub use secret_store::KeyringSecretStore;
