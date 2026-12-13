//! Port implementations (filesystem, SMB, keyring, TMDB, MusicBrainz, artwork files, system clock). SQLite lives in `om-repo`.

mod artwork;
mod audio_tags;
mod clock;
mod environment;
mod local_source;
mod musicbrainz;
mod offline_metadata;
mod secret_store;
mod smb_source;
mod source_factory;
mod tmdb;

pub use artwork::{ArtworkInitError, FileArtworkStore};
pub use audio_tags::LoftyTagReader;
pub use clock::SystemClock;
pub use environment::ProcessEnvironment;
pub use local_source::LocalFolderProvider;
pub use musicbrainz::{MusicBrainzInitError, MusicBrainzProvider, Pacing};
pub use offline_metadata::OfflineMetadataProvider;
pub use secret_store::KeyringSecretStore;
pub use smb_source::{InvalidSmbLocation, SmbLocation, SmbSourceProvider};
pub use source_factory::DefaultSourceProviderFactory;
pub use tmdb::{TmdbInitError, TmdbProvider};
