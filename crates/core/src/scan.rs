//! Incremental scan in two steps (ARCHITECTURE §4 « Algorithme de scan »).
//!
//! [`ScanService::scan`] only reads: it lists the source and compares the
//! listing with the library, returning the changes. [`ScanService::apply`]
//! writes them. A listing that fails ends the scan with an error before
//! anything is written, so an outage mid-scan can never read as deleted files
//! (C6). A file no longer seen is only marked missing; it is purged after the
//! grace period, so its work keeps progress and favorites if the disk returns.
//!
//! The scan also reads the tags of added and modified audio files (#42), the
//! folders filling what the tags lack. A tag read that fails because the
//! source is down ends the scan like a failed listing.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::future::join_all;
use futures_util::{StreamExt, TryStreamExt, stream};
use serde::Serialize;
use tokio::time::{Instant, timeout_at};

use crate::repository::{CONFLICT, NOT_FOUND};
use crate::{
    AppError, AudioTagReader, AudioTags, Clock, EntryRef, LibraryService, MediaFile,
    MediaRepository, NewMediaFile, SettingsView, SourceEntry, SourceError, SourceHealth,
    SourceProvider, SourceRegistry, SourceRepository, is_audio,
};

/// Files written per transaction: bounds how long the write lock is held.
const BATCH_SIZE: usize = 500;
const DAY_MS: u64 = 24 * 60 * 60 * 1_000;

/// What a scan found for one file, compared with the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanChange {
    /// A path the library does not know.
    Added(SourceEntry),
    /// Size or modification date differ from the library.
    Modified { file_id: String, entry: SourceEntry },
    /// Seen as is: only its generation moves.
    Unchanged { file_id: String, entry: SourceEntry },
    /// Was marked missing and is back: it keeps its id and its work.
    Restored { file_id: String, entry: SourceEntry },
    /// Present in the library, not seen by a listing that was complete there.
    Missing { file_id: String, rel_path: String },
}

/// The result of a scan, not yet written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanPlan {
    pub source_id: String,
    /// Generation of the source when it was listed: [`ScanService::apply`]
    /// refuses the plan if another scan was applied since.
    pub base_generation: u64,
    pub changes: Vec<ScanChange>,
    /// Tags read by this scan, by path: the file's tags first, its
    /// `Artist/Album/` folders for the rest. [`ScanService::apply`] stores them
    /// with their file; recognition (EPIC 06) turns them into tracks.
    pub audio_tags: BTreeMap<EntryRef, AudioTags>,
    /// Every folder was listed. A scan with an `Unlisted` folder is still
    /// applied but does not stamp `last_scan_at`, which means a complete scan.
    pub complete: bool,
}

/// Counts of what a scan wrote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct ScanReport {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub generation: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub added: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub modified: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub unchanged: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub restored: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub marked_missing: u64,
    /// Files of the source deleted because their grace period ended.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub purged: u64,
    /// Files attached to a recognized work by this scan.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub recognized: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScanError {
    #[error("source inconnue : {0}")]
    UnknownSource(String),
    /// The source exists but no provider is registered for it yet.
    #[error("source non disponible : {0}")]
    NotRegistered(String),
    /// The registry already knows the source is down: nothing was listed.
    #[error("source injoignable : {0}")]
    Unreachable(String),
    /// The listing failed before its end: nothing was written (C6).
    #[error("parcours interrompu : {0}")]
    Interrupted(SourceError),
    #[error("analyse déjà en cours : {0}")]
    AlreadyRunning(String),
    #[error("la source {0} a été analysée entre-temps")]
    Stale(String),
    #[error(transparent)]
    Storage(AppError),
}

impl From<ScanError> for AppError {
    fn from(error: ScanError) -> Self {
        let code = match &error {
            ScanError::UnknownSource(_) | ScanError::NotRegistered(_) => NOT_FOUND,
            ScanError::Unreachable(_) => "unreachable",
            ScanError::Interrupted(_) => "scan_interrupted",
            ScanError::AlreadyRunning(_) | ScanError::Stale(_) => CONFLICT,
            ScanError::Storage(e) => return e.clone(),
        };
        AppError::new(code, error.to_string())
    }
}

struct Inner {
    registry: SourceRegistry,
    sources: Arc<dyn SourceRepository>,
    media: Arc<dyn MediaRepository>,
    settings: SettingsView,
    clock: Arc<dyn Clock>,
    tags: Arc<dyn AudioTagReader>,
    library: LibraryService,
    /// Sources with a `rescan` in progress.
    running: Mutex<BTreeSet<String>>,
}

/// Marks a source as being rescanned until dropped.
struct Running<'a> {
    set: &'a Mutex<BTreeSet<String>>,
    source_id: String,
}

impl<'a> Running<'a> {
    fn acquire(set: &'a Mutex<BTreeSet<String>>, source_id: &str) -> Result<Self, ScanError> {
        let mut running = set.lock().unwrap_or_else(PoisonError::into_inner);
        if !running.insert(source_id.to_owned()) {
            return Err(ScanError::AlreadyRunning(source_id.to_owned()));
        }
        Ok(Self {
            set,
            source_id: source_id.to_owned(),
        })
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.set
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.source_id);
    }
}

