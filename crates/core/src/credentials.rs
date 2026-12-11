//! Per-source credentials (ADR-0010). Kept apart from `SecretStore`, whose
//! closed `SecretKey` list belongs to the settings (ADR-0008): a source
//! password is addressed by the `credential_ref` stored on the source row.

use std::fmt;

use async_trait::async_trait;

use crate::{SecretError, SecretValue};

/// Key of a source credential in the keyring, the value of
/// `sources.credential_ref`. Never the secret itself (C7).
///
/// Restricted to `[a-z0-9:_-]` so it is a safe keyring attribute and cannot
/// collide with a settings secret (the keyring prefixes it, ADR-0010).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CredentialRef(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("référence d'identifiants invalide : {0:?}")]
pub struct InvalidCredentialRef(pub String);

impl CredentialRef {
    pub const MAX_LEN: usize = 128;

    pub fn new(value: impl Into<String>) -> Result<Self, InvalidCredentialRef> {
        let value = value.into();
        let valid = !value.is_empty()
            && value.len() <= Self::MAX_LEN
            && value
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b':' | b'_' | b'-'));
        if valid {
            Ok(Self(value))
        } else {
            Err(InvalidCredentialRef(value))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CredentialRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Source credential storage port (OS keyring). Absent entries are not errors.
#[async_trait]
pub trait CredentialStore: Send + Sync {
    async fn set(&self, key: &CredentialRef, value: SecretValue) -> Result<(), SecretError>;
    /// Removing an absent entry succeeds.
    async fn clear(&self, key: &CredentialRef) -> Result<(), SecretError>;
    /// Reserved for source providers. Never expose it through a Tauri command
    /// or an HTTP route.
    async fn get(&self, key: &CredentialRef) -> Result<Option<SecretValue>, SecretError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_simple_refs() {
        for ok in ["smb:nas", "source-1", "a_b:c-9"] {
            assert_eq!(CredentialRef::new(ok).unwrap().as_str(), ok);
        }
    }

    #[test]
    fn rejects_unsafe_refs() {
        let long = "a".repeat(CredentialRef::MAX_LEN + 1);
        for bad in ["", "Smb:NAS", "a b", "a/b", "é", long.as_str()] {
            assert!(CredentialRef::new(bad).is_err(), "{bad:?}");
        }
    }
}
