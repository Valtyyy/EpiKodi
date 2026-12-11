//! Client-side seam between the provider's guardrails and the `smb` crate.
//! One real implementation (`client.rs`); the trait exists so timeouts,
//! client recreation and error mapping are tested with a fake client and
//! programmable failures (ADR-004). Deadlines are applied by the caller.

use std::sync::Arc;

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use om_core::SecretValue;

use super::location::SmbLocation;

/// What `share_connect` receives. Guest access is `SmbLocation::is_guest`.
#[derive(Debug)]
pub(crate) struct SmbAuth {
    /// `user`, `DOMAIN\user`, or the literal `/GUEST` (ADR-004 rule 4).
    pub user: String,
    pub password: SecretValue,
}

/// One listed item, names as sent by the server.
#[derive(Debug)]
pub(crate) struct DirItem {
    /// `None`: not valid UTF-16, cannot become an `EntryRef`.
    pub name: Option<String>,
    pub is_dir: bool,
    /// Carries a reparse point: a symlink or junction, but also a Windows
    /// deduplicated file or a cloud placeholder, so never a reason to skip it.
    pub is_reparse: bool,
    pub size: u64,
    pub modified_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SmbFailure {
    /// The connection is dead or unusable: the client is thrown away.
    Network(String),
    /// The crate's own request timeout. Reported like the caller's deadline,
    /// whichever fires first, so the circuit breaker counts it the same way.
    Timeout,
    /// `Logon Failure`: not an outage (ADR-004 rule 2).
    Auth,
    /// `Access Denied`.
    Denied,
    /// The path does not exist (or is not of the expected kind).
    NotFound,
    /// `Bad Network Name`: the share itself does not exist.
    NoShare,
    Other(String),
}

impl SmbFailure {
    /// After these the client is never reused (ADR-004 rule 2). Unknown
    /// errors count too: a client in doubt is cheaper to rebuild than to trust.
    /// `Auth` mid-session (expired session, changed password) also forces a
    /// new logon, which re-reads the keyring.
    pub fn poisons_client(&self) -> bool {
        matches!(
            self,
            Self::Network(_) | Self::Timeout | Self::Other(_) | Self::Auth
        )
    }
}

pub(crate) type DirStream = BoxStream<'static, Result<DirItem, SmbFailure>>;

#[async_trait]
pub(crate) trait SmbConnector: Send + Sync {
    async fn connect(
        &self,
        location: &SmbLocation,
        auth: &SmbAuth,
    ) -> Result<Arc<dyn SmbShare>, SmbFailure>;
}

/// A connected share. `path` is `\`-separated, relative to the share root.
/// Open files and folders close themselves when dropped.
#[async_trait]
pub(crate) trait SmbShare: Send + Sync {
    /// Opens a folder and streams its items (without `.` and `..`).
    async fn list_dir(&self, path: &str) -> Result<DirStream, SmbFailure>;
    async fn open_file(&self, path: &str) -> Result<Arc<dyn SmbFile>, SmbFailure>;
    /// Logs off. Can block on a frozen server: callers bound or detach it.
    async fn close(&self);
}

#[async_trait]
pub(crate) trait SmbFile: Send + Sync {
    fn len(&self) -> u64;
    async fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, SmbFailure>;
}
