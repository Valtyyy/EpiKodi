//! `SourceProvider` for a local folder: the simplest source and the reference
//! for tests (ARCHITECTURE §4).

use std::collections::{BTreeSet, HashSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, UNIX_EPOCH};

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::{self, BoxStream};
use om_core::{EntryRef, PlaybackLocator, SourceEntry, SourceError, SourceHealth, SourceProvider};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinHandle;
use walkdir::WalkDir;

/// Entries buffered ahead of the scan; the walk pauses when it is full.
const CHANNEL_CAPACITY: usize = 256;

/// The folder can sit on a network mount that freezes: every single call is
/// bounded like a remote call (ADR-004).
const DEADLINE: Duration = Duration::from_secs(5);

/// Longest silence between two listed entries. Far above `DEADLINE`: nothing
/// is sent for folders, `sort_by_file_name` reads a whole folder before
/// yielding, and a disk in standby takes seconds to spin up.
const WALK_GAP: Duration = Duration::from_secs(60);

type Item = Result<SourceEntry, SourceError>;

pub struct LocalFolderProvider {
    root: Arc<Root>,
    /// Shared with the other disk-heavy blocking work (audio tags), so scans
    /// cannot exhaust the blocking pool (ARCHITECTURE §3, execution model).
    walk_permits: Arc<Semaphore>,
}

impl LocalFolderProvider {
    pub fn new(root: impl Into<PathBuf>, walk_permits: Arc<Semaphore>) -> Self {
        Self {
            root: Arc::new(Root::new(root.into(), "/proc/self/mounts", "/etc/fstab")),
            walk_permits,
        }
    }
}

#[async_trait]
impl SourceProvider for LocalFolderProvider {
    async fn health(&self) -> SourceHealth {
        match blocking(&self.root, Root::check).await {
            Ok(_) => SourceHealth::Online,
            Err(_) => SourceHealth::Unreachable,
        }
    }

    fn enumerate(&self) -> BoxStream<'_, Item> {
        blocking_stream(Arc::clone(&self.root), Arc::clone(&self.walk_permits), walk)
    }

    async fn locate(&self, entry: &EntryRef) -> Result<PlaybackLocator, SourceError> {
        let entry = entry.clone();
        let path = blocking(&self.root, move |root| resolve(root, &entry)).await?;
        Ok(PlaybackLocator::LocalPath(path))
    }

    // Playback path: plain `spawn_blocking`, never queued behind a scan's permit.
    async fn read_at(
        &self,
        entry: &EntryRef,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, SourceError> {
        let (entry, len) = (entry.clone(), buf.len());
        let chunk = blocking(&self.root, move |root| {
            let path = resolve(root, &entry)?;
            let mut chunk = vec![0; len];
            let n = File::open(&path)
                .and_then(|file| file.read_at(&mut chunk, offset))
                .map_err(|e| io_error(root, &entry, e))?;
            chunk.truncate(n);
            Ok(chunk)
        })
        .await?;
        buf[..chunk.len()].copy_from_slice(&chunk);
        Ok(chunk.len())
    }
}

/// The source folder, and what it takes to tell an outage from an empty folder.
struct Root {
    path: PathBuf,
    mounts: PathBuf,
    fstab: PathBuf,
    /// Mount points at or under the root seen mounted: if one stops being
    /// mounted, its disk is gone even when nothing declares it in fstab.
    seen_mounted: Mutex<HashSet<PathBuf>>,
    /// Calls given up after their deadline whose thread is still blocked.
    stuck: AtomicUsize,
}

/// A reachable root: its canonical path, and the mount points below it whose
/// disk is missing. What they held is unknown, not deleted (C6).
struct Checked {
    path: PathBuf,
    missing: Vec<PathBuf>,
}

impl Root {
    fn new(path: PathBuf, mounts: impl Into<PathBuf>, fstab: impl Into<PathBuf>) -> Self {
        Self {
            path,
            mounts: mounts.into(),
            fstab: fstab.into(),
            seen_mounted: Mutex::default(),
            stuck: AtomicUsize::new(0),
        }
    }

