//! Source management (ARCHITECTURE §9 « Sources », ADR-0010): add, edit,
//! delete and test local folders and SMB shares from the interface, with no
//! file to edit (C7).
//!
//! The only writer of `CredentialStore`: a password goes to the keyring, the
//! source row only keeps its `credential_ref`, and deleting a source clears it.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::time::timeout;

use crate::repository::{CONFLICT, NOT_FOUND, conflict, not_found};
use crate::settings::keyring_app_error;
use crate::{
    AppError, Clock, CredentialRef, CredentialStore, InvalidSmbField, NewSource,
    ProviderCredential, SecretError, SecretValue, SettingsView, SmbField, SmbFields, SmbLocation,
    Source, SourceError, SourceHealth, SourceKind, SourceProviderFactory, SourceRegistry,
    SourceRepository, SourceUpdate,
};

const NAME_MAX: usize = 100;

/// What the form edits, apart from the name. Text fields are sent as typed:
/// Rust validates them and binds each error to its field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum SourceSettings {
    Local {
        path: String,
    },
    Smb {
        host: String,
        /// Text, so « abc » is a field error rather than a refused payload. Empty: 445.
        port: String,
        share: String,
        /// Folder inside the share, `/` separated. Empty: the share root.
        folder: String,
        domain: String,
        /// Empty: guest access.
        user: String,
    },
}

/// A source as typed in the form. The password travels apart, write-only (C7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct SourceDraft {
    pub name: String,
    pub settings: SourceSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum SourceType {
    Local,
    Smb,
    Extension,
}

/// A source as shown in the list. Never holds a password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct SourceView {
    pub id: String,
    pub name: String,
    pub source_type: SourceType,
    /// The form fields, to edit it. `None` for an extension source or a
    /// stored location that no longer parses.
    pub settings: Option<SourceSettings>,
    /// Path, or `\\host\share\folder`.
    pub location_label: String,
    /// A password is stored in the keyring for this source.
    pub has_password: bool,
    /// `None`: no provider registered, so the source is not monitored.
    pub health: Option<SourceHealth>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub last_scan_at_ms: Option<u64>,
    /// Local and SMB sources; an extension manages its own.
    pub editable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum ConnectionStatus {
    /// The source answered.
    Online,
    /// No answer (no network, server down, deadline): nothing is known about
    /// the settings, and saving stays allowed (ARCHITECTURE §9).
    Unverified,
    /// The server answered and refused the credentials.
    CredentialsRefused,
}

/// Result of « tester la connexion ». `field` names the form field to fix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, optional_fields))]
pub struct ConnectionTest {
    pub status: ConnectionStatus,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

/// A draft that passed validation.
struct Valid {
    name: String,
    kind: SourceKind,
    location: String,
    /// SMB with a user: a password is required.
    authenticated: bool,
    smb: Option<SmbLocation>,
}

fn invalid(field: &str, message: &str, suggestion: &str) -> AppError {
    AppError::validation(field, message).with_suggestion(suggestion)
}

const PASSWORD_HINT: &str =
    "Saisissez le mot de passe, ou videz l'utilisateur pour un accès invité.";

fn missing_password() -> AppError {
    invalid("password", "Mot de passe manquant.", PASSWORD_HINT)
}

fn password_to_retype() -> AppError {
    invalid(
        "password",
        "Mot de passe à saisir de nouveau.",
        "Le serveur ou le compte a changé : saisissez le mot de passe de ce compte.",
    )
}

/// Whether `stored` (a source's location) and `draft` log on to the same
/// server with the same account. A stored password is only ever sent there:
/// editing the host or the user must not hand it to another machine.
fn same_account(stored: &str, draft: &SmbLocation) -> bool {
    let eq = |a: &Option<String>, b: &Option<String>| match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (None, None) => true,
        _ => false,
    };
    SmbLocation::parse(stored).is_ok_and(|s| {
        s.host.eq_ignore_ascii_case(&draft.host)
            && s.port == draft.port
            && eq(&s.domain, &draft.domain)
            && eq(&s.user, &draft.user)
    })
}

fn read_only(id: &str) -> AppError {
    AppError::new(
        "read_only",
        format!("La source {id} est fournie par une extension."),
    )
    .with_suggestion("Gérez-la depuis l'écran des extensions.")
}

/// « hôte manquant » → « Hôte manquant. »
fn sentence(reason: &str) -> String {
    let mut chars = reason.chars();
    let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
    format!("{}{}.", first.unwrap_or_default(), chars.as_str())
}