/// Whether `rel_path` is `dir` or lies under it.
fn is_under(rel_path: &str, dir: &EntryRef) -> bool {
    rel_path
        .strip_prefix(dir.as_str())
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Id of a file new to the library. Unique without a random source: a
/// generation is used by one scan only, and the `-g<n>-<n>` suffix makes the
/// split from the source id unambiguous.
fn new_file_id(source_id: &str, generation: u64, index: usize) -> String {
    format!("{source_id}-g{generation}-{index}")
}

#[derive(Clone)]
pub struct ScanService {
    inner: Arc<Inner>,
}

impl ScanService {
    pub fn new(
        registry: SourceRegistry,
        sources: Arc<dyn SourceRepository>,
        media: Arc<dyn MediaRepository>,
        settings: SettingsView,
        clock: Arc<dyn Clock>,
        tags: Arc<dyn AudioTagReader>,
        library: LibraryService,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                registry,
                sources,
                media,
                settings,
                clock,
                tags,
                library,
                running: Mutex::new(BTreeSet::new()),
            }),
        }
    }

    /// Lists the source and compares it with the library. Writes nothing.
    ///
    /// Following the `SourceProvider::enumerate` contract: an `Unsupported`
    /// entry is skipped, an `Unlisted` folder yields no `Missing` under it,
    /// and any other error fails the whole scan, as does an outage while
    /// reading tags.
    pub async fn scan(&self, source_id: &str) -> Result<ScanPlan, ScanError> {
        let source = self
            .inner
            .sources
            .get(source_id)
            .await
            .map_err(ScanError::Storage)?
            .ok_or_else(|| ScanError::UnknownSource(source_id.to_owned()))?;
        let provider = self
            .inner
            .registry
            .provider(source_id)
            .ok_or_else(|| ScanError::NotRegistered(source_id.to_owned()))?;
        // The registry's last known state, not a remote call.
        if provider.health().await == SourceHealth::Unreachable {
            return Err(ScanError::Unreachable(source_id.to_owned()));
        }
        let known = self
            .inner
            .media
            .list_files(source_id)
            .await
            .map_err(ScanError::Storage)?;

        let mut seen: BTreeMap<String, SourceEntry> = BTreeMap::new();
        let mut unlisted = Vec::new();
        let mut listing = provider.enumerate();
        while let Some(item) = listing.next().await {
            match item {
                Ok(entry) => {
                    seen.insert(entry.entry.as_str().to_owned(), entry);
                }
                Err(SourceError::Unsupported(_)) => {}
                Err(SourceError::Unlisted(dir)) => unlisted.push(dir),
                Err(e) => return Err(ScanError::Interrupted(e)),
            }
        }

        let untagged: BTreeSet<String> = known
            .iter()
            .filter(|f| !f.has_audio_tags)
            .map(|f| f.rel_path.clone())
            .collect();
        let changes = compare(&known, seen, &unlisted);
        let audio_tags = self.read_tags(&provider, &changes, &untagged).await?;
        Ok(ScanPlan {
            source_id: source_id.to_owned(),
            base_generation: source.current_generation,
            changes,
            audio_tags,
            complete: unlisted.is_empty(),
        })
    }

    /// Reads the tags of the audio files that need it, a few at a time
    /// (`library.scan_parallelism`; the reader bounds its own blocking pool):
    /// added, modified and restored ones (a file may have changed while it
    /// was away, and coming back is rare), plus unchanged ones with no stored
    /// tags, which covers a read that failed on an earlier scan and files
    /// stored before tags were.
    ///
    /// A file that cannot be read on its own (gone since the listing,
    /// unreadable) keeps what its folders say. One that timed out gets no
    /// tags, so the next scan reads it again: one stall on a flaky share must
    /// not throw the whole scan away. Only an outage stops here, before
    /// anything is written (C6); the registry turns repeated timeouts into
    /// `Unreachable` by opening the circuit.
    async fn read_tags(
        &self,
        provider: &Arc<dyn SourceProvider>,
        changes: &[ScanChange],
        untagged: &BTreeSet<String>,
    ) -> Result<BTreeMap<EntryRef, AudioTags>, ScanError> {
        let parallel = self.inner.settings.current().scan_parallelism.max(1) as usize;
        // Owned values: a stream over borrows is not provably `Send` here,
        // and `run_periodic` must be spawnable.
        let audio: Vec<SourceEntry> = changes
            .iter()
            .filter_map(|change| match change {
                ScanChange::Added(entry)
                | ScanChange::Modified { entry, .. }
                | ScanChange::Restored { entry, .. } => Some(entry),
                ScanChange::Unchanged { entry, .. } if untagged.contains(entry.entry.as_str()) => {
                    Some(entry)
                }
                _ => None,
            })
            .filter(|entry| is_audio(&entry.entry))
            .cloned()
            .collect();
        let reader = &self.inner.tags;
        stream::iter(audio)
            .map(|entry| {
                let (reader, provider) = (reader.clone(), provider.clone());
                async move {
                    let from_path = AudioTags::from_path(&entry.entry);
                    let tags = match reader.read(provider, &entry).await {
                        Ok(tags) => tags.or(from_path),
                        Err(
                            e @ (SourceError::Unreachable(_) | SourceError::CredentialsRefused),
                        ) => return Err(ScanError::Interrupted(e)),
                        Err(SourceError::Timeout) => return Ok(None),
                        Err(_) => from_path,
                    };
                    Ok(Some((entry.entry, tags)))
                }
            })
            .buffer_unordered(parallel)
            .try_filter_map(|read| async move { Ok(read) })
            .try_collect()
            .await
    }

    /// Writes a plan: a new generation, the seen files in batches, then the
    /// missing ones. Missing files are only marked once every seen file is
    /// written: a failure halfway leaves no file wrongly marked missing, and
    /// the next scan completes the rest. They are marked in batches too; a
    /// failure there leaves only truly missing files marked.
    ///
    /// Last, the files without a work, and the modified ones, are recognized
    /// and attached to their works (`LibraryService`), offline. The scan is
    /// written by then: a failure there is logged, not returned, and the next
    /// scan picks up the files still without a work. A modified file keeps
    /// its former work until it changes again: that it was modified is not
    /// stored.
    pub async fn apply(&self, plan: ScanPlan) -> Result<ScanReport, ScanError> {
        let ScanPlan {
            source_id,
            base_generation,
            changes,
            mut audio_tags,
            complete,
        } = plan;
        let sources = &self.inner.sources;
        // Compare and increment in one step: of two plans listed at the same
        // generation only the first applied gets the next one, and the refused
        // one consumes nothing, so it cannot make a later valid plan stale.
        let generation = sources
            .begin_generation(&source_id, base_generation)
            .await
            .map_err(|e| match e.code.as_str() {
                NOT_FOUND => ScanError::UnknownSource(source_id.clone()),
                CONFLICT => ScanError::Stale(source_id.clone()),
                _ => ScanError::Storage(e),
            })?;

        let mut report = ScanReport {
            generation,
            ..ScanReport::default()
        };
        let mut upserts = Vec::with_capacity(changes.len());
        let mut missing = Vec::new();
        let mut modified = BTreeSet::new();
        for (index, change) in changes.into_iter().enumerate() {
            let (id, entry) = match change {
                ScanChange::Added(entry) => {
                    report.added += 1;
                    (new_file_id(&source_id, generation, index), entry)
                }
                ScanChange::Modified { file_id, entry } => {
                    report.modified += 1;
                    modified.insert(file_id.clone());
                    (file_id, entry)
                }
                ScanChange::Unchanged { file_id, entry } => {
                    report.unchanged += 1;
                    (file_id, entry)
                }
                ScanChange::Restored { file_id, entry } => {
                    report.restored += 1;
                    (file_id, entry)
                }
                ScanChange::Missing { file_id, .. } => {
                    missing.push(file_id);
                    continue;
                }
            };
            upserts.push(NewMediaFile {
                id,
                rel_path: entry.entry.as_str().to_owned(),
                size: entry.size,
                mtime_ms: entry.modified_ms,
                audio_tags: audio_tags.remove(&entry.entry),
            });
        }

        let media = &self.inner.media;
        for batch in upserts.chunks(BATCH_SIZE) {
            media
                .upsert_files(&source_id, generation, batch)
                .await
                .map_err(ScanError::Storage)?;
        }
        for batch in missing.chunks(BATCH_SIZE) {
            report.marked_missing += media
                .mark_missing(&source_id, batch)
                .await
                .map_err(ScanError::Storage)?;
        }
        if complete {
            sources
                .mark_scanned(&source_id)
                .await
                .map_err(ScanError::Storage)?;
        }
        match self
            .inner
            .library
            .recognize_source(&source_id, generation, &modified)
            .await
        {
            Ok(recognized) => report.recognized = recognized.attached,
            Err(e) => eprintln!("scan: recognition of source {source_id} failed: {e}"),
        }
        Ok(report)
    }

    /// Deletes the source's files missing for longer than
    /// `library.purge_grace_days`. Call it while no scan of that source is
    /// between `scan` and `apply`: a file it deletes could be in that plan as
    /// restored, and would come back without its work.
    pub async fn purge(&self, source_id: &str) -> Result<u64, ScanError> {
        let grace_days = self.inner.settings.current().purge_grace_days;
        let cutoff = self
            .inner
            .clock
            .now_ms()
            .saturating_sub(u64::from(grace_days) * DAY_MS);
        self.inner
            .media
            .purge_missing(source_id, cutoff)
            .await
            .map_err(ScanError::Storage)
    }

    /// Scan, apply and purge, one at a time per source: the manual trigger.
    pub async fn rescan(&self, source_id: &str) -> Result<ScanReport, ScanError> {
        let _running = Running::acquire(&self.inner.running, source_id)?;
        let plan = self.scan(source_id).await?;
        let mut report = self.apply(plan).await?;
        // The scan is already written: a failed purge must not report it as
        // failed. The next rescan purges what is left.
        match self.purge(source_id).await {
            Ok(purged) => report.purged = purged,
            Err(e) => eprintln!("scan: purge of source {source_id} failed: {e}"),
        }
        Ok(report)
    }

    /// Background trigger: rescans every source at startup if
    /// `library.scan_on_startup`, then every `library.scan_interval_min`
    /// (0 disables it). The interval is read again on every settings change.
    /// Never returns; the composition root spawns it.
    pub async fn run_periodic(self) {
        let mut settings = self.inner.settings.clone();
        if settings.current().scan_on_startup {
            self.rescan_all().await;
        }
        let mut last = Instant::now();
        loop {
            let minutes = settings.current().scan_interval_min;
            if minutes == 0 {
                settings.changed().await;
                last = Instant::now();
                continue;
            }
            let due = last + Duration::from_secs(u64::from(minutes) * 60);
            // A settings change only recomputes the deadline from the last scan.
            if timeout_at(due, settings.changed()).await.is_err() {
                self.rescan_all().await;
                last = Instant::now();
            }
        }
    }

    /// Rescans every registered source concurrently: a frozen source delays
    /// no other (C6). A failure is reported and does not stop the others.
    async fn rescan_all(&self) {
        let sources = match self.inner.sources.list().await {
            Ok(sources) => sources,
            Err(e) => {
                eprintln!("scan: cannot list sources: {}", e.message);
                return;
            }
        };
        // A source without a provider yet (SMB, extension) is not an error.
        let registered = sources
            .into_iter()
            .filter(|s| self.inner.registry.provider(&s.id).is_some());
        join_all(registered.map(|source| async move {
            if let Err(e) = self.rescan(&source.id).await {
                eprintln!("scan of source {} failed: {e}", source.id);
            }
        }))
        .await;
    }
}

