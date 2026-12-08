use async_trait::async_trait;

use crate::AppError;

/// A phone paired with the remote API. Only a hash of its session token is
/// kept, so a database leak gives no usable token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedDevice {
    pub id: String,
    pub name: String,
    pub token_hash: Vec<u8>,
    pub created_at_ms: u64,
    pub last_seen_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDevice {
    pub id: String,
    pub name: String,
    pub token_hash: Vec<u8>,
}

#[async_trait]
pub trait DeviceRepository: Send + Sync {
    /// Devices ordered by pairing date.
    async fn list(&self) -> Result<Vec<PairedDevice>, AppError>;
    /// `conflict` if the id or the token hash is already used.
    async fn insert(&self, device: NewDevice) -> Result<PairedDevice, AppError>;
    async fn find_by_token_hash(&self, token_hash: &[u8])
    -> Result<Option<PairedDevice>, AppError>;
    /// Stamps `last_seen` with the current time. `not_found` if absent.
    async fn touch(&self, id: &str) -> Result<(), AppError>;
    /// Revokes the device. `not_found` if absent.
    async fn delete(&self, id: &str) -> Result<(), AppError>;
}