fn smb_error(e: InvalidSmbField) -> AppError {
    let suggestion = match e.field {
        SmbField::Host => {
            "Saisissez le nom ou l'adresse IP du serveur, par exemple nas.local ou 192.168.1.10."
        }
        SmbField::Port => {
            "Un nombre entre 1 et 65535. Laissez vide pour 445, le port SMB standard."
        }
        SmbField::Share => {
            "Saisissez le nom du partage seul, par exemple Media. Un sous-dossier va dans Dossier."
        }
        SmbField::Folder => "Séparez les dossiers par /, sans « . » ni « .. ».",
        SmbField::Domain => "Videz le domaine, ou saisissez aussi un utilisateur.",
        SmbField::User => "Retirez les caractères spéciaux.",
    };
    invalid(e.field.name(), &sentence(e.reason), suggestion)
}

fn validate(draft: &SourceDraft) -> Result<Valid, AppError> {
    let name = draft.name.trim();
    if name.is_empty() {
        return Err(invalid(
            "name",
            "Nom manquant.",
            "Donnez un nom à la source, par exemple « Films ».",
        ));
    }
    if name.chars().count() > NAME_MAX {
        return Err(invalid(
            "name",
            "Nom trop long.",
            &format!("{NAME_MAX} caractères au maximum."),
        ));
    }
    let (kind, location, smb) = match &draft.settings {
        SourceSettings::Local { path } => {
            let path = path.trim();
            let example = "Saisissez le chemin complet du dossier, par exemple /media/films.";
            if path.is_empty() {
                return Err(invalid("path", "Chemin manquant.", example));
            }
            if !Path::new(path).is_absolute() {
                return Err(invalid("path", "Chemin relatif.", example));
            }
            (SourceKind::Local, path.to_owned(), None)
        }
        SourceSettings::Smb {
            host,
            port,
            share,
            folder,
            domain,
            user,
        } => {
            let location = SmbLocation::from_fields(SmbFields {
                host,
                port,
                share,
                folder,
                domain,
                user,
            })
            .map_err(smb_error)?;
            (SourceKind::Smb, location.to_url(), Some(location))
        }
    };
    Ok(Valid {
        name: name.to_owned(),
        kind,
        location,
        authenticated: smb.as_ref().is_some_and(|l| !l.is_guest()),
        smb,
    })
}

/// A typed password, refused when blank: a user never logs on with an empty
/// password (ADR-0010 §4).
fn typed(password: Option<SecretValue>) -> Result<Option<SecretValue>, AppError> {
    match password {
        Some(p) if p.is_empty() => Err(invalid("password", "Mot de passe vide.", PASSWORD_HINT)),
        other => Ok(other),
    }
}

fn keyring_error(e: SecretError) -> AppError {
    // Never a plaintext fallback (ARCHITECTURE §4): the source is not saved.
    keyring_app_error(e)
        .with_field("password")
        .with_suggestion("Sans trousseau, seul un accès invité peut être enregistré.")
}

/// Keyring key of a source: `[a-z0-9:_-]` whatever the id (ADR-0010 §2).
fn credential_ref_for(id: &str) -> CredentialRef {
    let safe: String = format!("source:{id}")
        .chars()
        .map(|c| c.to_ascii_lowercase())
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .take(CredentialRef::MAX_LEN)
        .collect();
    CredentialRef::new(safe).unwrap_or_else(|_| unreachable!("sanitised above, never empty"))
}

fn stored_ref(source: &Source) -> Option<CredentialRef> {
    source
        .credential_ref
        .as_deref()
        .and_then(|r| CredentialRef::new(r).ok())
}

/// The form fields and the label of a stored source, from one parse.
fn describe(source: &Source) -> (Option<SourceSettings>, String) {
    match source.kind {
        SourceKind::Local => (
            Some(SourceSettings::Local {
                path: source.location.clone(),
            }),
            source.location.clone(),
        ),
        SourceKind::Smb => match SmbLocation::parse(&source.location) {
            Ok(l) => {
                let label = l.to_string();
                let settings = SourceSettings::Smb {
                    host: l.host,
                    port: l.port.to_string(),
                    share: l.share,
                    folder: l.folder.join("/"),
                    domain: l.domain.unwrap_or_default(),
                    user: l.user.unwrap_or_default(),
                };
                (Some(settings), label)
            }
            Err(_) => (None, source.location.clone()),
        },
        SourceKind::Extension { .. } => (None, source.location.clone()),
    }
}

struct Inner {
    repo: Arc<dyn SourceRepository>,
    credentials: Arc<dyn CredentialStore>,
    registry: SourceRegistry,
    factory: Arc<dyn SourceProviderFactory>,
    clock: Arc<dyn Clock>,
    settings: SettingsView,
}

#[derive(Clone)]
pub struct SourceService {
    inner: Arc<Inner>,
}

