use om_core::testing::MemoryCredentialStore;
use om_core::{CredentialRef, CredentialStore, SecretError, SecretValue};

fn key(s: &str) -> CredentialRef {
    CredentialRef::new(s).unwrap()
}

#[tokio::test]
async fn set_get_clear_roundtrip() {
    let store = MemoryCredentialStore::default();
    let nas = key("smb:nas");
    assert!(store.get(&nas).await.unwrap().is_none());

    store.set(&nas, SecretValue::new("secret")).await.unwrap();
    assert_eq!(store.get(&nas).await.unwrap().unwrap().expose(), "secret");
    assert!(store.get(&key("smb:other")).await.unwrap().is_none());

    store.clear(&nas).await.unwrap();
    store.clear(&nas).await.unwrap();
    assert!(store.get(&nas).await.unwrap().is_none());
    assert_eq!(store.calls(), 7);
}

#[tokio::test]
async fn locked_and_unavailable_keyring_fail_explicitly() {
    let store = MemoryCredentialStore::with(&[("smb:nas", "secret")]);
    store.set_locked(true);
    assert_eq!(store.get(&key("smb:nas")).await, Err(SecretError::Locked));
    store.set_locked(false);
    store.set_unavailable(true);
    assert!(matches!(
        store.set(&key("smb:nas"), SecretValue::new("x")).await,
        Err(SecretError::Unavailable(_))
    ));
    assert_eq!(store.stored(&key("smb:nas")).as_deref(), Some("secret"));
}
