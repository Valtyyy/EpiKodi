//! In-memory fakes of ports, reusable by other crates' tests.

pub mod contract;
mod repositories;

pub use repositories::MemoryRepositories;

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::{self, BoxStream};

use crate::{
    AppError, Clock, CredentialRef, CredentialStore, EntryRef, Environment, PlaybackLocator,
    SecretError, SecretKey, SecretStore, SecretValue, SettingsRepository, SourceEntry, SourceError,
    SourceHealth, SourceProvider, UiBridge, UiEvent,
};

/// Clock that only moves when told to.
pub struct ManualClock(AtomicU64);

impl ManualClock {
    pub fn new(start_ms: u64) -> Self {
        Self(AtomicU64::new(start_ms))
    }

    pub fn advance(&self, ms: u64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// In-memory `SettingsRepository` holding raw JSON strings.
#[derive(Default)]
pub struct MemorySettingsRepository {
    rows: Mutex<BTreeMap<String, String>>,
    fail_writes: AtomicBool,
}

impl MemorySettingsRepository {
    pub fn raw(&self, key: &str) -> Option<String> {
        self.rows.lock().unwrap().get(key).cloned()
    }

    pub fn put_raw(&self, key: &str, raw_json: &str) {
        self.rows
            .lock()
            .unwrap()
            .insert(key.into(), raw_json.into());
    }

    /// Makes every write fail, to test that nothing changes on a storage error.
    pub fn set_fail_writes(&self, fail: bool) {
        self.fail_writes.store(fail, Ordering::SeqCst);
    }
}

#[async_trait]
impl SettingsRepository for MemorySettingsRepository {
    async fn load_all(&self) -> Result<Vec<(String, String)>, AppError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect())
    }

    async fn save_many(&self, entries: &[(String, String)]) -> Result<(), AppError> {
        if self.fail_writes.load(Ordering::SeqCst) {
            return Err(AppError::new("storage", "Écriture impossible (simulée)."));
        }
        let mut rows = self.rows.lock().unwrap();
        for (k, v) in entries {
            rows.insert(k.clone(), v.clone());
        }
        Ok(())
    }
}

/// In-memory `Environment`.
#[derive(Default)]
pub struct MemoryEnvironment(Mutex<BTreeMap<String, String>>);

impl MemoryEnvironment {
    pub fn with(vars: &[(&str, &str)]) -> Self {
        Self(Mutex::new(
            vars.iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
        ))
    }
}

impl Environment for MemoryEnvironment {
    fn var(&self, name: &str) -> Option<String> {
        self.0.lock().unwrap().get(name).cloned()
    }
}

/// In-memory `SecretStore` that can simulate a locked or missing keyring and
/// counts the calls it receives.
#[derive(Default)]
pub struct MemorySecretStore {
    values: Mutex<BTreeMap<SecretKey, String>>,
    locked: AtomicBool,
    unavailable: AtomicBool,
    calls: AtomicU64,
}

impl MemorySecretStore {
    pub fn set_locked(&self, locked: bool) {
        self.locked.store(locked, Ordering::SeqCst);
    }

    pub fn set_unavailable(&self, unavailable: bool) {
        self.unavailable.store(unavailable, Ordering::SeqCst);
    }

    /// Number of port calls received, to assert the keyring was not touched.
    pub fn calls(&self) -> u64 {
        self.calls.load(Ordering::SeqCst)
    }

    pub fn stored(&self, key: SecretKey) -> Option<String> {
        self.values.lock().unwrap().get(&key).cloned()
    }

    fn enter(&self) -> Result<(), SecretError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(SecretError::Unavailable("service absent".into()));
        }
        if self.locked.load(Ordering::SeqCst) {
            return Err(SecretError::Locked);
        }
        Ok(())
    }
}

#[async_trait]
impl SecretStore for MemorySecretStore {
    async fn status(&self, key: SecretKey) -> Result<bool, SecretError> {
        self.enter()?;
        Ok(self.values.lock().unwrap().contains_key(&key))
    }

    async fn set(&self, key: SecretKey, value: SecretValue) -> Result<(), SecretError> {
        self.enter()?;
        self.values
            .lock()
            .unwrap()
            .insert(key, value.expose().to_owned());
        Ok(())
    }

    async fn clear(&self, key: SecretKey) -> Result<(), SecretError> {
        self.enter()?;
        self.values.lock().unwrap().remove(&key);
        Ok(())
    }

    async fn get(&self, key: SecretKey) -> Result<Option<SecretValue>, SecretError> {
        self.enter()?;
        Ok(self
            .values
            .lock()
            .unwrap()
            .get(&key)
            .cloned()
            .map(SecretValue::new))
    }
}

/// In-memory `CredentialStore`, same programmable failures as `MemorySecretStore`.
#[derive(Default)]
pub struct MemoryCredentialStore {
    values: Mutex<BTreeMap<CredentialRef, String>>,
    locked: AtomicBool,
    unavailable: AtomicBool,
    calls: AtomicU64,
}

impl MemoryCredentialStore {
    pub fn with(entries: &[(&str, &str)]) -> Self {
        let store = Self::default();
        for (key, value) in entries {
            let key = CredentialRef::new(*key).expect("valid test ref");
            store.values.lock().unwrap().insert(key, (*value).into());
        }
        store
    }

    pub fn set_locked(&self, locked: bool) {
        self.locked.store(locked, Ordering::SeqCst);
    }

