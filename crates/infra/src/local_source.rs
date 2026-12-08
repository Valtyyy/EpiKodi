//! `SourceProvider` for a local folder: the simplest source and the reference
//! for tests (ARCHITECTURE §4).

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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

/// The folder can sit on a network mount that freezes: every call, and every
/// gap between two listed entries, is bounded like a remote call (ADR-004).
/// The blocked thread cannot be cancelled, but the caller no longer waits.
const DEADLINE: Duration = Duration::from_secs(5);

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
        let root = Arc::clone(&self.root);
        match blocking(move || root.check()).await {
            Ok(_) => SourceHealth::Online,
            Err(_) => SourceHealth::Unreachable,
        }
    }

    fn enumerate(&self) -> BoxStream<'_, Item> {
        let root = Arc::clone(&self.root);
        blocking_stream(Arc::clone(&self.walk_permits), move |tx| walk(&root, tx))
    }

    async fn locate(&self, entry: &EntryRef) -> Result<PlaybackLocator, SourceError> {
        let (root, entry) = (Arc::clone(&self.root), entry.clone());
        let path = blocking(move || resolve(&root, &entry)).await?;
        Ok(PlaybackLocator::LocalPath(path))
    }

    // Playback path: plain `spawn_blocking`, never queued behind a scan's permit.
    async fn read_at(
        &self,
        entry: &EntryRef,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, SourceError> {
        let (root, entry, len) = (Arc::clone(&self.root), entry.clone(), buf.len());
        let chunk = blocking(move || {
            let path = resolve(&root, &entry)?;
            let mut chunk = vec![0; len];
            let n = File::open(&path)
                .and_then(|file| file.read_at(&mut chunk, offset))
                .map_err(|e| io_error(&root, &entry, e))?;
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
    /// Set once the folder has been seen as a mount point: if it stops being
    /// one, the disk is gone even when nothing declares it in fstab.
    seen_mounted: AtomicBool,
}

impl Root {
    fn new(path: PathBuf, mounts: impl Into<PathBuf>, fstab: impl Into<PathBuf>) -> Self {
        Self {
            path,
            mounts: mounts.into(),
            fstab: fstab.into(),
            seen_mounted: AtomicBool::new(false),
        }
    }

    /// Canonical root path, or `Unreachable`. A missing folder is an outage,
    /// and so is a mount point whose disk is gone: the folder under `/mnt`
    /// stays, empty, and must not read as "every file deleted" (C6).
    fn check(&self) -> Result<PathBuf, SourceError> {
        let path = self
            .path
            .canonicalize()
            .ok()
            .filter(|p| p.is_dir())
            .ok_or_else(|| self.unreachable("dossier absent"))?;
        fs::read_dir(&path).map_err(|_| self.unreachable("dossier illisible"))?;
        match is_mount_point(&self.mounts, &path) {
            Some(true) => self.seen_mounted.store(true, Ordering::Relaxed),
            // No mount table to read: nothing tells the folder is wrong.
            Some(false)
                if self.seen_mounted.load(Ordering::Relaxed)
                    || is_mount_point(&self.fstab, &path) == Some(true) =>
            {
                return Err(self.unreachable("disque non monté"));
            }
            None | Some(false) => {}
        }
        Ok(path)
    }

    fn unreachable(&self, why: &str) -> SourceError {
        SourceError::Unreachable(format!("{why} : {}", self.path.display()))
    }
}

/// Whether `dir` is a mount point in `table` (`/proc/self/mounts` or fstab
/// format: second field, octal escapes). `None` if the table cannot be read.
fn is_mount_point(table: &Path, dir: &Path) -> Option<bool> {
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
            .any(|field| unescape(field) == dir),
    )
}

/// Decodes the `\040`-style escapes mount tables use for spaces and the like.
fn unescape(field: &[u8]) -> PathBuf {
    let mut out = Vec::with_capacity(field.len());
    let mut rest = field;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        if let (
            b'\\',
            [
                o1 @ b'0'..=b'7',
                o2 @ b'0'..=b'7',
                o3 @ b'0'..=b'7',
                tail @ ..,
            ],
        ) = (b, rest)
        {
            let octal = [o1, o2, o3]
                .iter()
                .fold(0u16, |n, &&d| n * 8 + u16::from(d - b'0'));
            out.push(octal as u8);
            rest = tail;
        } else {
            out.push(b);
        }
    }
    PathBuf::from(OsString::from_vec(out))
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, SourceError> + Send + 'static,
) -> Result<T, SourceError> {
    match tokio::time::timeout(DEADLINE, tokio::task::spawn_blocking(f)).await {
        Err(_) => Err(SourceError::Timeout),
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
/// so, and a producer silent for longer than `DEADLINE` ends it with `Timeout`.
fn blocking_stream(
    permits: Arc<Semaphore>,
    produce: impl FnOnce(&mpsc::Sender<Item>) + Send + 'static,
) -> BoxStream<'static, Item> {
    enum State {
        Running(mpsc::Receiver<Item>, JoinHandle<()>),
        Done,
    }

    stream::once(async move {
        let Ok(permit) = permits.acquire_owned().await else {
            return stream::iter([Err(SourceError::Io("arrêt en cours".into()))]).boxed();
        };
        let (tx, rx) = mpsc::channel(CHANNEL_CAPACITY);
        let task = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            produce(&tx);
        });
        stream::unfold(State::Running(rx, task), |state| async move {
            let State::Running(mut rx, task) = state else {
                return None;
            };
            match tokio::time::timeout(DEADLINE, rx.recv()).await {
                Ok(Some(item)) => Some((item, State::Running(rx, task))),
                // The sender is dropped when `produce` returns or unwinds:
                // only the join result tells the two apart.
                Ok(None) => match task.await {
                    Ok(()) => None,
                    Err(e) => Some((
                        Err(SourceError::Io(format!("parcours interrompu : {e}"))),
                        State::Done,
                    )),
                },
                Err(_) => Some((Err(SourceError::Timeout), State::Done)),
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
    let path = match root.check() {
        Ok(path) => path,
        Err(outage) => {
            let _ = tx.blocking_send(Err(outage));
            return;
        }
    };
    let mut walker = WalkDir::new(&path).sort_by_file_name().into_iter();
    while let Some(result) = walker.next() {
        let item = match result {
            Ok(e) if e.depth() == 0 => continue,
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
    let base = root.check()?;
    let path = entry
        .components()
        .fold(base.clone(), |path, part| path.join(part))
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
    } else if e.kind() == ErrorKind::NotFound {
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
        let items: Vec<_> = blocking_stream(Arc::new(Semaphore::new(1)), |tx| {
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
}
