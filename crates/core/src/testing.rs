//! In-memory fakes of ports, reusable by other crates' tests.

mod artwork;
pub mod contract;
mod library;
mod metadata;
mod music_metadata;
mod playback;
mod repositories;

pub use artwork::MemoryArtworkStore;
pub use metadata::MemoryMetadataProvider;
pub use music_metadata::MemoryMusicMetadataProvider;
pub use playback::{
    CountingSource, EPISODE_DURATION_MS, EPISODE_ID, EPISODE_PATH, MOVIE_DURATION_MS, MOVIE_ID,
    MOVIE_PATH, PlaybackFixture, ROOT, SERIES_NAME, SOURCE_ID,
};
pub use repositories::MemoryRepositories;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::{self, BoxStream};

use crate::{
    AppError, AudioTagReader, AudioTags, Clock, CredentialRef, CredentialStore, EndReason,
    EntryRef, Environment, LoadId, PlaybackLocator, PlayerCommand, PlayerEngine, PlayerError,
    PlayerEvent, ProviderCredential, SecretError, SecretKey, SecretStore, SecretValue,
    SettingsRepository, SourceEntry, SourceError, SourceHealth, SourceKind, SourceProvider,
    SourceProviderFactory, UiBridge, UiEvent,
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

/// In-memory keyring that can simulate a locked or missing backend and counts
/// the calls it receives. Implements both secret ports, one per key type.
pub struct MemoryKeyring<K> {
    values: Mutex<BTreeMap<K, String>>,
    locked: AtomicBool,
    unavailable: AtomicBool,
    calls: AtomicU64,
}

/// Settings secrets (`SecretStore`).
pub type MemorySecretStore = MemoryKeyring<SecretKey>;
/// Source credentials (`CredentialStore`).
pub type MemoryCredentialStore = MemoryKeyring<CredentialRef>;

impl<K> Default for MemoryKeyring<K> {
    fn default() -> Self {
        Self {
            values: Mutex::new(BTreeMap::new()),
            locked: AtomicBool::new(false),
            unavailable: AtomicBool::new(false),
            calls: AtomicU64::new(0),
        }
    }
}

impl<K: Ord + Clone> MemoryKeyring<K> {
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

    pub fn stored(&self, key: impl std::borrow::Borrow<K>) -> Option<String> {
        self.values.lock().unwrap().get(key.borrow()).cloned()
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

    fn put(&self, key: &K, value: SecretValue) -> Result<(), SecretError> {
        self.enter()?;
        self.values
            .lock()
            .unwrap()
            .insert(key.clone(), value.expose().to_owned());
        Ok(())
    }

    fn remove(&self, key: &K) -> Result<(), SecretError> {
        self.enter()?;
        self.values.lock().unwrap().remove(key);
        Ok(())
    }

    fn read(&self, key: &K) -> Result<Option<SecretValue>, SecretError> {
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

impl MemoryCredentialStore {
    pub fn with(entries: &[(&str, &str)]) -> Self {
        let store = Self::default();
        for (key, value) in entries {
            let key = CredentialRef::new(*key).expect("valid test ref");
            store.values.lock().unwrap().insert(key, (*value).into());
        }
        store
    }
}

#[async_trait]
impl SecretStore for MemorySecretStore {
    async fn status(&self, key: SecretKey) -> Result<bool, SecretError> {
        Ok(self.read(&key)?.is_some())
    }

    async fn set(&self, key: SecretKey, value: SecretValue) -> Result<(), SecretError> {
        self.put(&key, value)
    }

    async fn clear(&self, key: SecretKey) -> Result<(), SecretError> {
        self.remove(&key)
    }

    async fn get(&self, key: SecretKey) -> Result<Option<SecretValue>, SecretError> {
        self.read(&key)
    }
}

#[async_trait]
impl CredentialStore for MemoryCredentialStore {
    async fn set(&self, key: &CredentialRef, value: SecretValue) -> Result<(), SecretError> {
        self.put(key, value)
    }

    async fn clear(&self, key: &CredentialRef) -> Result<(), SecretError> {
        self.remove(key)
    }

    async fn get(&self, key: &CredentialRef) -> Result<Option<SecretValue>, SecretError> {
        self.read(key)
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
    refused: AtomicBool,
    fail_after: Mutex<Option<usize>>,
    unlisted: Mutex<Option<EntryRef>>,
    unsupported: Mutex<Vec<String>>,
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

    /// Every call fails with `CredentialsRefused`, like a share refusing the
    /// password; the probe then reports `Unreachable` (ADR-0010).
    pub fn refuse_credentials(&self, refused: bool) {
        self.refused.store(refused, Ordering::SeqCst);
    }

    /// Next enumerations yield `n` entries then fail, like a share dropping
    /// mid-scan. `None` restores complete listings.
    pub fn fail_enumeration_after(&self, n: Option<usize>) {
        *self.fail_after.lock().unwrap() = n;
    }

    /// Next enumerations report `rel_path` as unreadable and omit every file
    /// under it, like a folder without read permission. `None` restores it.
    pub fn set_unlisted(&self, rel_path: Option<&str>) {
        *self.unlisted.lock().unwrap() =
            rel_path.map(|p| EntryRef::new(p).expect("valid test path"));
    }

    /// Adds a file whose name the source cannot represent (`Unsupported`).
    pub fn put_unsupported(&self, name: &str) {
        self.unsupported.lock().unwrap().push(name.into());
    }

    fn check_reachable(&self) -> Result<(), SourceError> {
        if self.refused.load(Ordering::SeqCst) {
            return Err(SourceError::CredentialsRefused);
        }
        if self.unreachable.load(Ordering::SeqCst) {
            return Err(SourceError::Unreachable("injoignable (simulé)".into()));
        }
        Ok(())
    }

    fn listing(&self) -> Vec<Result<SourceEntry, SourceError>> {
        if let Err(e) = self.check_reachable() {
            return vec![Err(e)];
        }
        let unlisted = self.unlisted.lock().unwrap().clone();
        let under = |entry: &EntryRef| {
            unlisted.as_ref().is_some_and(|dir| {
                entry
                    .as_str()
                    .strip_prefix(dir.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
        };
        let mut items: Vec<_> = self
            .files
            .lock()
            .unwrap()
            .iter()
            .filter(|(entry, _)| !under(entry))
            .map(|(entry, (contents, modified_ms))| {
                Ok(SourceEntry {
                    entry: entry.clone(),
                    size: contents.len() as u64,
                    modified_ms: *modified_ms,
                })
            })
            .collect();
        items.extend(
            self.unsupported
                .lock()
                .unwrap()
                .iter()
                .map(|name| Err(SourceError::Unsupported(name.clone()))),
        );
        items.extend(unlisted.map(|dir| Err(SourceError::Unlisted(dir))));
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
        let files = self.files.lock().unwrap();
        let (contents, _) = files
            .get(entry)
            .ok_or_else(|| SourceError::NotFound(entry.clone()))?;
        Ok(PlaybackLocator::Gateway {
            entry: entry.clone(),
            size: contents.len() as u64,
        })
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

/// `SourceProviderFactory` handing out the providers a test set per location
/// (a new empty `MemorySourceProvider` otherwise), and recording each request.
#[derive(Default)]
pub struct MemorySourceProviderFactory {
    providers: Mutex<BTreeMap<String, Arc<dyn SourceProvider>>>,
    requests: Mutex<Vec<(SourceKind, String, ProviderCredential)>>,
}

impl MemorySourceProviderFactory {
    pub fn set(&self, location: &str, provider: Arc<dyn SourceProvider>) {
        self.providers
            .lock()
            .unwrap()
            .insert(location.into(), provider);
    }

    /// `(kind, location, credential)` of every `create`, oldest first.
    pub fn requests(&self) -> Vec<(SourceKind, String, ProviderCredential)> {
        self.requests.lock().unwrap().clone()
    }
}

impl SourceProviderFactory for MemorySourceProviderFactory {
    fn create(
        &self,
        kind: &SourceKind,
        location: &str,
        credential: ProviderCredential,
    ) -> Result<Arc<dyn SourceProvider>, AppError> {
        if let SourceKind::Extension { .. } = kind {
            return Err(AppError::new("unsupported", "source d'extension"));
        }
        self.requests
            .lock()
            .unwrap()
            .push((kind.clone(), location.into(), credential));
        Ok(self
            .providers
            .lock()
            .unwrap()
            .get(location)
            .cloned()
            .unwrap_or_else(|| Arc::new(MemorySourceProvider::default())))
    }
}

/// In-memory `AudioTagReader`: returns the tags set for a path, or none.
/// It reads one byte through the provider first, so an outage of the source
/// surfaces as an error exactly like with the real reader. `fail` makes every
/// read fail with the given error instead.
#[derive(Default)]
pub struct MemoryTagReader {
    tags: Mutex<BTreeMap<EntryRef, AudioTags>>,
    reads: Mutex<Vec<EntryRef>>,
    failure: Mutex<Option<SourceError>>,
}

impl MemoryTagReader {
    pub fn set(&self, rel_path: &str, tags: AudioTags) {
        let entry = EntryRef::new(rel_path).expect("valid test path");
        self.tags.lock().unwrap().insert(entry, tags);
    }

    pub fn fail(&self, error: Option<SourceError>) {
        *self.failure.lock().unwrap() = error;
    }

    /// Paths read so far, in order, then forgets them.
    pub fn take_reads(&self) -> Vec<EntryRef> {
        std::mem::take(&mut *self.reads.lock().unwrap())
    }
}

#[async_trait]
impl AudioTagReader for MemoryTagReader {
    async fn read(
        &self,
        provider: Arc<dyn SourceProvider>,
        entry: &SourceEntry,
    ) -> Result<AudioTags, SourceError> {
        self.reads.lock().unwrap().push(entry.entry.clone());
        if let Some(error) = self.failure.lock().unwrap().clone() {
            return Err(error);
        }
        provider.read_at(&entry.entry, 0, &mut [0; 1]).await?;
        Ok(self
            .tags
            .lock()
            .unwrap()
            .get(&entry.entry)
            .cloned()
            .unwrap_or_default())
    }
}

/// Length of a file `open_current` opens: the scripted movie's.
pub const DEFAULT_DURATION_S: f64 = 7_000.0;

/// `PlayerEngine` driven by the test: records every command and emits events
/// on demand, without libmpv or GTK. Like the real engine, events about a
/// file carry the `LoadId` of the `Load` that opened it: `loads` gives them.
pub struct ScriptedPlayerEngine {
    commands: Mutex<Vec<PlayerCommand>>,
    events: tokio::sync::broadcast::Sender<PlayerEvent>,
    stopped: AtomicBool,
    /// Duration answered with `FileLoaded` to every `Load`, if set.
    auto_open: Mutex<Option<f64>>,
}

impl Default for ScriptedPlayerEngine {
    fn default() -> Self {
        Self {
            commands: Mutex::new(Vec::new()),
            events: tokio::sync::broadcast::channel(256).0,
            stopped: AtomicBool::new(false),
            auto_open: Mutex::new(None),
        }
    }
}

impl ScriptedPlayerEngine {
    /// Commands received so far, in order.
    pub fn commands(&self) -> Vec<PlayerCommand> {
        self.commands.lock().unwrap().clone()
    }

    /// The identity of every `Load` received so far, in order.
    pub fn loads(&self) -> Vec<LoadId> {
        self.commands()
            .into_iter()
            .filter_map(|command| match command {
                PlayerCommand::Load { load, .. } => Some(load),
                _ => None,
            })
            .collect()
    }

    /// The latest `Load`'s identity. Panics if none was received.
    pub fn last_load(&self) -> LoadId {
        *self.loads().last().expect("a Load was sent")
    }

    /// Publishes an event as if the engine had produced it.
    pub fn emit(&self, event: PlayerEvent) {
        let _ = self.events.send(event);
    }

    /// The file of the latest `Load` opens, `DEFAULT_DURATION_S` long.
    pub fn open_current(&self) {
        self.open_current_with(DEFAULT_DURATION_S);
    }

    /// The file of the latest `Load` opens, `duration_s` long.
    pub fn open_current_with(&self, duration_s: f64) {
        self.emit(PlayerEvent::FileLoaded(self.last_load()));
        self.emit(PlayerEvent::Duration(duration_s));
    }

    /// Playback reaches `seconds`.
    pub fn advance_to(&self, seconds: f64) {
        self.emit(PlayerEvent::Position(seconds));
    }

    /// The engine reports the pause state, as after a `SetPaused`.
    pub fn set_paused(&self, paused: bool) {
        self.emit(PlayerEvent::Paused(paused));
    }

    /// The file of the latest `Load` ends for `reason`.
    pub fn finish(&self, reason: EndReason) {
        self.emit(PlayerEvent::EndFile {
            load: self.last_load(),
            reason,
            error: None,
        });
    }

    /// The file of the latest `Load` fails, with or after opening.
    pub fn fail(&self, message: &str) {
        self.emit(PlayerEvent::EndFile {
            load: self.last_load(),
            reason: EndReason::Error,
            error: Some(message.into()),
        });
    }

    /// Answers every later `Load` with `FileLoaded` and a duration of
    /// `duration_s`, like a healthy engine. `None` goes back to silence.
    pub fn set_auto_open(&self, duration_s: Option<f64>) {
        *self.auto_open.lock().unwrap() = duration_s;
    }

    /// Simulates a dead engine: `Stopped` is published, later commands fail.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.emit(PlayerEvent::Stopped);
    }
}

#[async_trait]
impl PlayerEngine for ScriptedPlayerEngine {
    async fn send(&self, command: PlayerCommand) -> Result<(), PlayerError> {
        if self.stopped.load(Ordering::SeqCst) {
            return Err(PlayerError::EngineStopped);
        }
        let opened = match &command {
            PlayerCommand::Load { load, .. } => Some(*load),
            _ => None,
        };
        self.commands.lock().unwrap().push(command);
        let auto = *self.auto_open.lock().unwrap();
        if let (Some(load), Some(duration_s)) = (opened, auto) {
            self.emit(PlayerEvent::FileLoaded(load));
            self.emit(PlayerEvent::Duration(duration_s));
        }
        Ok(())
    }

    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<PlayerEvent> {
        self.events.subscribe()
    }
}

#[cfg(test)]
mod scripted_player_tests {
    use super::*;

    #[tokio::test]
    async fn records_commands_emits_events_and_can_die() {
        let engine = ScriptedPlayerEngine::default();
        let mut events = engine.subscribe();
        engine.send(PlayerCommand::SetPaused(true)).await.unwrap();
        engine.emit(PlayerEvent::Paused(true));
        assert_eq!(engine.commands(), vec![PlayerCommand::SetPaused(true)]);
        assert_eq!(events.recv().await.unwrap(), PlayerEvent::Paused(true));

        engine.stop();
        assert_eq!(events.recv().await.unwrap(), PlayerEvent::Stopped);
        assert_eq!(
            engine.send(PlayerCommand::Stop).await,
            Err(PlayerError::EngineStopped)
        );
    }

    #[tokio::test]
    async fn event_helpers_carry_the_identity_of_the_last_load() {
        let engine = ScriptedPlayerEngine::default();
        let mut events = engine.subscribe();
        let load = LoadId(7);
        let target = crate::PlayTarget::file("/a.mkv").unwrap();
        let command = PlayerCommand::Load {
            load,
            target,
            start_s: None,
        };
        engine.send(command.clone()).await.unwrap();

        engine.open_current_with(60.0);
        engine.advance_to(1.5);
        engine.fail("codec");
        engine.finish(EndReason::Eof);
        let mut seen = Vec::new();
        for _ in 0..5 {
            seen.push(events.recv().await.unwrap());
        }
        assert_eq!(
            seen,
            [
                PlayerEvent::FileLoaded(load),
                PlayerEvent::Duration(60.0),
                PlayerEvent::Position(1.5),
                PlayerEvent::EndFile {
                    load,
                    reason: EndReason::Error,
                    error: Some("codec".into())
                },
                PlayerEvent::EndFile {
                    load,
                    reason: EndReason::Eof,
                    error: None
                },
            ]
        );

        engine.set_auto_open(Some(10.0));
        engine.send(command).await.unwrap();
        assert_eq!(events.recv().await.unwrap(), PlayerEvent::FileLoaded(load));
        assert_eq!(events.recv().await.unwrap(), PlayerEvent::Duration(10.0));
    }
}
