use async_trait::async_trait;

use crate::AppError;

/// Where a source's files come from. An extension source always names its
/// extension, so the pairing cannot be inconsistent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceKind {
    Local,
    Smb,
    Extension { extension_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub id: String,
    pub kind: SourceKind,
    pub name: String,
    /// Folder path or `smb://` URL, depending on the kind.
    pub location: String,
    /// Key into the `SecretStore`, never the secret itself (C7).
    pub credential_ref: Option<String>,
    /// Generation of the last scan started; files seen by it carry the same value.
    pub current_generation: u64,
    pub created_at_ms: u64,
    pub last_scan_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSource {
    pub id: String,
    pub kind: SourceKind,
    pub name: String,
    pub location: String,
    pub credential_ref: Option<String>,
}

/// Fields a user can edit. The kind is fixed at creation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceUpdate {
    pub name: String,
    pub location: String,
    pub credential_ref: Option<String>,
}

#[async_trait]
pub trait SourceRepository: Send + Sync {
    /// Sources ordered by name.
    async fn list(&self) -> Result<Vec<Source>, AppError>;
    async fn get(&self, id: &str) -> Result<Option<Source>, AppError>;
    /// `conflict` if the id exists, `not_found` if the extension does not.
    async fn insert(&self, source: NewSource) -> Result<Source, AppError>;
    async fn update(&self, id: &str, update: SourceUpdate) -> Result<Source, AppError>;
    /// Removes the source and its files. `not_found` if absent.
    async fn delete(&self, id: &str) -> Result<(), AppError>;
    /// Moves the source's generation from `base` to `base + 1` and returns it:
    /// the start of a scan. Compare and increment are one step, so a plan
    /// refused as stale consumes no generation. `conflict` if the generation
    /// is no longer `base`, `not_found` if the source does not exist.
    async fn begin_generation(&self, id: &str, base: u64) -> Result<u64, AppError>;
    /// Stamps `last_scan_at` with the current time: the end of a complete scan.
    async fn mark_scanned(&self, id: &str) -> Result<(), AppError>;
}
