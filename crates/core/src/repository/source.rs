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
    /// Increments and returns the source's generation: the start of a scan.
    async fn begin_generation(&self, id: &str) -> Result<u64, AppError>;
    /// Stamps `last_scan_at` with the current time: the end of a complete scan.
    async fn mark_scanned(&self, id: &str) -> Result<(), AppError>;
}