impl SourceService {
    pub fn new(
        repo: Arc<dyn SourceRepository>,
        credentials: Arc<dyn CredentialStore>,
        registry: SourceRegistry,
        factory: Arc<dyn SourceProviderFactory>,
        clock: Arc<dyn Clock>,
        settings: SettingsView,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                repo,
                credentials,
                registry,
                factory,
                clock,
                settings,
            }),
        }
    }

    /// Registers a provider for every stored local folder and SMB share, at
    /// startup. Extension sources are registered by their extension. An
    /// unreadable table or a broken row is logged: the app still starts.
    pub async fn register_stored(&self) {
        match self.inner.repo.list().await {
            Ok(stored) => stored.iter().for_each(|s| self.register(s)),
            Err(e) => eprintln!("cannot load sources: {}", e.message),
        }
    }

    /// Every source, ordered by name, with its last known health. Never
    /// contacts a source: safe on an interface path.
    pub async fn list(&self) -> Result<Vec<SourceView>, AppError> {
        Ok(self
            .inner
            .repo
            .list()
            .await?
            .into_iter()
            .map(|s| self.view(s))
            .collect())
    }

    /// Saves a new source and starts monitoring it. Nothing is contacted: a
    /// source added offline is saved all the same.
    pub async fn create(
        &self,
        draft: SourceDraft,
        password: Option<SecretValue>,
    ) -> Result<SourceView, AppError> {
        let valid = validate(&draft)?;
        let password = match (valid.authenticated, typed(password)?) {
            (true, None) => return Err(missing_password()),
            (true, password) => password,
            (false, _) => None,
        };
        // The row first: its id is only taken once the insert succeeds, so two
        // sources added at the same moment never share a keyring entry.
        let source = self
            .insert_new(valid.kind, valid.name, valid.location, password.is_some())
            .await?;
        if let (Some(password), Some(key)) = (password, stored_ref(&source))
            && let Err(e) = self.store_password(key, password).await
        {
            // Nothing is kept without its password (ARCHITECTURE §4).
            if let Err(undo) = self.inner.repo.delete(&source.id).await {
                eprintln!("cannot remove source {}: {}", source.id, undo.message);
            }
            return Err(e);
        }
        self.register(&source);
        Ok(self.view(source))
    }

    /// Edits a source. The kind is fixed. Without a new password the stored
    /// one is kept; switching to guest access clears it. The provider is
    /// registered again, so a corrected password or address applies at once.
    pub async fn update(
        &self,
        id: &str,
        draft: SourceDraft,
        password: Option<SecretValue>,
    ) -> Result<SourceView, AppError> {
        let current = self.editable(id).await?;
        let valid = validate(&draft)?;
        if valid.kind != current.kind {
            return Err(invalid(
                "kind",
                "Le type d'une source ne change pas.",
                "Supprimez la source, puis ajoutez-en une nouvelle.",
            ));
        }
        let old = stored_ref(&current);
        let mut written = None;
        let credential = match (valid.authenticated, typed(password)?) {
            (true, Some(password)) => {
                let key = old.clone().unwrap_or_else(|| credential_ref_for(id));
                let key = self.store_password(key, password).await?;
                written = Some(key.clone());
                Some(key)
            }
            (true, None) => {
                let old = old.clone().ok_or_else(missing_password)?;
                if !valid
                    .smb
                    .as_ref()
                    .is_some_and(|l| same_account(&current.location, l))
                {
                    return Err(password_to_retype());
                }
                Some(old)
            }
            (false, _) => None,
        };
        let updated = self
            .inner
            .repo
            .update(
                id,
                SourceUpdate {
                    name: valid.name,
                    location: valid.location,
                    credential_ref: credential.as_ref().map(|c| c.as_str().to_owned()),
                },
            )
            .await;
        let updated = match updated {
            Ok(updated) => updated,
            Err(e) => {
                // An entry this call created, or one whose source is gone, would
                // never be cleared. A replaced one stays: the source still uses it.
                if let Some(key) = &written
                    && (old.is_none() || e.code == NOT_FOUND)
                {
                    self.clear_credential(key).await;
                }
                return Err(e);
            }
        };
        if credential.is_none()
            && let Some(old) = &old
        {
            self.clear_credential(old).await;
        }
        // A rename keeps the provider, its circuit and its health: only a new
        // address or credential entry needs a new one (C6, ADR-0010 §7). A new
        // password in the same entry is read at the next logon anyway.
        if updated.location != current.location || updated.credential_ref != current.credential_ref
        {
            self.register(&updated);
        }
        Ok(self.view(updated))
    }

    /// Removes the source, its files and its keyring entry.
    pub async fn delete(&self, id: &str) -> Result<(), AppError> {
        let current = self.editable(id).await?;
        self.inner.repo.delete(id).await?;
        self.inner.registry.unregister(id);
        if let Some(key) = stored_ref(&current) {
            self.clear_credential(&key).await;
        }
        Ok(())
    }

    /// « Tester la connexion » on the form as typed, before saving. Only an
    /// invalid field is an error: a source that does not answer is
    /// `Unverified`, never a reason to refuse saving (ARCHITECTURE §9).
    ///
    /// `SourceProvider::health` first. If it says `Unreachable`, the first
    /// listed item tells refused credentials from an outage, which `health`
    /// cannot (ADR-0010). The SMB provider remembers a refused password, so
    /// that second call does not cost a second failed logon.
    pub async fn test(
        &self,
        draft: SourceDraft,
        password: Option<SecretValue>,
        source_id: Option<&str>,
    ) -> Result<ConnectionTest, AppError> {
        let valid = validate(&draft)?;
        let credential = if !valid.authenticated {
            ProviderCredential::None
        } else if let Some(password) = typed(password)? {
            ProviderCredential::Typed(password)
        } else {
            let saved = match source_id {
                Some(id) => self.inner.repo.get(id).await?,
                None => None,
            };
            let key = saved
                .as_ref()
                .and_then(stored_ref)
                .ok_or_else(missing_password)?;
            // Same rule as `update`: the stored password only goes to its own account.
            let same = saved
                .as_ref()
                .zip(valid.smb.as_ref())
                .is_some_and(|(saved, l)| {
                    saved.kind == SourceKind::Smb && same_account(&saved.location, l)
                });
            if !same {
                return Err(password_to_retype());
            }
            ProviderCredential::Stored(key)
        };
        let provider = self
            .inner
            .factory
            .create(&valid.kind, &valid.location, credential)?;
        let deadline = self.deadline();

        let unverified = |reason: String| {
            ConnectionTest {
            status: ConnectionStatus::Unverified,
            message: sentence(&reason),
            field: None,
            suggestion: Some(
                "Vérifiez le réseau et l'adresse. Vous pouvez enregistrer la source : son état sera suivi."
                    .into(),
            ),
        }
        };
        match timeout(deadline, provider.health()).await {
            Ok(SourceHealth::Online | SourceHealth::Slow) => return Ok(online()),
            // A second full deadline would double the wait for nothing.
            Err(_) => return Ok(unverified(SourceError::Timeout.to_string())),
            Ok(SourceHealth::Unreachable) => {}
        }
        let first = timeout(deadline, async { provider.enumerate().next().await }).await;
        Ok(match first {
            Ok(Some(Err(SourceError::CredentialsRefused))) => refused(valid.authenticated),
            Ok(Some(Err(e))) => unverified(e.to_string()),
            // The probe failed but the listing answered: the source is back.
            Ok(Some(Ok(_)) | None) => online(),
            Err(_) => unverified(SourceError::Timeout.to_string()),
        })
    }

    fn deadline(&self) -> Duration {
        Duration::from_millis(u64::from(self.inner.settings.current().network_timeout_ms))
    }

    async fn editable(&self, id: &str) -> Result<Source, AppError> {
        let source = self
            .inner
            .repo
            .get(id)
            .await?
            .ok_or_else(|| not_found("Source", id))?;
        if let SourceKind::Extension { .. } = source.kind {
            return Err(read_only(id));
        }
        Ok(source)
    }

    /// Inserts a new source as `source-<ms>`, with a suffix when that id is
    /// taken. The insert itself claims the id, so two sources added in the
    /// same millisecond get two ids. With `password`, `credential_ref` names
    /// the keyring entry the caller writes next.
    async fn insert_new(
        &self,
        kind: SourceKind,
        name: String,
        location: String,
        password: bool,
    ) -> Result<Source, AppError> {
        let base = format!("source-{}", self.inner.clock.now_ms());
        for n in 1..=100 {
            let id = if n == 1 {
                base.clone()
            } else {
                format!("{base}-{n}")
            };
            let inserted = self
                .inner
                .repo
                .insert(NewSource {
                    credential_ref: password.then(|| credential_ref_for(&id).as_str().to_owned()),
                    id,
                    kind: kind.clone(),
                    name: name.clone(),
                    location: location.clone(),
                })
                .await;
            match inserted {
                Err(e) if e.code == CONFLICT => continue,
                other => return other,
            }
        }
        Err(conflict("Source", &base))
    }

    /// Registers (or replaces) the source's provider. A source whose
    /// provider cannot be built stays saved, shown as not monitored.
    fn register(&self, source: &Source) {
        if let SourceKind::Extension { .. } = source.kind {
            return;
        }
        let credential = stored_ref(source).map_or(ProviderCredential::None, |key| {
            ProviderCredential::Stored(key)
        });
        match self
            .inner
            .factory
            .create(&source.kind, &source.location, credential)
        {
            Ok(provider) => self.inner.registry.register(source.id.clone(), provider),
            Err(e) => {
                self.inner.registry.unregister(&source.id);
                eprintln!("source {}: no provider: {}", source.id, e.message);
            }
        }
    }

    async fn store_password(
        &self,
        key: CredentialRef,
        password: SecretValue,
    ) -> Result<CredentialRef, AppError> {
        self.inner
            .credentials
            .set(&key, password)
            .await
            .map_err(keyring_error)?;
        Ok(key)
    }

    /// A stale entry left behind is only an unused keyring item: logged,
    /// never a reason to fail the operation that already succeeded.
    async fn clear_credential(&self, key: &CredentialRef) {
        if let Err(e) = self.inner.credentials.clear(key).await {
            eprintln!("cannot clear credential {key}: {e}");
        }
    }

    fn view(&self, source: Source) -> SourceView {
        let (settings, location_label) = describe(&source);
        let (source_type, editable) = match source.kind {
            SourceKind::Local => (SourceType::Local, true),
            SourceKind::Smb => (SourceType::Smb, true),
            SourceKind::Extension { .. } => (SourceType::Extension, false),
        };
        SourceView {
            health: self.inner.registry.health(&source.id),
            has_password: source.credential_ref.is_some(),
            id: source.id,
            name: source.name,
            source_type,
            settings,
            location_label,
            last_scan_at_ms: source.last_scan_at_ms,
            editable,
        }
    }
}

