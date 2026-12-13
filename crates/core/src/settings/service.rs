//! Validates, persists and broadcasts settings changes.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use tokio::sync::{Mutex as AsyncMutex, watch};

use super::catalog::Settings;
use super::model::{
    ApplyMoment, SettingEntry, SettingSource, SettingValue, SettingWarning, SettingsPatch,
    SettingsSnapshot,
};
use super::view::SettingsView;
use crate::{
    AppError, SecretError, SecretKey, SecretSource, SecretState, SecretStatus, SecretStore,
    SecretValue,
};

/// Persistence port. Values are the JSON encoding of a [`SettingValue`].
#[async_trait]
pub trait SettingsRepository: Send + Sync {
    async fn load_all(&self) -> Result<Vec<(String, String)>, AppError>;
    /// Writes every entry or none: a failure must leave storage unchanged.
    async fn save_many(&self, entries: &[(String, String)]) -> Result<(), AppError>;

    async fn save(&self, key: &str, raw_json: &str) -> Result<(), AppError> {
        self.save_many(&[(key.to_owned(), raw_json.to_owned())])
            .await
    }
}

/// Process environment, behind a port so `core` does no ambient I/O.
pub trait Environment: Send + Sync {
    fn var(&self, name: &str) -> Option<String>;
}

/// `network.timeout_ms` becomes `OPEN_MOSAIK_NETWORK_TIMEOUT_MS`.
pub fn env_var_name(key: &str) -> String {
    format!("OPEN_MOSAIK_{}", key.to_uppercase().replace('.', "_"))
}

/// How each setting was resolved, for the settings screen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsMeta {
    pub sources: BTreeMap<String, SettingSource>,
    /// Key to human-readable reason, for settings the environment imposes.
    pub locks: BTreeMap<String, String>,
    pub warnings: Vec<SettingWarning>,
}

impl SettingsMeta {
    pub fn source(&self, key: &str) -> SettingSource {
        self.sources
            .get(key)
            .copied()
            .unwrap_or(SettingSource::Default)
    }

    pub fn locked_reason(&self, key: &str) -> Option<&str> {
        self.locks.get(key).map(String::as_str)
    }
}

#[derive(Clone)]
pub struct SettingsService {
    repo: Arc<dyn SettingsRepository>,
    env: Arc<dyn Environment>,
    secrets: Arc<dyn SecretStore>,
    tx: Arc<watch::Sender<Arc<Settings>>>,
    /// Bumped on every secret written or cleared, so a consumer (the
    /// enrichment queue) resumes without polling the keyring.
    secrets_revision: Arc<watch::Sender<u64>>,
    meta: Arc<Mutex<SettingsMeta>>,
    // Serialises updates so two concurrent patches cannot overwrite each other.
    write_lock: Arc<AsyncMutex<()>>,
}

impl SettingsService {
    /// Resolves env > stored > default per key. Never fails: an unreadable
    /// repository or an invalid value falls back to the next level and is
    /// reported in the warnings, because a bad setting must not stop the app
    /// from starting (and thus from letting the user fix it).
    pub async fn load(
        repo: Arc<dyn SettingsRepository>,
        env: Arc<dyn Environment>,
        secrets: Arc<dyn SecretStore>,
    ) -> Self {
        Self::load_with_warnings(repo, env, secrets, Vec::new()).await
    }

