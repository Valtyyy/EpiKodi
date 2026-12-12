//! `SourceProviderFactory` over the real providers: local folders and SMB shares.

use std::sync::Arc;

use async_trait::async_trait;
use om_core::{
    AppError, CredentialRef, CredentialStore, ProviderCredential, SecretError, SecretValue,
    SmbLocation, SourceKind, SourceProvider, SourceProviderFactory,
};
use tokio::sync::Semaphore;

use crate::{LocalFolderProvider, SmbSourceProvider};

pub struct DefaultSourceProviderFactory {
    credentials: Arc<dyn CredentialStore>,
    /// Shared by every local walk: bounded by the scan parallelism.
    walk_permits: Arc<Semaphore>,
}

impl DefaultSourceProviderFactory {
    pub fn new(credentials: Arc<dyn CredentialStore>, walk_permits: Arc<Semaphore>) -> Self {
        Self {
            credentials,
            walk_permits,
        }
    }
}

impl SourceProviderFactory for DefaultSourceProviderFactory {
    fn create(
        &self,
        kind: &SourceKind,
        location: &str,
        credential: ProviderCredential,
    ) -> Result<Arc<dyn SourceProvider>, AppError> {
        match kind {
            SourceKind::Local => Ok(Arc::new(LocalFolderProvider::new(
                location,
                Arc::clone(&self.walk_permits),
            ))),
            SourceKind::Smb => {
                let location = SmbLocation::parse(location)
                    .map_err(|e| AppError::new("invalid_location", e.to_string()))?;
                let (key, store) = match credential {
                    ProviderCredential::None => (None, Arc::clone(&self.credentials)),
                    ProviderCredential::Stored(key) => (Some(key), Arc::clone(&self.credentials)),
                    ProviderCredential::Typed(password) => (
                        Some(typed_key()),
                        Arc::new(TypedCredential(password)) as Arc<dyn CredentialStore>,
                    ),
                };
                Ok(Arc::new(SmbSourceProvider::new(location, key, store)))
            }
            SourceKind::Extension { extension_id } => Err(AppError::new(
                "unsupported",
                format!("la source est fournie par l'extension {extension_id}"),
            )),
        }
    }
}

fn typed_key() -> CredentialRef {
    CredentialRef::new("typed").unwrap_or_else(|_| unreachable!("valid constant"))
}

/// A password typed in the form, for the connection test before saving: the
/// provider reads it like a keyring entry, and nothing is written anywhere.
struct TypedCredential(SecretValue);

#[async_trait]
impl CredentialStore for TypedCredential {
    async fn set(&self, _: &CredentialRef, _: SecretValue) -> Result<(), SecretError> {
        Err(SecretError::Unavailable("lecture seule".into()))
    }

    async fn clear(&self, _: &CredentialRef) -> Result<(), SecretError> {
        Err(SecretError::Unavailable("lecture seule".into()))
    }

    async fn get(&self, _: &CredentialRef) -> Result<Option<SecretValue>, SecretError> {
        Ok(Some(self.0.clone()))
    }
}

#[cfg(test)]
mod tests {
    use om_core::SourceHealth;
    use om_core::testing::MemoryCredentialStore;

    use super::*;

    fn factory() -> DefaultSourceProviderFactory {
        DefaultSourceProviderFactory::new(
            Arc::new(MemoryCredentialStore::default()),
            Arc::new(Semaphore::new(1)),
        )
    }

    #[tokio::test]
    async fn builds_a_local_provider() {
        let dir = tempfile::tempdir().unwrap();
        let provider = factory()
            .create(
                &SourceKind::Local,
                dir.path().to_str().unwrap(),
                ProviderCredential::None,
            )
            .unwrap();
        assert_eq!(provider.health().await, SourceHealth::Online);
    }

    #[test]
    fn refuses_a_bad_smb_location_and_extension_sources() {
        let f = factory();
        let err = f
            .create(&SourceKind::Smb, "smb://nas", ProviderCredential::None)
            .err()
            .unwrap();
        assert_eq!(err.code, "invalid_location");
        assert!(
            f.create(
                &SourceKind::Smb,
                "smb://bob@nas/s",
                ProviderCredential::None
            )
            .is_ok()
        );
        let ext = SourceKind::Extension {
            extension_id: "radio".into(),
        };
        assert_eq!(
            f.create(&ext, "x", ProviderCredential::None)
                .err()
                .unwrap()
                .code,
            "unsupported"
        );
    }

    #[tokio::test]
    async fn a_typed_password_is_only_read_never_stored() {
        let store = TypedCredential(SecretValue::new("s3cret"));
        let key = typed_key();
        assert_eq!(store.get(&key).await.unwrap().unwrap().expose(), "s3cret");
        assert!(store.set(&key, SecretValue::new("x")).await.is_err());
    }
}
