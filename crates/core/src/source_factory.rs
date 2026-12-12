//! Port that turns a stored source into its provider. Providers live in
//! `infra` (local disk, SMB): `SourceService` builds them through this port
//! so core never names an implementation (ADR-0003).

use std::sync::Arc;

use crate::{AppError, CredentialRef, SecretValue, SourceKind, SourceProvider};

/// Where the provider reads the password from.
#[derive(Debug, Clone)]
pub enum ProviderCredential {
    /// Guest access, or a source kind without credentials.
    None,
    /// The keyring entry of a saved source, read at each logon (ADR-0010).
    Stored(CredentialRef),
    /// A password typed in the form and not saved yet: only for the
    /// connection test before saving.
    Typed(SecretValue),
}

pub trait SourceProviderFactory: Send + Sync {
    /// A new, unregistered provider. Never contacts the source: an
    /// unreachable share still gets a provider. Fails on a `location` the
    /// kind cannot read, or a kind this factory does not build (extension).
    fn create(
        &self,
        kind: &SourceKind,
        location: &str,
        credential: ProviderCredential,
    ) -> Result<Arc<dyn SourceProvider>, AppError>;
}