    pub fn set_unavailable(&self, unavailable: bool) {
        self.unavailable.store(unavailable, Ordering::SeqCst);
    }

    /// Number of port calls received, to assert the keyring was not touched.
    pub fn calls(&self) -> u64 {
        self.calls.load(Ordering::SeqCst)
    }

    pub fn stored(&self, key: &CredentialRef) -> Option<String> {
        self.values.lock().unwrap().get(key).cloned()
    }

    fn enter(&self) -> Result<(), SecretError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(SecretError::Unavailable("service absent".into()));
        }
        if self.locked.load(Ordering::SeqCst) {
            return Err(SecretError::Locked);
        }
        Ok(())
    }
}

#[async_trait]
impl CredentialStore for MemoryCredentialStore {
    async fn set(&self, key: &CredentialRef, value: SecretValue) -> Result<(), SecretError> {
        self.enter()?;
        self.values
            .lock()
            .unwrap()
            .insert(key.clone(), value.expose().to_owned());
        Ok(())
    }

    async fn clear(&self, key: &CredentialRef) -> Result<(), SecretError> {
        self.enter()?;
        self.values.lock().unwrap().remove(key);
        Ok(())
    }

    async fn get(&self, key: &CredentialRef) -> Result<Option<SecretValue>, SecretError> {
        self.enter()?;
        Ok(self
            .values
            .lock()
            .unwrap()
            .get(key)
            .cloned()
            .map(SecretValue::new))
    }
}

/// `UiBridge` that records what would have been sent to the interface.
#[derive(Default)]
pub struct RecordingUiBridge(Mutex<Vec<UiEvent>>);

impl RecordingUiBridge {
    pub fn events(&self) -> Vec<UiEvent> {
        self.0.lock().unwrap().clone()
    }
}

impl UiBridge for RecordingUiBridge {
    fn send(&self, event: UiEvent) {
        self.0.lock().unwrap().push(event);
    }
}

/// In-memory `SourceProvider` behaving like a remote share, with programmable
/// failures to test that an outage never reads as deleted files (C6).
#[derive(Default)]
pub struct MemorySourceProvider {
    files: Mutex<BTreeMap<EntryRef, (Vec<u8>, u64)>>,
    unreachable: AtomicBool,
    fail_after: Mutex<Option<usize>>,
}

impl MemorySourceProvider {
    pub fn put(&self, rel_path: &str, contents: &[u8], modified_ms: u64) {
        let entry = EntryRef::new(rel_path).expect("valid test path");
        self.files
            .lock()
            .unwrap()
            .insert(entry, (contents.to_vec(), modified_ms));
    }

    pub fn remove(&self, rel_path: &str) {
        let entry = EntryRef::new(rel_path).expect("valid test path");
        self.files.lock().unwrap().remove(&entry);
    }

    pub fn set_unreachable(&self, unreachable: bool) {
        self.unreachable.store(unreachable, Ordering::SeqCst);
    }

    /// Next enumerations yield `n` entries then fail, like a share dropping
    /// mid-scan. `None` restores complete listings.
    pub fn fail_enumeration_after(&self, n: Option<usize>) {
        *self.fail_after.lock().unwrap() = n;
    }

    fn check_reachable(&self) -> Result<(), SourceError> {
        if self.unreachable.load(Ordering::SeqCst) {
            return Err(SourceError::Unreachable("injoignable (simulé)".into()));
        }
        Ok(())
    }

    fn listing(&self) -> Vec<Result<SourceEntry, SourceError>> {
        if let Err(e) = self.check_reachable() {
            return vec![Err(e)];
        }
        let mut items: Vec<_> = self
            .files
            .lock()
            .unwrap()
            .iter()
            .map(|(entry, (contents, modified_ms))| {
                Ok(SourceEntry {
                    entry: entry.clone(),
                    size: contents.len() as u64,
                    modified_ms: *modified_ms,
                })
            })
            .collect();
        if let Some(n) = *self.fail_after.lock().unwrap() {
            items.truncate(n);
            items.push(Err(SourceError::Unreachable(
                "coupure en plein parcours (simulée)".into(),
            )));
        }
        items
    }
}

#[async_trait]
impl SourceProvider for MemorySourceProvider {
    async fn health(&self) -> SourceHealth {
        match self.check_reachable() {
            Ok(()) => SourceHealth::Online,
            Err(_) => SourceHealth::Unreachable,
        }
    }

    // Lazy like a real provider: the state is read at the first poll, so a
    // test can inject an outage after creating the stream.
    fn enumerate(&self) -> BoxStream<'_, Result<SourceEntry, SourceError>> {
        stream::once(async move { stream::iter(self.listing()) })
            .flatten()
            .boxed()
    }

    async fn locate(&self, entry: &EntryRef) -> Result<PlaybackLocator, SourceError> {
        self.check_reachable()?;
        if !self.files.lock().unwrap().contains_key(entry) {
            return Err(SourceError::NotFound(entry.clone()));
        }
        Ok(PlaybackLocator::Gateway(entry.clone()))
    }

    async fn read_at(
        &self,
        entry: &EntryRef,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, SourceError> {
        self.check_reachable()?;
        let files = self.files.lock().unwrap();
        let (contents, _) = files
            .get(entry)
            .ok_or_else(|| SourceError::NotFound(entry.clone()))?;
        let start = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(contents.len());
        let n = buf.len().min(contents.len() - start);
        buf[..n].copy_from_slice(&contents[start..start + n]);
        Ok(n)
    }
}