    /// Like [`load`](Self::load), for a caller that already knows about a
    /// problem (e.g. it had to fall back to a throw-away repository).
    pub async fn load_with_warnings(
        repo: Arc<dyn SettingsRepository>,
        env: Arc<dyn Environment>,
        secrets: Arc<dyn SecretStore>,
        initial_warnings: Vec<SettingWarning>,
    ) -> Self {
        let mut meta = SettingsMeta {
            warnings: initial_warnings,
            ..SettingsMeta::default()
        };
        let stored: BTreeMap<String, String> = match repo.load_all().await {
            Ok(rows) => rows.into_iter().collect(),
            Err(_) => {
                meta.warnings.push(SettingWarning {
                    key: "storage".into(),
                    message:
                        "Les réglages enregistrés sont illisibles : valeurs par défaut utilisées."
                            .into(),
                });
                BTreeMap::new()
            }
        };

        let mut settings = Settings::default();
        for d in Settings::descriptors() {
            let var = env_var_name(&d.key);
            let mut source = SettingSource::Default;
            if let Some(raw) = env.var(&var) {
                let parsed = d.kind.parse_plain(&raw).ok_or(());
                if parsed
                    .and_then(|v| settings.set(&d.key, &v).map_err(|_| ()))
                    .is_ok()
                {
                    source = SettingSource::Env;
                    meta.locks.insert(
                        d.key.clone(),
                        format!("Imposé par la variable d'environnement {var}"),
                    );
                } else {
                    meta.warnings.push(SettingWarning {
                        key: d.key.clone(),
                        message: format!("Valeur invalide dans {var} : ignorée."),
                    });
                }
            }
            if source == SettingSource::Default
                && let Some(raw) = stored.get(&d.key)
            {
                let applied = serde_json::from_str::<SettingValue>(raw)
                    .map_err(|_| ())
                    .and_then(|v| settings.set(&d.key, &v).map_err(|_| ()));
                if applied.is_ok() {
                    source = SettingSource::Stored;
                } else {
                    meta.warnings.push(SettingWarning {
                        key: d.key.clone(),
                        message: "Valeur enregistrée invalide : valeur par défaut utilisée.".into(),
                    });
                }
            }
            meta.sources.insert(d.key, source);
        }

        let (tx, _) = watch::channel(Arc::new(settings));
        Self {
            repo,
            env,
            secrets,
            tx: Arc::new(tx),
            secrets_revision: Arc::new(watch::channel(0).0),
            meta: Arc::new(Mutex::new(meta)),
            write_lock: Arc::new(AsyncMutex::new(())),
        }
    }

    /// A non-empty environment variable wins and keeps the keyring untouched.
    fn env_secret(&self, key: SecretKey) -> Option<SecretValue> {
        self.env
            .var(key.env_var())
            .map(SecretValue::new)
            .filter(|v| !v.is_empty())
    }

    pub async fn secret_status(&self, key: SecretKey) -> SecretStatus {
        if self.env_secret(key).is_some() {
            return SecretStatus {
                key,
                configured: true,
                source: SecretSource::Env,
                state: SecretState::EnvLocked,
                message: Some(format!(
                    "Imposé par la variable d'environnement {}",
                    key.env_var()
                )),
            };
        }
        match self.secrets.status(key).await {
            Ok(configured) => SecretStatus {
                key,
                configured,
                source: if configured {
                    SecretSource::Keyring
                } else {
                    SecretSource::None
                },
                state: SecretState::Ok,
                message: None,
            },
            Err(e) => SecretStatus {
                key,
                configured: false,
                source: SecretSource::None,
                state: match e {
                    SecretError::Locked => SecretState::KeyringLocked,
                    SecretError::Unavailable(_) => SecretState::Unavailable,
                },
                message: Some(e.to_string()),
            },
        }
    }

    pub async fn secrets_status(&self) -> Vec<SecretStatus> {
        let mut all = Vec::with_capacity(SecretKey::ALL.len());
        for key in SecretKey::ALL {
            all.push(self.secret_status(key).await);
        }
        all
    }

    /// Stores a secret in the keyring. There is no fallback: if the keyring
    /// cannot be used the call fails, so a secret is never written in clear.
    pub async fn set_secret(
        &self,
        key: SecretKey,
        value: SecretValue,
    ) -> Result<SecretStatus, AppError> {
        self.ensure_secret_writable(key)?;
        if value.is_empty() {
            return Err(
                AppError::validation(key.id(), "La valeur ne peut pas être vide.").with_suggestion(
                    "Saisissez la valeur, ou utilisez « Effacer » pour la retirer.",
                ),
            );
        }
        self.secrets
            .set(key, value)
            .await
            .map_err(secret_app_error)?;
        self.secrets_revision.send_modify(|r| *r += 1);
        Ok(self.secret_status(key).await)
    }

    pub async fn clear_secret(&self, key: SecretKey) -> Result<SecretStatus, AppError> {
        self.ensure_secret_writable(key)?;
        self.secrets.clear(key).await.map_err(secret_app_error)?;
        self.secrets_revision.send_modify(|r| *r += 1);
        Ok(self.secret_status(key).await)
    }

    /// The effective secret (env > keyring) for backend consumers. Never
    /// reaches the UI. A keyring failure is an error, not "not configured",
    /// so the caller can tell the user why.
    pub async fn secret(&self, key: SecretKey) -> Result<Option<SecretValue>, AppError> {
        if let Some(v) = self.env_secret(key) {
            return Ok(Some(v));
        }
        self.secrets.get(key).await.map_err(secret_app_error)
    }