    /// A missing folder is an outage, and so is a mount point whose disk is
    /// gone: the folder under `/mnt` stays, empty, and must not read as
    /// "every file deleted" (C6).
    fn check(&self) -> Result<Checked, SourceError> {
        let path = self
            .path
            .canonicalize()
            .ok()
            .filter(|p| p.is_dir())
            .ok_or_else(|| self.unreachable("dossier absent"))?;
        fs::read_dir(&path).map_err(|_| self.unreachable("dossier illisible"))?;
        // No mount table to read: nothing tells a folder is wrong.
        let Some(current) = mount_points(&self.mounts) else {
            return Ok(Checked {
                path,
                missing: Vec::new(),
            });
        };
        let declared: Vec<_> = mount_points(&self.fstab)
            .unwrap_or_default()
            .into_iter()
            .map(canonical_parent)
            .collect();
        let missing: BTreeSet<_> = {
            let mut seen = self
                .seen_mounted
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            seen.extend(current.iter().filter(|m| m.starts_with(&path)).cloned());
            seen.iter()
                .chain(&declared)
                .filter(|m| m.starts_with(&path) && !current.contains(*m))
                .cloned()
                .collect()
        };
        if missing.contains(&path) {
            return Err(self.unreachable("disque non monté"));
        }
        Ok(Checked {
            path,
            missing: missing.into_iter().collect(),
        })
    }

    fn unreachable(&self, why: &str) -> SourceError {
        SourceError::Unreachable(format!("{why} : {}", self.path.display()))
    }

    /// Starts a blocking call, refused at once while an earlier one is stuck:
    /// on a frozen mount every new call would block too, each holding a
    /// thread and maybe a scan permit shared with other sources (ADR-004).
    fn begin(self: &Arc<Self>) -> Result<Call, SourceError> {
        if self.stuck.load(Ordering::SeqCst) > 0 {
            return Err(self.unreachable("dossier figé"));
        }
        Ok(Call {
            root: Arc::clone(self),
            state: Arc::new(AtomicU8::new(RUNNING)),
        })
    }

