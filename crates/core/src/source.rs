//! Source port (ARCHITECTURE §4): one contract for local folders, SMB shares
//! and extension catalogues, so the scan never knows where files come from.

use std::fmt;
use std::path::PathBuf;

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use serde::{Deserialize, Serialize};

/// Stable identifier of a file inside its source: a relative path with `/`
/// separators, the same value stored in `media_file.rel_path`.
///
/// Validated at construction because it can come from the control API: a ref
/// that could escape the source root (`..`, absolute path) cannot exist.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryRef(String);

impl EntryRef {
    pub fn new(rel_path: impl Into<String>) -> Result<Self, SourceError> {
        let rel_path = rel_path.into();
        let valid = !rel_path.is_empty()
            && !rel_path.contains(['\\', '\0'])
            && rel_path
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..");
        if valid {
            Ok(Self(rel_path))
        } else {
            Err(SourceError::InvalidEntry(rel_path))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Path components, in order. Never empty, never `.` or `..`.
    pub fn components(&self) -> impl Iterator<Item = &str> {
        self.0.split('/')
    }
}

impl fmt::Display for EntryRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A file as listed by a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceEntry {
    pub entry: EntryRef,
    pub size: u64,
    /// Last modification, milliseconds since the Unix epoch.
    pub modified_ms: u64,
}

/// Reachability of a source. `Slow` is decided by the registry from measured
/// latencies (ADR-004), a provider itself only reports `Online` or `Unreachable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum SourceHealth {
    Online,
    Slow,
    Unreachable,
}

/// How the player opens a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybackLocator {
    /// mpv reads the file directly.
    LocalPath(PathBuf),
    /// mpv reads through the loopback stream gateway, which calls `read_at`
    /// (ADR-004). `size` is measured by `locate` itself, not taken from the
    /// last scan: the gateway announces it as `Content-Length`, and a stale
    /// value would cut the file short or promise bytes that are not there.
    Gateway { entry: EntryRef, size: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SourceError {
    /// The source as a whole cannot be reached (unmounted disk, share down).
    /// Never means "files deleted" (C6).
    #[error("source injoignable : {0}")]
    Unreachable(String),
    /// A remote call exceeded its deadline. Counted apart from other failures
    /// by the circuit breaker (ADR-004).
    #[error("délai dépassé")]
    Timeout,
    /// The server refused the stored credentials (wrong password, guest on an
    /// authenticated share). Not an outage: the circuit breaker does not count
    /// it, the user must fix the source (ADR-004 rule 2).
    #[error("identifiants refusés")]
    CredentialsRefused,
    #[error("fichier introuvable : {0}")]
    NotFound(EntryRef),
    #[error("chemin invalide : {0:?}")]
    InvalidEntry(String),
    /// A file whose name the source cannot represent as an `EntryRef` (not
    /// UTF-8, contains `\`). It was never in the library: the listing stays
    /// complete.
    #[error("nom de fichier non pris en charge : {0}")]
    Unsupported(String),
    /// This path, and anything under it, could not be listed (unreadable
    /// folder, permission). Only that subtree is unknown.
    #[error("contenu illisible : {0}")]
    Unlisted(EntryRef),
    /// Any other failure on one entry (permission, read error).
    #[error("erreur de lecture : {0}")]
    Io(String),
}

#[async_trait]
pub trait SourceProvider: Send + Sync {
    async fn health(&self) -> SourceHealth;

    /// Lists every file of the source, in no guaranteed order. Error items
    /// tell the scan where it may detect deletions (C6):
    /// - `Unsupported`: skip it, the listing stays complete;
    /// - `Unlisted(path)`: detect no deletion under `path`;
    /// - any other error: the listing is incomplete, detect no deletion at all.
    fn enumerate(&self) -> BoxStream<'_, Result<SourceEntry, SourceError>>;

    async fn locate(&self, entry: &EntryRef) -> Result<PlaybackLocator, SourceError>;

    /// Reads up to `buf.len()` bytes at `offset`. Returns 0 at end of file.
    async fn read_at(
        &self,
        entry: &EntryRef,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, SourceError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_relative_paths() {
        let entry = EntryRef::new("Films/Alien (1979)/alien.mkv").unwrap();
        assert_eq!(
            entry.components().collect::<Vec<_>>(),
            ["Films", "Alien (1979)", "alien.mkv"]
        );
        assert!(EntryRef::new("..hidden..mkv").is_ok());
    }

    #[test]
    fn rejects_paths_that_could_escape_the_root() {
        for bad in [
            "",
            "/etc/passwd",
            "../secret",
            "Films/../../x",
            "Films/./x",
            "Films//x",
            "Films/",
            "C:\\x",
            "a\0b",
        ] {
            assert_eq!(
                EntryRef::new(bad),
                Err(SourceError::InvalidEntry(bad.into())),
                "{bad:?}"
            );
        }
    }
}
