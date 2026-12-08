use async_trait::async_trait;

use crate::AppError;

/// Lifecycle state of an installed extension (ARCHITECTURE §7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionStatus {
    Validated,
    Enabled,
    Running,
    Disabled,
    Crashed,
    Faulted,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExtensionRecord {
    pub id: String,
    pub name: String,
    pub version: String,
    pub enabled: bool,
    /// Permissions the user consented to, as a JSON object.
    pub granted_permissions: serde_json::Value,
    pub status: ExtensionStatus,
    pub installed_at_ms: u64,
    pub updated_at_ms: u64,
}

/// An installed or updated package. Saving it keeps the first installation date.
#[derive(Debug, Clone, PartialEq)]
pub struct NewExtension {
    pub id: String,
    pub name: String,
    pub version: String,
    pub enabled: bool,
    pub granted_permissions: serde_json::Value,
    pub status: ExtensionStatus,
}

#[async_trait]
pub trait ExtensionRepository: Send + Sync {
    /// Extensions ordered by id.
    async fn list(&self) -> Result<Vec<ExtensionRecord>, AppError>;
    async fn get(&self, id: &str) -> Result<Option<ExtensionRecord>, AppError>;
    /// Installs or replaces (update, new consent).
    async fn save(&self, extension: NewExtension) -> Result<ExtensionRecord, AppError>;
    /// `not_found` if absent.
    async fn set_status(&self, id: &str, status: ExtensionStatus) -> Result<(), AppError>;
    /// Uninstalls the extension; its sources and their files go with it.
    /// `not_found` if absent.
    async fn delete(&self, id: &str) -> Result<(), AppError>;
}