fn online() -> ConnectionTest {
    ConnectionTest {
        status: ConnectionStatus::Online,
        message: "Connexion réussie.".into(),
        field: None,
        suggestion: None,
    }
}

fn refused(authenticated: bool) -> ConnectionTest {
    let (field, message, suggestion) = if authenticated {
        (
            "password",
            "Identifiants refusés par le serveur.",
            "Vérifiez l'utilisateur, le domaine et le mot de passe.",
        )
    } else {
        (
            "user",
            "Accès invité refusé par le serveur.",
            "Saisissez un utilisateur et son mot de passe.",
        )
    };
    ConnectionTest {
        status: ConnectionStatus::CredentialsRefused,
        message: message.into(),
        field: Some(field.into()),
        suggestion: Some(suggestion.into()),
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use futures_util::stream::{self, BoxStream};

    use super::*;
    use crate::testing::{
        ManualClock, MemoryCredentialStore, MemoryRepositories, MemorySourceProvider,
        MemorySourceProviderFactory, RecordingUiBridge,
    };
    use crate::{
        EntryRef, EventBus, ExtensionRepository, ExtensionStatus, HealthPolicy, NewExtension,
        PlaybackLocator, Settings, SourceEntry, SourceProvider,
    };

    const TIMEOUT_MS: u32 = 5_000;

    struct Fixture {
        service: SourceService,
        memory: MemoryRepositories,
        repo: Arc<dyn SourceRepository>,
        extensions: Arc<dyn ExtensionRepository>,
        credentials: Arc<MemoryCredentialStore>,
        registry: SourceRegistry,
        factory: Arc<MemorySourceProviderFactory>,
    }

    fn fixture() -> Fixture {
        let clock = Arc::new(ManualClock::new(1_000));
        let memory = MemoryRepositories::new(clock.clone());
        let repos = memory.repositories();
        let repo = repos.sources;
        let credentials = Arc::new(MemoryCredentialStore::default());
        let settings = SettingsView::fixed(Settings {
            network_timeout_ms: TIMEOUT_MS,
            ..Settings::default()
        });
        let registry = SourceRegistry::new(
            settings.clone(),
            EventBus::new(),
            Arc::new(RecordingUiBridge::default()),
            HealthPolicy::default(),
        );
        let factory = Arc::new(MemorySourceProviderFactory::default());
        let service = SourceService::new(
            repo.clone(),
            credentials.clone(),
            registry.clone(),
            factory.clone(),
            clock,
            settings,
        );
        Fixture {
            service,
            memory,
            repo,
            extensions: repos.extensions,
            credentials,
            registry,
            factory,
        }
    }

    fn local(name: &str, path: &str) -> SourceDraft {
        SourceDraft {
            name: name.into(),
            settings: SourceSettings::Local { path: path.into() },
        }
    }

    fn smb(user: &str) -> SourceDraft {
        SourceDraft {
            name: "NAS".into(),
            settings: SourceSettings::Smb {
                host: "nas".into(),
                port: String::new(),
                share: "Media".into(),
                folder: "Films".into(),
                domain: String::new(),
                user: user.into(),
            },
        }
    }

    fn with_smb(draft: &SourceDraft, edit: impl FnOnce(&mut [&mut String; 6])) -> SourceDraft {
        let mut draft = draft.clone();
        if let SourceSettings::Smb {
            host,
            port,
            share,
            folder,
            domain,
            user,
        } = &mut draft.settings
        {
            edit(&mut [host, port, share, folder, domain, user]);
        }
        draft
    }

    fn secret(s: &str) -> Option<SecretValue> {
        Some(SecretValue::new(s))
    }

    fn field(result: Result<impl std::fmt::Debug, AppError>) -> Option<String> {
        result.unwrap_err().field
    }

    #[tokio::test]
    async fn each_invalid_field_is_named() {
        let f = fixture();
        let s = &f.service;
        let base = smb("");
        let cases = [
            (local(" ", "/media"), "name"),
            (local(&"x".repeat(NAME_MAX + 1), "/media"), "name"),
            (local("Films", ""), "path"),
            (local("Films", "media/films"), "path"),
            (with_smb(&base, |f| f[0].clear()), "host"),
            (with_smb(&base, |f| *f[1] = "abc".into()), "port"),
            (with_smb(&base, |f| f[2].clear()), "share"),
            (with_smb(&base, |f| *f[3] = "../x".into()), "folder"),
            (with_smb(&base, |f| *f[4] = "WORK".into()), "domain"),
        ];
        for (draft, expected) in cases {
            let err = s.create(draft.clone(), None).await.unwrap_err();
            assert_eq!(err.code, "validation");
            assert_eq!(err.field.as_deref(), Some(expected), "{draft:?}");
            assert!(err.suggestion.is_some());
            assert_eq!(
                field(s.test(draft, None, None).await).as_deref(),
                Some(expected)
            );
        }
        assert!(f.repo.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_local_folder_is_saved_and_monitored() {
        let f = fixture();
        let view = f
            .service
            .create(local(" Films ", "/media/films"), None)
            .await
            .unwrap();
        assert_eq!(view.id, "source-1000");
        assert_eq!(view.name, "Films");
        assert_eq!(view.source_type, SourceType::Local);
        assert_eq!(view.location_label, "/media/films");
        assert_eq!(view.health, Some(SourceHealth::Online));
        assert!(f.registry.provider("source-1000").is_some());

        // Same millisecond: another id.
        let second = f.service.create(local("B", "/b"), None).await.unwrap();
        assert_eq!(second.id, "source-1000-2");
    }

    #[tokio::test]
    async fn an_authenticated_share_needs_a_password_kept_in_the_keyring() {
        let f = fixture();
        assert_eq!(
            field(f.service.create(smb("bob"), None).await).as_deref(),
            Some("password")
        );
        assert_eq!(
            field(f.service.create(smb("bob"), secret("  ")).await).as_deref(),
            Some("password")
        );

        let view = f
            .service
            .create(smb("bob"), secret("s3cret"))
            .await
            .unwrap();
        assert!(view.has_password);
        assert_eq!(view.location_label, "\\\\nas\\Media\\Films");
        let stored = f.repo.get(&view.id).await.unwrap().unwrap();
        assert_eq!(stored.location, "smb://bob@nas/Media/Films");
        assert_eq!(stored.credential_ref.as_deref(), Some("source:source-1000"));
        assert_eq!(
            f.credentials
                .stored(credential_ref_for(&view.id))
                .as_deref(),
            Some("s3cret")
        );
        // The provider reads it from the keyring, never gets the value.
        assert!(matches!(
            f.factory.requests().last().unwrap().2,
            ProviderCredential::Stored(ref r) if r.as_str() == "source:source-1000"
        ));
        assert_eq!(
            view.settings,
            Some(SourceSettings::Smb {
                host: "nas".into(),
                port: "445".into(),
                share: "Media".into(),
                folder: "Films".into(),
                domain: String::new(),
                user: "bob".into(),
            })
        );
    }

    #[tokio::test]
    async fn without_a_keyring_nothing_is_saved() {
        let f = fixture();
        f.credentials.set_unavailable(true);
        let err = f
            .service
            .create(smb("bob"), secret("s3cret"))
            .await
            .unwrap_err();
        assert_eq!(err.code, "secret_keyring_unavailable");
        assert_eq!(err.field.as_deref(), Some("password"));
        assert!(f.repo.list().await.unwrap().is_empty());
        // A guest share needs no keyring.
        f.service.create(smb(""), None).await.unwrap();
    }

    #[tokio::test]
    async fn editing_keeps_replaces_or_clears_the_password() {
        let f = fixture();
        let id = f
            .service
            .create(smb("bob"), secret("one"))
            .await
            .unwrap()
            .id;
        let key = credential_ref_for(&id);

        let renamed = SourceDraft {
            name: "Salon".into(),
            ..smb("bob")
        };
        let view = f.service.update(&id, renamed, None).await.unwrap();
        assert_eq!(view.name, "Salon");
        assert_eq!(f.credentials.stored(&key).as_deref(), Some("one"));

        f.service
            .update(&id, smb("bob"), secret("two"))
            .await
            .unwrap();
        assert_eq!(f.credentials.stored(&key).as_deref(), Some("two"));

        let view = f.service.update(&id, smb(""), None).await.unwrap();
        assert!(!view.has_password);
        assert_eq!(f.credentials.stored(&key), None);
        // Back to a user: a password is needed again.
        assert_eq!(
            field(f.service.update(&id, smb("bob"), None).await).as_deref(),
            Some("password")
        );
        assert_eq!(
            field(f.service.update(&id, local("x", "/x"), None).await).as_deref(),
            Some("kind")
        );
    }

    #[tokio::test]
    async fn an_edit_registers_a_new_provider() {
        let f = fixture();
        let id = f.service.create(smb(""), None).await.unwrap().id;
        let down = Arc::new(MemorySourceProvider::default());
        down.set_unreachable(true);
        f.factory.set("smb://nas2/Media/Films", down);
        let moved = with_smb(&smb(""), |f| *f[0] = "nas2".into());
        f.service.update(&id, moved, None).await.unwrap();
        let provider = f.registry.provider(&id).unwrap();
        assert!(provider.enumerate().next().await.unwrap().is_err());
    }

    #[tokio::test]
    async fn a_stored_password_never_goes_to_another_server_or_account() {
        let f = fixture();
        let id = f
            .service
            .create(smb("bob"), secret("one"))
            .await
            .unwrap()
            .id;
        let moved = with_smb(&smb("bob"), |f| *f[0] = "other-host".into());
        let alice = smb("alice");
        let in_domain = with_smb(&smb("bob"), |f| *f[4] = "WORK".into());
        for draft in [moved.clone(), alice, in_domain] {
            let err = f
                .service
                .update(&id, draft.clone(), None)
                .await
                .unwrap_err();
            assert_eq!(err.field.as_deref(), Some("password"), "{draft:?}");
            let err = f.service.test(draft, None, Some(&id)).await.unwrap_err();
            assert_eq!(err.field.as_deref(), Some("password"));
        }
        // Same account, other case: kept. A typed password is accepted anywhere.
        let same = with_smb(&smb("BOB"), |f| *f[0] = "NAS".into());
        f.service.update(&id, same, None).await.unwrap();
        f.service.update(&id, moved, secret("two")).await.unwrap();
    }

    #[tokio::test]
    async fn a_rename_keeps_the_provider_and_its_health() {
        let f = fixture();
        let id = f.service.create(smb(""), None).await.unwrap().id;
        let created = f.factory.requests().len();
        let renamed = SourceDraft {
            name: "Salon".into(),
            ..smb("")
        };
        f.service.update(&id, renamed, None).await.unwrap();
        assert_eq!(f.factory.requests().len(), created);

        let moved = with_smb(&smb(""), |f| *f[3] = "Séries".into());
        f.service.update(&id, moved, None).await.unwrap();
        assert_eq!(f.factory.requests().len(), created + 1);
    }

    #[tokio::test]
    async fn a_taken_id_is_skipped_before_any_keyring_write() {
        let f = fixture();
        f.repo
            .insert(NewSource {
                id: "source-1000".into(),
                kind: SourceKind::Local,
                name: "A".into(),
                location: "/a".into(),
                credential_ref: Some("source:source-1000".into()),
            })
            .await
            .unwrap();
        f.credentials
            .set(
                &credential_ref_for("source-1000"),
                SecretValue::new("theirs"),
            )
            .await
            .unwrap();
        let view = f.service.create(smb("bob"), secret("mine")).await.unwrap();
        assert_eq!(view.id, "source-1000-2");
        assert_eq!(
            f.credentials
                .stored(credential_ref_for("source-1000"))
                .as_deref(),
            Some("theirs")
        );
    }

    #[tokio::test]
    async fn a_failed_edit_leaves_no_new_keyring_entry() {
        let f = fixture();
        let id = f.service.create(smb(""), None).await.unwrap().id;
        f.memory.set_fail_writes(true);
        assert!(
            f.service
                .update(&id, smb("bob"), secret("pw"))
                .await
                .is_err()
        );
        assert_eq!(f.credentials.stored(credential_ref_for(&id)), None);
    }

    #[tokio::test]
    async fn deleting_clears_the_keyring_and_stops_monitoring() {
        let f = fixture();
        let id = f
            .service
            .create(smb("bob"), secret("one"))
            .await
            .unwrap()
            .id;
        f.service.delete(&id).await.unwrap();
        assert!(f.repo.get(&id).await.unwrap().is_none());
        assert!(f.registry.provider(&id).is_none());
        assert_eq!(f.credentials.stored(credential_ref_for(&id)), None);
        assert_eq!(f.service.delete(&id).await.unwrap_err().code, "not_found");
    }

    #[tokio::test]
    async fn extension_sources_are_listed_read_only() {
        let f = fixture();
        f.extensions
            .save(NewExtension {
                id: "radio".into(),
                name: "Radio".into(),
                version: "1.0.0".into(),
                enabled: true,
                granted_permissions: serde_json::json!({}),
                status: ExtensionStatus::Enabled,
            })
            .await
            .unwrap();
        f.repo
            .insert(NewSource {
                id: "ext".into(),
                kind: SourceKind::Extension {
                    extension_id: "radio".into(),
                },
                name: "Radio".into(),
                location: "radio://".into(),
                credential_ref: None,
            })
            .await
            .unwrap();
        f.service.register_stored().await;
        let views = f.service.list().await.unwrap();
        assert_eq!(views[0].source_type, SourceType::Extension);
        assert!(!views[0].editable);
        assert_eq!(views[0].settings, None);
        // Registered by its extension, never through the factory.
        assert!(f.factory.requests().is_empty());
        assert_eq!(f.service.delete("ext").await.unwrap_err().code, "read_only");
        assert_eq!(
            f.service
                .update("ext", local("x", "/x"), None)
                .await
                .unwrap_err()
                .code,
            "read_only"
        );
    }

    #[tokio::test]
    async fn stored_local_and_smb_sources_are_registered_at_startup() {
        let f = fixture();
        for (id, kind, location, credential_ref) in [
            ("films", SourceKind::Local, "/media/films", None),
            (
                "nas",
                SourceKind::Smb,
                "smb://bob@nas/Media",
                Some("source:nas"),
            ),
        ] {
            f.repo
                .insert(NewSource {
                    id: id.into(),
                    kind,
                    name: id.into(),
                    location: location.into(),
                    credential_ref: credential_ref.map(Into::into),
                })
                .await
                .unwrap();
        }
        f.service.register_stored().await;
        assert!(f.registry.provider("films").is_some());
        assert!(f.registry.provider("nas").is_some());
        let views = f.service.list().await.unwrap();
        assert!(views.iter().all(|v| v.health == Some(SourceHealth::Online)));
    }

    #[tokio::test]
    async fn a_reachable_source_tests_online() {
        let f = fixture();
        let result = f.service.test(smb(""), None, None).await.unwrap();
        assert_eq!(result.status, ConnectionStatus::Online);
        // Tested, not saved.
        assert!(f.repo.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_unreachable_source_is_unverified_and_can_still_be_saved() {
        let f = fixture();
        let down = Arc::new(MemorySourceProvider::default());
        down.set_unreachable(true);
        f.factory.set("smb://nas/Media/Films", down);
        let result = f.service.test(smb(""), None, None).await.unwrap();
        assert_eq!(result.status, ConnectionStatus::Unverified);
        assert_eq!(result.field, None);
        assert!(result.message.starts_with("Source injoignable"));
        f.service.create(smb(""), None).await.unwrap();
    }

    #[tokio::test]
    async fn refused_credentials_point_at_the_password_or_the_user() {
        let f = fixture();
        let refusing = Arc::new(MemorySourceProvider::default());
        refusing.refuse_credentials(true);
        f.factory.set("smb://bob@nas/Media/Films", refusing.clone());
        f.factory.set("smb://nas/Media/Films", refusing);

        let result = f
            .service
            .test(smb("bob"), secret("wrong"), None)
            .await
            .unwrap();
        assert_eq!(result.status, ConnectionStatus::CredentialsRefused);
        assert_eq!(result.field.as_deref(), Some("password"));
        assert!(matches!(
            f.factory.requests().last().unwrap().2,
            ProviderCredential::Typed(ref p) if p.expose() == "wrong"
        ));

        let guest = f.service.test(smb(""), None, None).await.unwrap();
        assert_eq!(guest.field.as_deref(), Some("user"));
    }

    #[tokio::test]
    async fn an_edit_is_tested_with_the_stored_password_unless_a_new_one_is_typed() {
        let f = fixture();
        assert_eq!(
            field(f.service.test(smb("bob"), None, None).await).as_deref(),
            Some("password")
        );
        let id = f
            .service
            .create(smb("bob"), secret("one"))
            .await
            .unwrap()
            .id;
        f.service.test(smb("bob"), None, Some(&id)).await.unwrap();
        assert!(matches!(
            f.factory.requests().last().unwrap().2,
            ProviderCredential::Stored(_)
        ));
    }

    /// Never answers.
    struct Frozen;

    #[async_trait]
    impl SourceProvider for Frozen {
        async fn health(&self) -> SourceHealth {
            std::future::pending().await
        }
        fn enumerate(&self) -> BoxStream<'_, Result<SourceEntry, SourceError>> {
            stream::pending().boxed()
        }
        async fn locate(&self, _: &EntryRef) -> Result<PlaybackLocator, SourceError> {
            std::future::pending().await
        }
        async fn read_at(&self, _: &EntryRef, _: u64, _: &mut [u8]) -> Result<usize, SourceError> {
            std::future::pending().await
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_frozen_source_is_unverified_after_one_deadline() {
        let f = fixture();
        f.factory.set("/media/films", Arc::new(Frozen));
        let started = tokio::time::Instant::now();
        let result = f
            .service
            .test(local("Films", "/media/films"), None, None)
            .await
            .unwrap();
        assert_eq!(result.status, ConnectionStatus::Unverified);
        assert_eq!(
            started.elapsed(),
            Duration::from_millis(u64::from(TIMEOUT_MS))
        );
    }
}