    fn ensure_secret_writable(&self, key: SecretKey) -> Result<(), AppError> {
        if self.env_secret(key).is_some() {
            return Err(
                AppError::validation(key.id(), "Secret imposé par l'environnement.")
                    .with_suggestion(format!(
                        "Retirez la variable {} pour pouvoir le modifier.",
                        key.env_var()
                    )),
            );
        }
        Ok(())
    }

    pub fn view(&self) -> SettingsView {
        SettingsView::new(self.tx.subscribe(), self.secrets_revision.subscribe())
    }

    /// The typed settings currently in effect.
    pub fn current(&self) -> Arc<Settings> {
        self.tx.borrow().clone()
    }

    /// Descriptors with values, sources and locks, plus secret statuses and
    /// warnings: the whole settings screen in one payload.
    pub async fn snapshot(&self) -> SettingsSnapshot {
        let settings = self.current();
        let meta = self.meta();
        let entries = Settings::descriptors()
            .into_iter()
            .filter_map(|descriptor| {
                let value = settings.get(&descriptor.key)?;
                Some(SettingEntry {
                    source: meta.source(&descriptor.key),
                    locked_reason: meta.locked_reason(&descriptor.key).map(str::to_owned),
                    descriptor,
                    value,
                })
            })
            .collect();
        SettingsSnapshot {
            entries,
            secrets: self.secrets_status().await,
            warnings: meta.warnings,
        }
    }