    /// The caller stopped waiting for `call`: the root stays stuck until its
    /// thread returns.
    fn abandon(&self, call: &AtomicU8) {
        // Counted before the swap so the thread cannot decrement first.
        self.stuck.fetch_add(1, Ordering::SeqCst);
        if call
            .compare_exchange(RUNNING, ABANDONED, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            self.stuck.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

const RUNNING: u8 = 0;
const DONE: u8 = 1;
const ABANDONED: u8 = 2;

/// A blocking call on the root, owned by its thread. Dropped when the thread
/// returns or unwinds.
struct Call {
    root: Arc<Root>,
    state: Arc<AtomicU8>,
}

impl Drop for Call {
    fn drop(&mut self) {
        if self.state.swap(DONE, Ordering::SeqCst) == ABANDONED {
            self.root.stuck.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// Mount points listed in `table` (`/proc/self/mounts` or fstab format:
/// second field, octal escapes). `None` if the table cannot be read.
fn mount_points(table: &Path) -> Option<HashSet<PathBuf>> {
    let table = fs::read(table).ok()?;
    Some(
        table
            .split(|&b| b == b'\n')
            .filter(|line| !line.trim_ascii_start().starts_with(b"#"))
            .filter_map(|line| {
                line.split(u8::is_ascii_whitespace)
                    .filter(|field| !field.is_empty())
                    .nth(1)
            })
            .map(unescape)
            .collect(),
    )
}

/// fstab paths may go through a symbolic link while the root is canonical.
/// Only the parent is resolved: a stat on the mount point itself would block
/// if its share is frozen.
fn canonical_parent(path: PathBuf) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => parent
            .canonicalize()
            .map_or_else(|_| path.clone(), |parent| parent.join(name)),
        _ => path,
    }
}

/// Decodes the `\040`-style escapes mount tables use for spaces and the like.
/// An escape above `\377` is no byte: it is kept as written.
fn unescape(field: &[u8]) -> PathBuf {
    let mut out = Vec::with_capacity(field.len());
    let mut rest = field;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        let byte = match (b, rest) {
            (b'\\', [o1 @ b'0'..=b'7', o2 @ b'0'..=b'7', o3 @ b'0'..=b'7', ..]) => u8::try_from(
                [o1, o2, o3]
                    .iter()
                    .fold(0u16, |n, &&d| n * 8 + u16::from(d - b'0')),
            )
            .ok(),
            _ => None,
        };
        match byte {
            Some(byte) => {
                out.push(byte);
                rest = &rest[3..];
            }
            None => out.push(b),
        }
    }
    PathBuf::from(OsString::from_vec(out))
}

async fn blocking<T: Send + 'static>(
    root: &Arc<Root>,
    f: impl FnOnce(&Root) -> Result<T, SourceError> + Send + 'static,
) -> Result<T, SourceError> {
    let call = root.begin()?;
    let state = Arc::clone(&call.state);
    let task = tokio::task::spawn_blocking(move || f(&call.root));
    match tokio::time::timeout(DEADLINE, task).await {
        Err(_) => {
            root.abandon(&state);
            Err(SourceError::Timeout)
        }
        Ok(Err(e)) => Err(SourceError::Io(e.to_string())),
        Ok(Ok(result)) => result,
    }
}

/// Runs `produce` on the blocking pool behind a permit and streams what it
/// sends. Lazy: nothing runs until the stream is polled; dropping the stream
/// drops the receiver, which stops `produce` at its next send.
///
/// A stream ending without an error must mean a complete listing: if
/// `produce` panics or is cancelled (runtime shutdown), a last error item says
/// so, and a producer silent for longer than `WALK_GAP` ends it with `Timeout`.
fn blocking_stream(
    root: Arc<Root>,
    permits: Arc<Semaphore>,
    produce: impl FnOnce(&Root, &mpsc::Sender<Item>) + Send + 'static,
) -> BoxStream<'static, Item> {
    struct Walk {
        rx: mpsc::Receiver<Item>,
        task: JoinHandle<()>,
        state: Arc<AtomicU8>,
        root: Arc<Root>,
    }

    stream::once(async move {
        let call = match root.begin() {
            Ok(call) => call,
            Err(frozen) => return stream::iter([Err(frozen)]).boxed(),
        };
        let Ok(permit) = permits.acquire_owned().await else {
            return stream::iter([Err(SourceError::Io("arrêt en cours".into()))]).boxed();
        };
        let state = Arc::clone(&call.state);
        let (tx, rx) = mpsc::channel(CHANNEL_CAPACITY);
        let task = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            produce(&call.root, &tx);
        });
        let walk = Walk {
            rx,
            task,
            state,
            root,
        };
        stream::unfold(Some(walk), |walk| async move {
            let mut walk = walk?;
            match tokio::time::timeout(WALK_GAP, walk.rx.recv()).await {
                Ok(Some(item)) => Some((item, Some(walk))),
                // The sender is dropped when `produce` returns or unwinds:
                // only the join result tells the two apart.
                Ok(None) => match walk.task.await {
                    Ok(()) => None,
                    Err(e) => Some((
                        Err(SourceError::Io(format!("parcours interrompu : {e}"))),
                        None,
                    )),
                },
                Err(_) => {
                    walk.root.abandon(&walk.state);
                    Some((Err(SourceError::Timeout), None))
                }
            }
        })
        .boxed()
    })
    .flatten()
    .boxed()
}