/// Classifies every listed file against the library, then the library files
/// the listing did not see.
fn compare(
    known: &[MediaFile],
    seen: BTreeMap<String, SourceEntry>,
    unlisted: &[EntryRef],
) -> Vec<ScanChange> {
    let mut by_path: BTreeMap<&str, &MediaFile> =
        known.iter().map(|f| (f.rel_path.as_str(), f)).collect();
    let mut changes = Vec::with_capacity(seen.len());
    for (rel_path, entry) in seen {
        changes.push(match by_path.remove(rel_path.as_str()) {
            None => ScanChange::Added(entry),
            Some(file) => {
                let file_id = file.id.clone();
                if file.missing_since_ms.is_some() {
                    ScanChange::Restored { file_id, entry }
                } else if file.size != entry.size || file.mtime_ms != entry.modified_ms {
                    ScanChange::Modified { file_id, entry }
                } else {
                    ScanChange::Unchanged { file_id, entry }
                }
            }
        });
    }
    // Already missing files keep their first date: they are not listed again.
    changes.extend(
        by_path
            .into_values()
            .filter(|f| f.missing_since_ms.is_none())
            .filter(|f| !unlisted.iter().any(|dir| is_under(&f.rel_path, dir)))
            .map(|f| ScanChange::Missing {
                file_id: f.id.clone(),
                rel_path: f.rel_path.clone(),
            }),
    );
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{
        ManualClock, MemoryRepositories, MemorySourceProvider, MemoryTagReader, RecordingUiBridge,
    };
    use crate::{
        EventBus, HealthPolicy, MediaKind, NewMediaItem, NewSource, Repositories, Settings,
        SourceKind,
    };

    const START_MS: u64 = 1_000_000;
    const GRACE_DAYS: u32 = 7;

    struct Fixture {
        scan: ScanService,
        repos: Repositories,
        memory: MemoryRepositories,
        registry: SourceRegistry,
        disk: Arc<MemorySourceProvider>,
        clock: Arc<ManualClock>,
        tags: Arc<MemoryTagReader>,
    }

    fn settings() -> Settings {
        Settings {
            purge_grace_days: GRACE_DAYS,
            scan_interval_min: 60,
            ..Settings::default()
        }
    }

    fn library(repos: &Repositories, clock: &Arc<ManualClock>) -> LibraryService {
        LibraryService::new(
            repos.media.clone(),
            repos.library.clone(),
            clock.clone(),
            EventBus::new(),
        )
    }

    async fn fixture() -> Fixture {
        let clock = Arc::new(ManualClock::new(START_MS));
        let memory = MemoryRepositories::new(clock.clone());
        let repos = memory.repositories();
        repos
            .sources
            .insert(NewSource {
                id: "disk".into(),
                kind: SourceKind::Local,
                name: "Disque".into(),
                location: "/srv/films".into(),
                credential_ref: None,
            })
            .await
            .unwrap();
        let registry = SourceRegistry::new(
            SettingsView::fixed(settings()),
            EventBus::new(),
            Arc::new(RecordingUiBridge::default()),
            HealthPolicy::default(),
        );
        let disk = Arc::new(MemorySourceProvider::default());
        registry.register("disk", disk.clone());
        let tags = Arc::new(MemoryTagReader::default());
        let scan = ScanService::new(
            registry.clone(),
            repos.sources.clone(),
            repos.media.clone(),
            SettingsView::fixed(settings()),
            clock.clone(),
            tags.clone(),
            library(&repos, &clock),
        );
        Fixture {
            scan,
            repos,
            memory,
            registry,
            disk,
            clock,
            tags,
        }
    }

    impl Fixture {
        async fn files(&self) -> Vec<MediaFile> {
            self.repos.media.list_files("disk").await.unwrap()
        }

        async fn file(&self, rel_path: &str) -> MediaFile {
            self.files()
                .await
                .into_iter()
                .find(|f| f.rel_path == rel_path)
                .unwrap()
        }

        async fn generation(&self) -> u64 {
            let source = self.repos.sources.get("disk").await.unwrap().unwrap();
            source.current_generation
        }
    }

    fn expected(
        added: u64,
        modified: u64,
        unchanged: u64,
        restored: u64,
        missing: u64,
    ) -> [u64; 5] {
        [added, modified, unchanged, restored, missing]
    }

    fn counts(r: &ScanReport) -> [u64; 5] {
        [
            r.added,
            r.modified,
            r.unchanged,
            r.restored,
            r.marked_missing,
        ]
    }

    #[tokio::test(start_paused = true)]
    async fn classifies_added_modified_unchanged_and_missing() {
        let f = fixture().await;
        f.disk.put("Films/a.mkv", b"aaa", 1);
        f.disk.put("Films/b.mkv", b"bbb", 1);
        f.disk.put("Films/c.mkv", b"ccc", 1);
        let first = f.scan.rescan("disk").await.unwrap();
        assert_eq!(counts(&first), expected(3, 0, 0, 0, 0));
        let b_id = f.file("Films/b.mkv").await.id;

        f.disk.put("Films/b.mkv", b"bbbb", 2);
        f.disk.remove("Films/c.mkv");
        f.disk.put("Films/d.mkv", b"d", 1);
        let plan = f.scan.scan("disk").await.unwrap();
        assert_eq!(plan.base_generation, 1);
        assert!(plan.changes.contains(&ScanChange::Modified {
            file_id: b_id.clone(),
            entry: SourceEntry {
                entry: EntryRef::new("Films/b.mkv").unwrap(),
                size: 4,
                modified_ms: 2,
            },
        }));
        let second = f.scan.apply(plan).await.unwrap();
        assert_eq!(counts(&second), expected(1, 1, 1, 0, 1));
        assert_eq!(second.generation, 2);

        let b = f.file("Films/b.mkv").await;
        assert_eq!((b.id, b.size, b.generation), (b_id, 4, 2));
        assert_eq!(f.file("Films/a.mkv").await.generation, 2);
        assert_eq!(f.file("Films/c.mkv").await.missing_since_ms, Some(START_MS));
        let source = f.repos.sources.get("disk").await.unwrap().unwrap();
        assert_eq!(source.last_scan_at_ms, Some(START_MS));
    }

    #[tokio::test(start_paused = true)]
    async fn scan_writes_nothing() {
        let f = fixture().await;
        f.disk.put("a.mkv", b"a", 1);
        let plan = f.scan.scan("disk").await.unwrap();
        assert_eq!(plan.changes.len(), 1);
        assert!(f.files().await.is_empty());
        assert_eq!(f.generation().await, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn an_outage_mid_scan_deletes_nothing() {
        let f = fixture().await;
        for name in ["a.mkv", "b.mkv", "c.mkv"] {
            f.disk.put(name, b"x", 1);
        }
        f.scan.rescan("disk").await.unwrap();
        let before = f.files().await;

        f.disk.fail_enumeration_after(Some(1));
        let err = f.scan.rescan("disk").await.unwrap_err();
        assert!(
            matches!(err, ScanError::Interrupted(SourceError::Unreachable(_))),
            "{err:?}"
        );
        assert_eq!(f.files().await, before);
        assert_eq!(f.generation().await, 1);

        // An outage from the first entry is the same.
        f.disk.fail_enumeration_after(None);
        f.disk.set_unreachable(true);
        assert!(matches!(
            f.scan.scan("disk").await,
            Err(ScanError::Interrupted(_))
        ));
        assert_eq!(f.files().await, before);
    }

    #[tokio::test(start_paused = true)]
    async fn an_open_circuit_stops_the_scan_before_listing() {
        let f = fixture().await;
        f.disk.put("a.mkv", b"a", 1);
        f.scan.rescan("disk").await.unwrap();
        f.disk.set_unreachable(true);
        let handle = f.registry.provider("disk").unwrap();
        for _ in 0..3 {
            let _ = handle.locate(&EntryRef::new("a.mkv").unwrap()).await;
        }
        assert_eq!(f.registry.health("disk"), Some(SourceHealth::Unreachable));

        assert_eq!(
            f.scan.scan("disk").await,
            Err(ScanError::Unreachable("disk".into()))
        );
        assert_eq!(f.file("a.mkv").await.missing_since_ms, None);
    }

    #[tokio::test(start_paused = true)]
    async fn an_unlisted_folder_is_kept_and_the_rest_is_compared() {
        let f = fixture().await;
        f.disk.put("Films/a.mkv", b"a", 1);
        f.disk.put("Séries/S1/e1.mkv", b"e", 1);
        f.disk.put("Séries2/x.mkv", b"x", 1);
        f.scan.rescan("disk").await.unwrap();

        f.disk.set_unlisted(Some("Séries"));
        f.disk.remove("Films/a.mkv");
        f.disk.remove("Séries2/x.mkv");
        let report = f.scan.rescan("disk").await.unwrap();
        assert_eq!(report.marked_missing, 2);
        assert_eq!(f.file("Séries/S1/e1.mkv").await.missing_since_ms, None);
        // A sibling sharing the prefix is not under the folder.
        assert!(f.file("Séries2/x.mkv").await.missing_since_ms.is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn an_unsupported_name_keeps_the_listing_complete() {
        let f = fixture().await;
        f.disk.put("a.mkv", b"a", 1);
        f.disk.put("b.mkv", b"b", 1);
        f.scan.rescan("disk").await.unwrap();
        f.disk.remove("b.mkv");
        f.disk.put_unsupported("bad\\name.mkv");
        let report = f.scan.rescan("disk").await.unwrap();
        assert_eq!(counts(&report), expected(0, 0, 1, 0, 1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_disk_back_before_purge_keeps_its_work_and_progress() {
        let f = fixture().await;
        f.disk.put("Films/alien.mkv", b"alien", 1);
        f.scan.rescan("disk").await.unwrap();
        let file_id = f.file("Films/alien.mkv").await.id;
        f.repos
            .media
            .insert_item(NewMediaItem {
                id: "m1".into(),
                kind: MediaKind::Movie,
                title: "Alien".into(),
                sort_title: "alien".into(),
                duration_ms: None,
            })
            .await
            .unwrap();
        f.repos.media.link_file(&file_id, "m1").await.unwrap();
        f.repos.progress.save("m1", 42_000).await.unwrap();

        f.disk.remove("Films/alien.mkv");
        assert_eq!(f.scan.rescan("disk").await.unwrap().marked_missing, 1);
        f.clock.advance(u64::from(GRACE_DAYS) * DAY_MS - 1);
        // Seen missing again later: the first date is kept.
        assert_eq!(f.scan.rescan("disk").await.unwrap().purged, 0);
        assert_eq!(
            f.file("Films/alien.mkv").await.missing_since_ms,
            Some(START_MS)
        );

        f.disk.put("Films/alien.mkv", b"alien", 1);
        let back = f.scan.rescan("disk").await.unwrap();
        assert_eq!(counts(&back), expected(0, 0, 0, 1, 0));
        let file = f.file("Films/alien.mkv").await;
        assert_eq!(file.id, file_id);
        assert_eq!(file.media_item_id.as_deref(), Some("m1"));
        assert_eq!(file.missing_since_ms, None);
        let progress = f.repos.progress.get("m1").await.unwrap().unwrap();
        assert_eq!(progress.position_ms, 42_000);
    }

    #[tokio::test(start_paused = true)]
    async fn purge_waits_for_the_grace_period() {
        let f = fixture().await;
        f.disk.put("a.mkv", b"a", 1);
        f.scan.rescan("disk").await.unwrap();
        f.disk.remove("a.mkv");
        f.scan.rescan("disk").await.unwrap();

        f.clock.advance(u64::from(GRACE_DAYS) * DAY_MS - 1);
        assert_eq!(f.scan.purge("disk").await, Ok(0));
        f.clock.advance(1);
        assert_eq!(f.scan.purge("disk").await, Ok(1));
        assert!(f.files().await.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_plan_listed_before_another_scan_is_refused() {
        let f = fixture().await;
        f.disk.put("a.mkv", b"a", 1);
        let first = f.scan.scan("disk").await.unwrap();
        let second = f.scan.scan("disk").await.unwrap();
        f.scan.apply(first).await.unwrap();
        assert_eq!(
            f.scan.apply(second).await,
            Err(ScanError::Stale("disk".into()))
        );
        assert_eq!(f.files().await.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn one_rescan_at_a_time_per_source() {
        let f = fixture().await;
        let busy = Running::acquire(&f.scan.inner.running, "disk").unwrap();
        assert_eq!(
            f.scan.rescan("disk").await,
            Err(ScanError::AlreadyRunning("disk".into()))
        );
        drop(busy);
        f.scan.rescan("disk").await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_batch_marks_nothing_missing() {
        let f = fixture().await;
        f.disk.put("a.mkv", b"a", 1);
        f.disk.put("b.mkv", b"b", 1);
        f.scan.rescan("disk").await.unwrap();
        let a_id = f.file("a.mkv").await.id;
        let b_id = f.file("b.mkv").await.id;

        // `a`'s id on a new path is refused by the repository.
        let plan = ScanPlan {
            source_id: "disk".into(),
            base_generation: 1,
            changes: vec![
                ScanChange::Modified {
                    file_id: a_id,
                    entry: SourceEntry {
                        entry: EntryRef::new("c.mkv").unwrap(),
                        size: 1,
                        modified_ms: 1,
                    },
                },
                ScanChange::Missing {
                    file_id: b_id,
                    rel_path: "b.mkv".into(),
                },
            ],
            audio_tags: BTreeMap::new(),
            complete: true,
        };
        let err = f.scan.apply(plan).await.unwrap_err();
        assert!(
            matches!(&err, ScanError::Storage(e) if e.code == CONFLICT),
            "{err:?}"
        );
        assert_eq!(f.file("b.mkv").await.missing_since_ms, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_storage_failure_is_an_error_not_a_panic() {
        let f = fixture().await;
        f.disk.put("a.mkv", b"a", 1);
        f.memory.set_fail_writes(true);
        assert!(matches!(
            f.scan.rescan("disk").await,
            Err(ScanError::Storage(_))
        ));
        f.memory.set_fail_writes(false);
        assert_eq!(f.scan.rescan("disk").await.unwrap().added, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn large_listings_are_written_in_batches() {
        let f = fixture().await;
        let count = BATCH_SIZE * 2 + 7;
        for i in 0..count {
            f.disk.put(&format!("Musique/{i:04}.flac"), b"x", 1);
        }
        let report = f.scan.rescan("disk").await.unwrap();
        assert_eq!(report.added, count as u64);
        let files = f.files().await;
        assert_eq!(files.len(), count);
        let ids: BTreeSet<_> = files.iter().map(|f| &f.id).collect();
        assert_eq!(ids.len(), count);
    }

    #[tokio::test(start_paused = true)]
    async fn unknown_or_unregistered_sources_are_errors() {
        let f = fixture().await;
        assert_eq!(
            f.scan.scan("nope").await,
            Err(ScanError::UnknownSource("nope".into()))
        );
        f.registry.unregister("disk");
        assert_eq!(
            f.scan.scan("disk").await,
            Err(ScanError::NotRegistered("disk".into()))
        );
        let app: AppError = ScanError::NotRegistered("disk".into()).into();
        assert_eq!(app.code, NOT_FOUND);
    }

    #[tokio::test(start_paused = true)]
    async fn scans_at_startup_then_periodically() {
        let f = fixture().await;
        f.disk.put("a.mkv", b"a", 1);
        tokio::spawn(f.scan.clone().run_periodic());
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(f.files().await.len(), 1);

        f.disk.put("b.mkv", b"b", 1);
        tokio::time::sleep(Duration::from_secs(59 * 60)).await;
        assert_eq!(f.files().await.len(), 1);
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(f.files().await.len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_plan_does_not_make_the_next_one_stale() {
        let f = fixture().await;
        f.disk.put("a.mkv", b"a", 1);
        let first = f.scan.scan("disk").await.unwrap();
        let late = f.scan.scan("disk").await.unwrap();
        f.scan.apply(first).await.unwrap();
        let next = f.scan.scan("disk").await.unwrap();
        assert_eq!(
            f.scan.apply(late).await,
            Err(ScanError::Stale("disk".into()))
        );
        assert_eq!(f.generation().await, 1);
        assert_eq!(f.scan.apply(next).await.unwrap().generation, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn an_incomplete_listing_does_not_stamp_the_scan_date() {
        let f = fixture().await;
        f.disk.put("Films/a.mkv", b"a", 1);
        f.disk.put("Séries/e1.mkv", b"e", 1);
        f.scan.rescan("disk").await.unwrap();
        f.clock.advance(1_000);

        f.disk.set_unlisted(Some("Séries"));
        let plan = f.scan.scan("disk").await.unwrap();
        assert!(!plan.complete);
        f.scan.apply(plan).await.unwrap();
        let source = f.repos.sources.get("disk").await.unwrap().unwrap();
        assert_eq!(source.current_generation, 2);
        assert_eq!(source.last_scan_at_ms, Some(START_MS));
    }

    #[tokio::test(start_paused = true)]
    async fn a_rescan_only_purges_its_own_source() {
        let f = fixture().await;
        f.repos
            .sources
            .insert(NewSource {
                id: "nas".into(),
                kind: SourceKind::Local,
                name: "NAS".into(),
                location: "/mnt/nas".into(),
                credential_ref: None,
            })
            .await
            .unwrap();
        let nas_file = NewMediaFile {
            id: "nas-1".into(),
            rel_path: "x.mkv".into(),
            size: 1,
            mtime_ms: 1,
            audio_tags: None,
        };
        f.repos
            .media
            .upsert_files("nas", 1, &[nas_file])
            .await
            .unwrap();
        f.repos
            .media
            .mark_missing("nas", &["nas-1".to_owned()])
            .await
            .unwrap();
        f.clock.advance(u64::from(GRACE_DAYS) * DAY_MS);

        // The NAS scan may be about to restore its file: the disk's rescan
        // must leave it alone.
        assert_eq!(f.scan.rescan("disk").await.unwrap().purged, 0);
        assert_eq!(f.repos.media.list_files("nas").await.unwrap().len(), 1);
    }

    /// Delegates to the real repository, except that the purge fails.
    struct FailingPurge(Arc<dyn MediaRepository>);

    #[async_trait::async_trait]
    impl MediaRepository for FailingPurge {
        async fn list_files(&self, source_id: &str) -> Result<Vec<MediaFile>, AppError> {
            self.0.list_files(source_id).await
        }
        async fn list_item_files(&self, item_id: &str) -> Result<Vec<MediaFile>, AppError> {
            self.0.list_item_files(item_id).await
        }
        async fn upsert_files(
            &self,
            source_id: &str,
            generation: u64,
            files: &[NewMediaFile],
        ) -> Result<(), AppError> {
            self.0.upsert_files(source_id, generation, files).await
        }
        async fn mark_missing(&self, source_id: &str, ids: &[String]) -> Result<u64, AppError> {
            self.0.mark_missing(source_id, ids).await
        }
        async fn purge_missing(&self, _: &str, _: u64) -> Result<u64, AppError> {
            Err(AppError::new("storage", "disk full"))
        }
        async fn audio_tags(&self, file_id: &str) -> Result<Option<AudioTags>, AppError> {
            self.0.audio_tags(file_id).await
        }
        async fn insert_item(&self, item: NewMediaItem) -> Result<crate::MediaItem, AppError> {
            self.0.insert_item(item).await
        }
        async fn get_item(&self, id: &str) -> Result<Option<crate::MediaItem>, AppError> {
            self.0.get_item(id).await
        }
        async fn list_movies(
            &self,
            query: &crate::MovieQuery,
            review_threshold: f64,
        ) -> Result<crate::Page<crate::MovieRow>, AppError> {
            self.0.list_movies(query, review_threshold).await
        }
        async fn set_watched(&self, item_id: &str, watched: bool) -> Result<(), AppError> {
            self.0.set_watched(item_id, watched).await
        }
        async fn list_series(
            &self,
            query: &crate::SeriesQuery,
            review_threshold: f64,
        ) -> Result<crate::Page<crate::SeriesView>, AppError> {
            self.0.list_series(query, review_threshold).await
        }
        async fn series_detail(
            &self,
            series_id: &str,
        ) -> Result<Option<crate::SeriesDetailView>, AppError> {
            self.0.series_detail(series_id).await
        }
        async fn list_episodes(
            &self,
            season_id: &str,
            review_threshold: f64,
        ) -> Result<Vec<crate::EpisodeView>, AppError> {
            self.0.list_episodes(season_id, review_threshold).await
        }
        async fn list_artists(
            &self,
            query: &crate::ArtistQuery,
        ) -> Result<crate::Page<crate::ArtistView>, AppError> {
            self.0.list_artists(query).await
        }
        async fn list_albums(
            &self,
            query: &crate::AlbumQuery,
        ) -> Result<crate::Page<crate::AlbumView>, AppError> {
            self.0.list_albums(query).await
        }
        async fn album_detail(
            &self,
            album_id: &str,
        ) -> Result<Option<crate::AlbumDetailView>, AppError> {
            self.0.album_detail(album_id).await
        }
        async fn link_file(&self, file_id: &str, item_id: &str) -> Result<(), AppError> {
            self.0.link_file(file_id, item_id).await
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_purge_still_reports_the_written_scan() {
        let f = fixture().await;
        let scan = ScanService::new(
            f.registry.clone(),
            f.repos.sources.clone(),
            Arc::new(FailingPurge(f.repos.media.clone())),
            SettingsView::fixed(settings()),
            f.clock.clone(),
            f.tags.clone(),
            library(&f.repos, &f.clock),
        );
        f.disk.put("a.mkv", b"a", 1);
        let report = scan.rescan("disk").await.unwrap();
        assert_eq!((report.added, report.purged), (1, 0));
        assert_eq!(f.files().await.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn many_missing_files_are_marked_in_batches() {
        let f = fixture().await;
        let count = BATCH_SIZE * 2 + 7;
        for i in 0..count {
            f.disk.put(&format!("Musique/{i:04}.flac"), b"x", 1);
        }
        f.scan.rescan("disk").await.unwrap();
        for i in 0..count {
            f.disk.remove(&format!("Musique/{i:04}.flac"));
        }
        let report = f.scan.rescan("disk").await.unwrap();
        assert_eq!(report.marked_missing, count as u64);
    }

    fn entry(rel_path: &str) -> EntryRef {
        EntryRef::new(rel_path).unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn reads_tags_of_new_audio_files_and_fills_gaps_from_folders() {
        let f = fixture().await;
        f.disk.put(
            "Musique/Daft Punk/Discovery/03 - Digital Love.flac",
            b"x",
            1,
        );
        f.disk
            .put("Musique/Inconnu/Sans tag/01 - Intro.mp3", b"x", 1);
        f.disk.put("Films/alien.mkv", b"x", 1);
        f.tags.set(
            "Musique/Daft Punk/Discovery/03 - Digital Love.flac",
            AudioTags {
                title: Some("Digital Love".into()),
                disc: Some(1),
                duration_ms: Some(301_000),
                ..AudioTags::default()
            },
        );

        let plan = f.scan.scan("disk").await.unwrap();
        let tagged = &plan.audio_tags[&entry("Musique/Daft Punk/Discovery/03 - Digital Love.flac")];
        assert_eq!(
            tagged,
            &AudioTags {
                title: Some("Digital Love".into()),
                artist: Some("Daft Punk".into()),
                album_artist: Some("Daft Punk".into()),
                album: Some("Discovery".into()),
                track: Some(3),
                disc: Some(1),
                duration_ms: Some(301_000),
            }
        );
        // An untagged file does not stop the scan: its folders speak for it.
        let untagged = &plan.audio_tags[&entry("Musique/Inconnu/Sans tag/01 - Intro.mp3")];
        assert_eq!(untagged.album.as_deref(), Some("Sans tag"));
        assert_eq!(untagged.title.as_deref(), Some("Intro"));
        // A video is not read.
        assert_eq!(plan.audio_tags.len(), 2);
        assert_eq!(f.scan.apply(plan).await.unwrap().added, 3);

        // Stored with their file, for recognition.
        let file = f
            .file("Musique/Daft Punk/Discovery/03 - Digital Love.flac")
            .await;
        let stored = f.repos.media.audio_tags(&file.id).await.unwrap().unwrap();
        assert_eq!(stored.duration_ms, Some(301_000));
        assert_eq!(stored.album.as_deref(), Some("Discovery"));
        assert!(!f.file("Films/alien.mkv").await.has_audio_tags);
    }

    #[tokio::test(start_paused = true)]
    async fn only_added_or_modified_audio_files_are_read_again() {
        let f = fixture().await;
        f.disk.put("A/B/1.mp3", b"x", 1);
        f.disk.put("A/B/2.mp3", b"x", 1);
        f.scan.rescan("disk").await.unwrap();
        assert_eq!(f.tags.take_reads().len(), 2);

        f.disk.put("A/B/2.mp3", b"xy", 2);
        f.disk.put("A/B/3.mp3", b"x", 1);
        let plan = f.scan.scan("disk").await.unwrap();
        let mut reads = f.tags.take_reads();
        reads.sort();
        assert_eq!(reads, [entry("A/B/2.mp3"), entry("A/B/3.mp3")]);
        assert_eq!(plan.audio_tags.len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn an_outage_while_reading_tags_writes_nothing() {
        let f = fixture().await;
        f.disk.put("A/B/1.mp3", b"x", 1);
        f.scan.rescan("disk").await.unwrap();
        let before = f.files().await;

        f.disk.remove("A/B/1.mp3");
        f.disk.put("A/B/2.mp3", b"x", 1);
        for error in [
            SourceError::Unreachable("down".into()),
            SourceError::CredentialsRefused,
        ] {
            f.tags.fail(Some(error.clone()));
            assert_eq!(
                f.scan.rescan("disk").await,
                Err(ScanError::Interrupted(error))
            );
            assert_eq!(f.files().await, before);
            assert_eq!(f.generation().await, 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_file_unreadable_on_its_own_keeps_its_folder_tags() {
        let f = fixture().await;
        f.disk.put("Artiste/Album/05 - Titre.ogg", b"x", 1);
        f.tags.fail(Some(SourceError::Io("permission".into())));
        let plan = f.scan.scan("disk").await.unwrap();
        let tags = &plan.audio_tags[&entry("Artiste/Album/05 - Titre.ogg")];
        assert_eq!(
            tags,
            &AudioTags::from_path(&entry("Artiste/Album/05 - Titre.ogg"))
        );
        assert_eq!(tags.track, Some(5));
    }

    #[tokio::test(start_paused = true)]
    async fn a_timed_out_file_is_read_again_by_the_next_scan() {
        let f = fixture().await;
        f.disk.put("A/B/1.flac", b"x", 1);
        f.tags.fail(Some(SourceError::Timeout));
        assert_eq!(f.scan.rescan("disk").await.unwrap().added, 1);
        assert!(!f.file("A/B/1.flac").await.has_audio_tags);

        f.tags.fail(None);
        f.tags.take_reads();
        f.scan.rescan("disk").await.unwrap();
        assert_eq!(f.tags.take_reads(), [entry("A/B/1.flac")]);
        assert!(f.file("A/B/1.flac").await.has_audio_tags);
        // Stored now: the scan after does not read it again.
        f.scan.rescan("disk").await.unwrap();
        assert!(f.tags.take_reads().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_restored_audio_file_is_read_again() {
        let f = fixture().await;
        f.disk.put("A/B/1.flac", b"x", 1);
        f.scan.rescan("disk").await.unwrap();
        f.disk.remove("A/B/1.flac");
        f.scan.rescan("disk").await.unwrap();
        f.tags.take_reads();

        // Re-tagged while away.
        f.disk.put("A/B/1.flac", b"xy", 2);
        let retagged = AudioTags {
            title: Some("Nouveau titre".into()),
            ..AudioTags::default()
        };
        f.tags.set("A/B/1.flac", retagged);
        let plan = f.scan.scan("disk").await.unwrap();
        assert_eq!(f.tags.take_reads(), [entry("A/B/1.flac")]);
        let tags = &plan.audio_tags[&entry("A/B/1.flac")];
        assert_eq!(tags.title.as_deref(), Some("Nouveau titre"));
        assert_eq!(f.scan.apply(plan).await.unwrap().restored, 1);
    }

    #[test]
    fn new_ids_cannot_collide_across_sources() {
        assert_ne!(new_file_id("a", 1, 12), new_file_id("a-g1-1", 2, 2));
        assert_ne!(new_file_id("a-g1", 1, 2), new_file_id("a", 1, 2));
        assert!(is_under("Séries/x.mkv", &EntryRef::new("Séries").unwrap()));
        assert!(!is_under(
            "Séries2/x.mkv",
            &EntryRef::new("Séries").unwrap()
        ));
    }
}