    pub fn meta(&self) -> SettingsMeta {
        self.meta
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// All-or-nothing validation, then persistence, then broadcast.
    pub async fn update(&self, patch: impl Into<SettingsPatch>) -> Result<Arc<Settings>, AppError> {
        let patch = patch.into().changes;
        let _guard = self.write_lock.lock().await;
        {
            let meta = self.meta.lock().unwrap_or_else(PoisonError::into_inner);
            for key in patch.iter().map(|c| &c.key) {
                ensure_plain_update(key)?;
                if meta.locks.contains_key(key) {
                    return Err(
                        AppError::validation(key, "Réglage imposé par l'environnement.")
                            .with_suggestion(format!(
                                "Retirez la variable {} pour pouvoir le modifier.",
                                env_var_name(key)
                            )),
                    );
                }
            }
        }
        let mut next = (**self.tx.borrow()).clone();
        for c in &patch {
            next.set(&c.key, &c.value)?;
        }
        let mut rows = Vec::with_capacity(patch.len());
        for key in patch.iter().map(|c| &c.key) {
            let Some(value) = next.get(key) else { continue };
            let raw = serde_json::to_string(&value)
                .map_err(|e| AppError::internal(format!("sérialisation du réglage : {e}")))?;
            rows.push((key.clone(), raw));
        }
        // One atomic write: memory and broadcast only change once storage did.
        self.repo.save_many(&rows).await?;
        {
            let mut meta = self.meta.lock().unwrap_or_else(PoisonError::into_inner);
            for key in patch.iter().map(|c| &c.key) {
                meta.sources.insert(key.clone(), SettingSource::Stored);
                meta.warnings.retain(|w| &w.key != key);
            }
        }
        let next = Arc::new(next);
        self.tx.send_replace(next.clone());
        Ok(next)
    }
}

/// Settings applied with `VerifiedRollback` need a dedicated service that
/// proves the new value works (e.g. binds the new port) before saving it.
fn ensure_apply_moment_allows_update(key: &str, apply: ApplyMoment) -> Result<(), AppError> {
    if apply == ApplyMoment::VerifiedRollback {
        return Err(
            AppError::validation(key, "Ce réglage ne peut pas être modifié directement.")
                .with_suggestion("Il est appliqué puis vérifié par un service dédié."),
        );
    }
    Ok(())
}

fn ensure_plain_update(key: &str) -> Result<(), AppError> {
    match Settings::descriptors().into_iter().find(|d| d.key == key) {
        Some(d) => ensure_apply_moment_allows_update(key, d.apply),
        None => Ok(()),
    }
}

/// A keyring failure as an `AppError`, the same codes for settings secrets and
/// source credentials. Callers add their own suggestion.
pub(crate) fn keyring_app_error(e: SecretError) -> AppError {
    let code = match e {
        SecretError::Locked => "secret_keyring_locked",
        SecretError::Unavailable(_) => "secret_keyring_unavailable",
    };
    AppError::new(code, e.to_string())
}

fn secret_app_error(e: SecretError) -> AppError {
    keyring_app_error(e)
        .with_suggestion("La variable d'environnement reste possible sans trousseau.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{MemoryEnvironment, MemorySecretStore, MemorySettingsRepository};

    async fn service() -> (SettingsService, Arc<MemorySettingsRepository>) {
        let repo = Arc::new(MemorySettingsRepository::default());
        (
            SettingsService::load(
                repo.clone(),
                Arc::new(MemoryEnvironment::default()),
                Arc::new(MemorySecretStore::default()),
            )
            .await,
            repo,
        )
    }

    #[tokio::test]
    async fn defaults_without_storage() {
        let (svc, _) = service().await;
        let s = svc.current();
        assert!(s.window_decorations);
        assert_eq!(s.network_timeout_ms, 10_000);
        assert!(!s.first_run_completed);
    }

    #[tokio::test]
    async fn update_reaches_view_subscribers_and_storage() {
        let (svc, repo) = service().await;
        let mut view = svc.view();
        svc.update(vec![(
            "interface.window_decorations".into(),
            SettingValue::Bool(false),
        )])
        .await
        .unwrap();
        assert!(!view.current().window_decorations);
        assert!(!view.changed().await.window_decorations);
        assert_eq!(
            repo.raw("interface.window_decorations").unwrap(),
            r#"{"type":"bool","value":false}"#
        );
    }

    #[tokio::test]
    async fn stored_values_override_defaults_and_bad_ones_are_ignored() {
        let repo = Arc::new(MemorySettingsRepository::default());
        repo.put_raw("library.scan_parallelism", r#"{"type":"int","value":4}"#);
        repo.put_raw("network.timeout_ms", r#"{"type":"int","value":5}"#);
        repo.put_raw("nope", "garbage");
        let svc = SettingsService::load(
            repo,
            Arc::new(MemoryEnvironment::default()),
            Arc::new(MemorySecretStore::default()),
        )
        .await;
        assert_eq!(svc.current().scan_parallelism, 4);
        assert_eq!(svc.current().network_timeout_ms, 10_000);
    }

    #[tokio::test]
    async fn out_of_bounds_is_rejected_with_field() {
        let (svc, repo) = service().await;
        let err = svc
            .update(vec![("network.timeout_ms".into(), SettingValue::Int(10))])
            .await
            .unwrap_err();
        assert_eq!(err.code, "validation");
        assert_eq!(err.field.as_deref(), Some("network.timeout_ms"));
        assert!(err.suggestion.unwrap().contains("1000"));
        assert!(repo.raw("network.timeout_ms").is_none());
    }

    #[tokio::test]
    async fn off_step_and_wrong_type_are_rejected() {
        let (svc, _) = service().await;
        assert!(
            svc.update(vec![(
                "network.timeout_ms".into(),
                SettingValue::Int(1_100)
            )])
            .await
            .is_err()
        );
        let err = svc
            .update(vec![(
                "playback.hardware_decoding".into(),
                SettingValue::Int(1),
            )])
            .await
            .unwrap_err();
        assert_eq!(err.field.as_deref(), Some("playback.hardware_decoding"));
    }

    #[tokio::test]
    async fn unknown_key_is_rejected() {
        let (svc, _) = service().await;
        let err = svc
            .update(vec![("nope.nothing".into(), SettingValue::Bool(true))])
            .await
            .unwrap_err();
        assert_eq!(err.field.as_deref(), Some("nope.nothing"));
    }

    #[tokio::test]
    async fn partially_invalid_patch_persists_nothing() {
        let (svc, repo) = service().await;
        let before = svc.current();
        let result = svc
            .update(vec![
                (
                    "interface.window_decorations".into(),
                    SettingValue::Bool(false),
                ),
                ("library.scan_parallelism".into(), SettingValue::Int(99)),
            ])
            .await;
        assert!(result.is_err());
        assert_eq!(svc.current(), before);
        assert!(repo.raw("interface.window_decorations").is_none());
    }

    #[test]
    fn descriptors_cover_every_key_with_matching_defaults() {
        let defaults = Settings::default();
        let descriptors = Settings::descriptors();
        assert_eq!(descriptors.len(), 11);
        for d in descriptors {
            assert_eq!(defaults.get(&d.key), Some(d.default));
        }
    }

    #[tokio::test]
    async fn fixed_view_returns_given_settings() {
        let view = SettingsView::fixed(Settings {
            scan_parallelism: 7,
            ..Settings::default()
        });
        assert_eq!(view.current().scan_parallelism, 7);
    }

    async fn with_env(
        repo: &Arc<MemorySettingsRepository>,
        vars: &[(&str, &str)],
    ) -> SettingsService {
        SettingsService::load(
            repo.clone(),
            Arc::new(MemoryEnvironment::with(vars)),
            Arc::new(MemorySecretStore::default()),
        )
        .await
    }

    #[test]
    fn env_var_name_is_derived_from_key() {
        assert_eq!(
            env_var_name("network.timeout_ms"),
            "OPEN_MOSAIK_NETWORK_TIMEOUT_MS"
        );
    }

    #[tokio::test]
    async fn priority_is_env_then_stored_then_default() {
        let repo = Arc::new(MemorySettingsRepository::default());
        repo.put_raw("network.timeout_ms", r#"{"type":"int","value":3000}"#);
        repo.put_raw("library.scan_parallelism", r#"{"type":"int","value":4}"#);
        let svc = with_env(&repo, &[("OPEN_MOSAIK_NETWORK_TIMEOUT_MS", "5000")]).await;
        let (s, m) = (svc.current(), svc.meta());
        assert_eq!(s.network_timeout_ms, 5000);
        assert_eq!(m.source("network.timeout_ms"), SettingSource::Env);
        assert!(
            m.locked_reason("network.timeout_ms")
                .unwrap()
                .contains("OPEN_MOSAIK_NETWORK_TIMEOUT_MS")
        );
        assert_eq!(s.scan_parallelism, 4);
        assert_eq!(m.source("library.scan_parallelism"), SettingSource::Stored);
        assert_eq!(
            m.source("playback.hardware_decoding"),
            SettingSource::Default
        );
        assert!(m.warnings.is_empty());
    }

    #[tokio::test]
    async fn env_parses_plain_bool() {
        let repo = Arc::new(MemorySettingsRepository::default());
        let svc = with_env(&repo, &[("OPEN_MOSAIK_INTERFACE_WINDOW_DECORATIONS", "0")]).await;
        assert!(!svc.current().window_decorations);
    }

    #[tokio::test]
    async fn env_locked_key_rejects_update_and_persists_nothing() {
        let repo = Arc::new(MemorySettingsRepository::default());
        let svc = with_env(&repo, &[("OPEN_MOSAIK_NETWORK_TIMEOUT_MS", "5000")]).await;
        let err = svc
            .update(vec![
                ("library.scan_parallelism".into(), SettingValue::Int(3)),
                ("network.timeout_ms".into(), SettingValue::Int(2000)),
            ])
            .await
            .unwrap_err();
        assert_eq!(err.field.as_deref(), Some("network.timeout_ms"));
        assert!(
            err.suggestion
                .unwrap()
                .contains("OPEN_MOSAIK_NETWORK_TIMEOUT_MS")
        );
        assert!(repo.raw("library.scan_parallelism").is_none());
        assert_eq!(svc.current().network_timeout_ms, 5000);
    }

    #[tokio::test]
    async fn invalid_stored_falls_back_to_default_with_warning() {
        let repo = Arc::new(MemorySettingsRepository::default());
        repo.put_raw("network.timeout_ms", r#"{"type":"int","value":5}"#);
        repo.put_raw("library.scan_parallelism", "garbage");
        let svc = with_env(&repo, &[]).await;
        let m = svc.meta();
        assert_eq!(svc.current().network_timeout_ms, 10_000);
        assert_eq!(m.source("network.timeout_ms"), SettingSource::Default);
        assert_eq!(m.warnings.len(), 2);
    }

    #[tokio::test]
    async fn invalid_env_falls_back_to_stored_with_warning() {
        let repo = Arc::new(MemorySettingsRepository::default());
        repo.put_raw("network.timeout_ms", r#"{"type":"int","value":3000}"#);
        let svc = with_env(&repo, &[("OPEN_MOSAIK_NETWORK_TIMEOUT_MS", "abc")]).await;
        let m = svc.meta();
        assert_eq!(svc.current().network_timeout_ms, 3000);
        assert_eq!(m.source("network.timeout_ms"), SettingSource::Stored);
        assert!(m.locked_reason("network.timeout_ms").is_none());
        assert_eq!(m.warnings.len(), 1);
        assert_eq!(m.warnings[0].key, "network.timeout_ms");
    }

    #[tokio::test]
    async fn invalid_env_without_stored_falls_back_to_default() {
        let repo = Arc::new(MemorySettingsRepository::default());
        let svc = with_env(&repo, &[("OPEN_MOSAIK_NETWORK_TIMEOUT_MS", "5")]).await;
        assert_eq!(svc.current().network_timeout_ms, 10_000);
        assert_eq!(svc.meta().warnings.len(), 1);
    }

    #[tokio::test]
    async fn update_marks_source_stored_and_clears_warning() {
        let repo = Arc::new(MemorySettingsRepository::default());
        repo.put_raw("network.timeout_ms", "garbage");
        let svc = with_env(&repo, &[]).await;
        svc.update(vec![("network.timeout_ms".into(), SettingValue::Int(2000))])
            .await
            .unwrap();
        let m = svc.meta();
        assert_eq!(m.source("network.timeout_ms"), SettingSource::Stored);
        assert!(m.warnings.is_empty());
    }

    async fn secret_service(vars: &[(&str, &str)]) -> (SettingsService, Arc<MemorySecretStore>) {
        let store = Arc::new(MemorySecretStore::default());
        let svc = SettingsService::load(
            Arc::new(MemorySettingsRepository::default()),
            Arc::new(MemoryEnvironment::with(vars)),
            store.clone(),
        )
        .await;
        (svc, store)
    }

    const KEY: SecretKey = SecretKey::TmdbApiKey;

    #[tokio::test]
    async fn set_secret_reports_configured_without_leaking_value() {
        let (svc, store) = secret_service(&[]).await;
        assert!(!svc.secret_status(KEY).await.configured);
        let status = svc
            .set_secret(KEY, SecretValue::new("s3cr3t-value"))
            .await
            .unwrap();
        assert!(status.configured);
        assert_eq!(status.source, SecretSource::Keyring);
        assert_eq!(status.state, SecretState::Ok);
        assert_eq!(store.stored(KEY).as_deref(), Some("s3cr3t-value"));
        let rendered = format!("{status:?}{}", serde_json::to_string(&status).unwrap());
        assert!(!rendered.contains("s3cr3t"));
        assert!(!format!("{:?}", SecretValue::new("s3cr3t-value")).contains("s3cr3t"));
        assert_eq!(
            svc.secret(KEY).await.unwrap().unwrap().expose(),
            "s3cr3t-value"
        );
    }

    #[tokio::test]
    async fn env_secret_locks_and_never_touches_keyring() {
        let (svc, store) = secret_service(&[("OPEN_MOSAIK_TMDB_API_KEY", "from-env")]).await;
        let status = svc.secret_status(KEY).await;
        assert_eq!(
            (status.configured, status.source, status.state),
            (true, SecretSource::Env, SecretState::EnvLocked)
        );
        let err = svc
            .set_secret(KEY, SecretValue::new("x"))
            .await
            .unwrap_err();
        assert_eq!(err.field.as_deref(), Some("tmdb_api_key"));
        assert!(svc.clear_secret(KEY).await.is_err());
        assert_eq!(svc.secret(KEY).await.unwrap().unwrap().expose(), "from-env");
        assert_eq!(store.calls(), 0);
    }

    #[tokio::test]
    async fn empty_env_var_is_ignored() {
        let (svc, _) = secret_service(&[("OPEN_MOSAIK_TMDB_API_KEY", "  ")]).await;
        assert_eq!(svc.secret_status(KEY).await.source, SecretSource::None);
    }

    #[tokio::test]
    async fn unavailable_keyring_fails_explicitly_and_stores_nothing() {
        let (svc, store) = secret_service(&[]).await;
        store.set_unavailable(true);
        let err = svc
            .set_secret(KEY, SecretValue::new("abc"))
            .await
            .unwrap_err();
        assert_eq!(err.code, "secret_keyring_unavailable");
        assert!(err.message.starts_with("Trousseau indisponible"));
        assert!(!err.message.contains("abc"));
        assert_eq!(svc.secret_status(KEY).await.state, SecretState::Unavailable);
        store.set_unavailable(false);
        assert!(store.stored(KEY).is_none());
    }

    #[tokio::test]
    async fn locked_keyring_is_reported() {
        let (svc, store) = secret_service(&[]).await;
        store.set_locked(true);
        let status = svc.secret_status(KEY).await;
        assert_eq!(status.state, SecretState::KeyringLocked);
        assert!(!status.configured);
        let err = svc
            .set_secret(KEY, SecretValue::new("abc"))
            .await
            .unwrap_err();
        assert_eq!(err.code, "secret_keyring_locked");
    }

    #[tokio::test]
    async fn clear_secret_removes_the_value() {
        let (svc, _) = secret_service(&[]).await;
        svc.set_secret(KEY, SecretValue::new("abc")).await.unwrap();
        let status = svc.clear_secret(KEY).await.unwrap();
        assert!(!status.configured);
        assert_eq!(status.source, SecretSource::None);
        assert!(svc.secret(KEY).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn empty_secret_is_rejected() {
        let (svc, store) = secret_service(&[]).await;
        let err = svc
            .set_secret(KEY, SecretValue::new("   "))
            .await
            .unwrap_err();
        assert_eq!(err.code, "validation");
        assert_eq!(store.calls(), 0);
    }

    #[tokio::test]
    async fn snapshot_lists_entries_with_sources_and_locks() {
        let repo = Arc::new(MemorySettingsRepository::default());
        let svc = with_env(&repo, &[("OPEN_MOSAIK_NETWORK_TIMEOUT_MS", "5000")]).await;
        let snap = svc.snapshot().await;
        assert_eq!(snap.entries.len(), Settings::descriptors().len());
        let e = snap
            .entries
            .iter()
            .find(|e| e.descriptor.key == "network.timeout_ms")
            .unwrap();
        assert_eq!(e.value, SettingValue::Int(5000));
        assert_eq!(e.source, SettingSource::Env);
        assert!(e.locked_reason.is_some());
        assert!(snap.entries.iter().any(|e| !e.descriptor.visible));
        assert_eq!(snap.secrets.len(), SecretKey::ALL.len());
    }

    #[tokio::test]
    async fn secrets_status_lists_every_key() {
        let (svc, _) = secret_service(&[]).await;
        assert_eq!(svc.secrets_status().await.len(), SecretKey::ALL.len());
    }

    #[test]
    fn verified_rollback_settings_are_not_directly_updatable() {
        let err =
            ensure_apply_moment_allows_update("x.y", ApplyMoment::VerifiedRollback).unwrap_err();
        assert_eq!(err.field.as_deref(), Some("x.y"));
        assert!(ensure_apply_moment_allows_update("x.y", ApplyMoment::Immediate).is_ok());
    }

    #[tokio::test]
    async fn secret_reports_keyring_failure_instead_of_none() {
        let (svc, store) = secret_service(&[]).await;
        store.set_locked(true);
        let err = svc.secret(KEY).await.unwrap_err();
        assert_eq!(err.code, "secret_keyring_locked");
    }

    #[tokio::test]
    async fn failed_write_leaves_memory_and_subscribers_unchanged() {
        let (svc, repo) = service().await;
        let mut view = svc.view();
        let before = svc.current();
        repo.set_fail_writes(true);
        let result = svc
            .update(vec![
                (
                    "interface.window_decorations".into(),
                    SettingValue::Bool(false),
                ),
                ("library.scan_parallelism".into(), SettingValue::Int(4)),
            ])
            .await;
        assert!(result.is_err());
        assert_eq!(svc.current(), before);
        assert_eq!(view.current(), before);
        assert!(repo.raw("library.scan_parallelism").is_none());
        let pending = tokio::time::timeout(std::time::Duration::from_millis(20), view.changed());
        assert!(pending.await.is_err());
    }

    #[tokio::test]
    async fn initial_warnings_are_kept_in_the_snapshot() {
        let svc = SettingsService::load_with_warnings(
            Arc::new(MemorySettingsRepository::default()),
            Arc::new(MemoryEnvironment::default()),
            Arc::new(MemorySecretStore::default()),
            vec![SettingWarning {
                key: "storage".into(),
                message: "x".into(),
            }],
        )
        .await;
        assert_eq!(svc.snapshot().await.warnings.len(), 1);
    }
}