/// Sends every regular file under the root. Symbolic links are skipped:
/// following them could loop or leave the source, and a dangling one would
/// make every listing incomplete.
fn walk(root: &Root, tx: &mpsc::Sender<Item>) {
    let Checked { path, missing } = match root.check() {
        Ok(checked) => checked,
        Err(outage) => {
            let _ = tx.blocking_send(Err(outage));
            return;
        }
    };
    for dir in &missing {
        let item = match entry_ref(&path, dir) {
            Ok(entry) => SourceError::Unlisted(entry),
            // `Unsupported` would let the scan delete what the disk held.
            Err(_) => SourceError::Io(format!("disque non monté : {}", dir.display())),
        };
        if tx.blocking_send(Err(item)).is_err() {
            return;
        }
    }
    let mut walker = WalkDir::new(&path).sort_by_file_name().into_iter();
    while let Some(result) = walker.next() {
        let item = match result {
            Ok(e) if e.depth() == 0 => continue,
            // Already reported as `Unlisted` above.
            Ok(e) if e.file_type().is_dir() && missing.iter().any(|m| m == e.path()) => {
                walker.skip_current_dir();
                continue;
            }
            Ok(e) => {
                let file_type = e.file_type();
                if !file_type.is_file() && !file_type.is_dir() {
                    continue;
                }
                match entry_ref(&path, e.path()) {
                    Ok(_) if file_type.is_dir() => continue,
                    Ok(entry) => match file_entry(entry, &e) {
                        Some(item) => item,
                        None => continue,
                    },
                    // Nothing under a folder we cannot name can be named either.
                    Err(unsupported) => {
                        if file_type.is_dir() {
                            walker.skip_current_dir();
                        }
                        Err(unsupported)
                    }
                }
            }
            Err(e) => {
                // A disk pulled mid-walk is an outage, not a pile of bad folders.
                if let Err(outage) = root.check() {
                    let _ = tx.blocking_send(Err(outage));
                    return;
                }
                if e.depth() == 0 {
                    Err(root.unreachable("dossier illisible"))
                } else if e
                    .io_error()
                    .is_some_and(|io| io.kind() == ErrorKind::NotFound)
                {
                    // Deleted while being listed: it is gone, nothing to report.
                    continue;
                } else {
                    match e.path().map(|p| entry_ref(&path, p)) {
                        Some(Ok(entry)) => Err(SourceError::Unlisted(entry)),
                        Some(Err(unsupported)) => Err(unsupported),
                        None => Err(SourceError::Io(e.to_string())),
                    }
                }
            }
        };
        if tx.blocking_send(item).is_err() {
            return;
        }
    }
}

fn entry_ref(root: &Path, path: &Path) -> Result<EntryRef, SourceError> {
    let unsupported = || SourceError::Unsupported(path.display().to_string());
    let rel = path
        .strip_prefix(root)
        .ok()
        .and_then(Path::to_str)
        .ok_or_else(unsupported)?;
    EntryRef::new(rel).map_err(|_| unsupported())
}

/// `None` when the file vanished between listing and `stat`: it is deleted.
fn file_entry(entry: EntryRef, e: &walkdir::DirEntry) -> Option<Item> {
    let meta = match e.metadata() {
        Ok(meta) => meta,
        Err(err)
            if err
                .io_error()
                .is_some_and(|io| io.kind() == ErrorKind::NotFound) =>
        {
            return None;
        }
        Err(_) => return Some(Err(SourceError::Unlisted(entry))),
    };
    let modified_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    Some(Ok(SourceEntry {
        entry,
        size: meta.len(),
        modified_ms,
    }))
}

/// Absolute path of `entry`, refusing anything that resolves outside the root
/// (a symbolic link inside the folder pointing elsewhere, say).
fn resolve(root: &Root, entry: &EntryRef) -> Result<PathBuf, SourceError> {
    let Checked {
        path: base,
        missing,
    } = root.check()?;
    let joined = entry
        .components()
        .fold(base.clone(), |path, part| path.join(part));
    if missing.iter().any(|m| joined.starts_with(m)) {
        return Err(root.unreachable("disque non monté"));
    }
    let path = joined
        .canonicalize()
        .map_err(|e| io_error(root, entry, e))?;
    if !path.starts_with(&base) {
        return Err(SourceError::InvalidEntry(entry.to_string()));
    }
    if !path.is_file() {
        return Err(SourceError::NotFound(entry.clone()));
    }
    Ok(path)
}

