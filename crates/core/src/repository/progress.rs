use async_trait::async_trait;

use crate::AppError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackProgress {
    pub media_item_id: String,
    pub position_ms: u64,
    pub updated_at_ms: u64,
}

#[async_trait]
pub trait ProgressRepository: Send + Sync {
    async fn get(&self, media_item_id: &str) -> Result<Option<PlaybackProgress>, AppError>;
    /// Creates or replaces the position. `not_found` if the work does not exist.
    async fn save(
        &self,
        media_item_id: &str,
        position_ms: u64,
    ) -> Result<PlaybackProgress, AppError>;
    /// Forgets the position; does nothing if there is none.
    async fn clear(&self, media_item_id: &str) -> Result<(), AppError>;
}
