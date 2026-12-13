//! In-memory `ArtworkStore`: sources are programmed by URL, images are kept as
//! given (no decoding or resizing), and a switch makes every call fail.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Mutex;

use async_trait::async_trait;

use crate::{
    ArtworkError, ArtworkId, ArtworkImage, ArtworkKind, ArtworkStore, StoredArtwork,
    artwork::ARTWORK_ID_LEN,
};

#[derive(Default)]
struct State {
    /// What each URL serves.
    sources: BTreeMap<String, Vec<u8>>,
    stored: BTreeMap<ArtworkId, Vec<u8>>,
    failure: Option<ArtworkError>,
    requested_urls: Vec<String>,
}

#[derive(Default)]
pub struct MemoryArtworkStore(Mutex<State>);

impl MemoryArtworkStore {
    /// Makes `url` serve `bytes` to `store_url`.
    pub fn add_source(&self, url: &str, bytes: &[u8]) {
        self.0
            .lock()
            .unwrap()
            .sources
            .insert(url.to_owned(), bytes.to_vec());
    }

    /// Every following call fails with `error` until `succeed` is called.
    pub fn fail_with(&self, error: ArtworkError) {
        self.0.lock().unwrap().failure = Some(error);
    }

    pub fn succeed(&self) {
        self.0.lock().unwrap().failure = None;
    }

    pub fn len(&self) -> usize {
        self.0.lock().unwrap().stored.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// URLs asked of `store_url`, in order, failed ones included.
    pub fn requested_urls(&self) -> Vec<String> {
        self.0.lock().unwrap().requested_urls.clone()
    }
}

/// Stable, well-formed id; not a cryptographic hash, which the fake does not need.
fn fake_id(bytes: &[u8]) -> ArtworkId {
    let mut hex = String::with_capacity(ARTWORK_ID_LEN);
    for round in 0u8..4 {
        let mut hasher = DefaultHasher::new();
        round.hash(&mut hasher);
        bytes.hash(&mut hasher);
        hex.push_str(&format!("{:016x}", hasher.finish()));
    }
    ArtworkId::parse(&hex).expect("64 hex digits")
}

impl MemoryArtworkStore {
    fn put(&self, bytes: Vec<u8>) -> Result<StoredArtwork, ArtworkError> {
        let mut state = self.0.lock().unwrap();
        if let Some(error) = &state.failure {
            return Err(error.clone());
        }
        let id = fake_id(&bytes);
        state.stored.insert(id.clone(), bytes);
        Ok(StoredArtwork {
            id,
            width: 1,
            height: 1,
        })
    }
}

#[async_trait]
impl ArtworkStore for MemoryArtworkStore {
    async fn store_bytes(
        &self,
        _kind: ArtworkKind,
        bytes: Vec<u8>,
    ) -> Result<StoredArtwork, ArtworkError> {
        self.put(bytes)
    }

    async fn store_url(
        &self,
        _kind: ArtworkKind,
        url: &str,
    ) -> Result<StoredArtwork, ArtworkError> {
        let bytes = {
            let mut state = self.0.lock().unwrap();
            state.requested_urls.push(url.to_owned());
            if let Some(error) = &state.failure {
                return Err(error.clone());
            }
            state.sources.get(url).cloned()
        };
        self.put(bytes.ok_or(ArtworkError::Missing(404))?)
    }

    async fn get(&self, id: &ArtworkId) -> Result<Option<ArtworkImage>, ArtworkError> {
        let state = self.0.lock().unwrap();
        if let Some(error) = &state.failure {
            return Err(error.clone());
        }
        Ok(state.stored.get(id).map(|bytes| ArtworkImage {
            content_type: "image/jpeg",
            bytes: bytes.clone(),
        }))
    }

    async fn exists(&self, id: &ArtworkId) -> Result<bool, ArtworkError> {
        Ok(self.get(id).await?.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn same_bytes_same_id_and_get_returns_them() {
        let store = MemoryArtworkStore::default();
        let a = store
            .store_bytes(ArtworkKind::Poster, vec![1, 2, 3])
            .await
            .unwrap();
        let b = store
            .store_bytes(ArtworkKind::Cover, vec![1, 2, 3])
            .await
            .unwrap();
        assert_eq!(a.id, b.id);
        assert_eq!(store.len(), 1);
        assert_eq!(
            store.get(&a.id).await.unwrap().unwrap().bytes,
            vec![1, 2, 3]
        );
        assert!(store.exists(&a.id).await.unwrap());
    }

    #[tokio::test]
    async fn urls_serve_programmed_bytes_or_404() {
        let store = MemoryArtworkStore::default();
        store.add_source("http://img/a.jpg", b"img");
        assert!(
            store
                .store_url(ArtworkKind::Poster, "http://img/a.jpg")
                .await
                .is_ok()
        );
        assert_eq!(
            store
                .store_url(ArtworkKind::Poster, "http://img/b.jpg")
                .await,
            Err(ArtworkError::Missing(404))
        );
        store.fail_with(ArtworkError::Unreachable("down".into()));
        assert!(
            store
                .store_url(ArtworkKind::Poster, "http://img/a.jpg")
                .await
                .unwrap_err()
                .is_retryable()
        );
        assert_eq!(store.requested_urls().len(), 3);
    }
}