fn io_error(root: &Root, entry: &EntryRef, e: std::io::Error) -> SourceError {
    if let Err(outage) = root.check() {
        outage
    } else if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) {
        SourceError::NotFound(entry.clone())
    } else {
        SourceError::Io(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables(dir: &Path, mounts: &str, fstab: &str) -> (PathBuf, PathBuf) {
        let (m, f) = (dir.join("mounts"), dir.join("fstab"));
        fs::write(&m, mounts).unwrap();
        fs::write(&f, fstab).unwrap();
        (m, f)
    }

    #[test]
    fn unmounted_mount_point_is_unreachable_not_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let media = tmp.path().join("ma musique");
        fs::create_dir(&media).unwrap();
        let escaped = media
            .canonicalize()
            .unwrap()
            .display()
            .to_string()
            .replace(' ', "\\040");
        let line = format!("/dev/sdb1 {escaped} ext4 defaults 0 2\n");

        let (m, f) = tables(tmp.path(), &line, &line);
        let root = Root::new(media.clone(), &m, &f);
        assert!(root.check().is_ok());

        fs::write(&m, "").unwrap();
        assert!(matches!(root.check(), Err(SourceError::Unreachable(_))));

        // Gone from fstab, but seen mounted before: still an outage.
        fs::write(&f, format!("# {line}")).unwrap();
        assert!(matches!(root.check(), Err(SourceError::Unreachable(_))));
        // A plain folder, never mounted: fine.
        assert!(Root::new(media, &m, &f).check().is_ok());
    }

    #[tokio::test]
    async fn interrupted_producer_ends_with_an_error() {
        let root = Arc::new(Root::new("/".into(), "/nonexistent", "/nonexistent"));
        let items: Vec<_> = blocking_stream(root, Arc::new(Semaphore::new(1)), |_, tx| {
            let entry = EntryRef::new("a.mkv").unwrap();
            tx.blocking_send(Ok(SourceEntry {
                entry,
                size: 1,
                modified_ms: 0,
            }))
            .unwrap();
            panic!("walk crashed");
        })
        .collect()
        .await;
        assert!(
            matches!(items.as_slice(), [Ok(_), Err(SourceError::Io(_))]),
            "{items:?}"
        );
    }

    async fn listed(root: Root) -> Vec<Item> {
        blocking_stream(Arc::new(root), Arc::new(Semaphore::new(1)), walk)
            .collect()
            .await
    }

    #[tokio::test]
    async fn unmounted_disk_below_the_root_is_unlisted_not_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        fs::create_dir_all(lib.join("Ext")).unwrap();
        fs::write(lib.join("Ext/a.mkv"), b"a").unwrap();
        fs::write(lib.join("b.mkv"), b"b").unwrap();
        let ext = lib.canonicalize().unwrap().join("Ext");
        let line = format!("/dev/sdc1 {} ext4 defaults 0 2\n", ext.display());
        let (m, f) = tables(tmp.path(), &line, "");
        let ext_ref = EntryRef::new("Ext").unwrap();

        let root = Root::new(lib.clone(), &m, &f);
        let ids: Vec<_> = listed(Root::new(lib.clone(), &m, &f))
            .await
            .into_iter()
            .map(|i| i.unwrap().entry.to_string())
            .collect();
        assert_eq!(ids, ["Ext/a.mkv", "b.mkv"]);
        assert!(root.check().is_ok());

        fs::write(&m, "").unwrap();
        let items = listed(root).await;
        assert!(
            matches!(
                items.as_slice(),
                [Err(SourceError::Unlisted(e)), Ok(b)] if *e == ext_ref && b.entry.as_str() == "b.mkv"
            ),
            "{items:?}"
        );

        // Declared in fstab through a symbolic link, never seen mounted.
        std::os::unix::fs::symlink(&lib, tmp.path().join("lien")).unwrap();
        let via_link = format!(
            "/dev/sdc1 {}/lien/Ext ext4 defaults 0 2\n",
            tmp.path().display()
        );
        fs::write(&f, via_link).unwrap();
        let root = Root::new(lib, &m, &f);
        assert!(matches!(
            resolve(&root, &EntryRef::new("Ext/a.mkv").unwrap()),
            Err(SourceError::Unreachable(_))
        ));
        let items = listed(root).await;
        assert!(
            matches!(items.first(), Some(Err(SourceError::Unlisted(e))) if *e == ext_ref),
            "{items:?}"
        );
    }

    #[test]
    fn a_stuck_call_refuses_new_ones_until_it_returns() {
        let root = Arc::new(Root::new("/".into(), "/nonexistent", "/nonexistent"));

        let stuck = root.begin().unwrap();
        root.abandon(&stuck.state);
        assert!(matches!(root.begin(), Err(SourceError::Unreachable(_))));
        drop(stuck);
        assert!(root.begin().is_ok());

        // Given up just after it returned: nothing stays stuck.
        let done = root.begin().unwrap();
        let state = Arc::clone(&done.state);
        drop(done);
        root.abandon(&state);
        assert!(root.begin().is_ok());
    }

    #[test]
    fn mount_table_escapes() {
        assert_eq!(
            unescape(br"/mnt/ma\040musique"),
            Path::new("/mnt/ma musique")
        );
        assert_eq!(unescape(br"/mnt/a\777"), Path::new(r"/mnt/a\777"));
    }
}
