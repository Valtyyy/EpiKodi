//! `SourceProvider` for a local folder: the simplest source and the reference
//! for tests (ARCHITECTURE §4).

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::{self, BoxStream};
use om_core::{EntryRef, PlaybackLocator, SourceEntry, SourceError, SourceHealth, SourceProvider};
use tokio::sync::{Semaphore, mpsc};
use walkdir::WalkDir;

/// Entries buffered ahead of the scan; the walk pauses when it is full.
const CHANNEL_CAPACITY: usize = 256;

type Item = Result<SourceEntry, SourceError>;

pub struct LocalFolderProvider {
    root: PathBuf,
    /// Shared with the other disk-heavy blocking work (audio tags), so scans
    /// cannot exhaust the blocking pool (ARCHITECTURE §3, execution model).
    walk_permits: Arc<Semaphore>,
}

impl LocalFolderProvider {
    pub fn new(root: impl Into<PathBuf>, walk_permits: Arc<Semaphore>) -> Self {
        Self {
            root: root.into(),
            walk_permits,
        }
    }
}

#[async_trait]
impl SourceProvider for LocalFolderProvider {
    async fn health(&self) -> SourceHealth {
        let root = self.root.clone();
        let readable = blocking(move || Ok(std::fs::read_dir(&root).is_ok())).await;
        match readable {
            Ok(true) => SourceHealth::Online,
            _ => SourceHealth::Unreachable,
        }
    }

    fn enumerate(&self) -> BoxStream<'_, Item> {
        let root = self.root.clone();
        let permits = Arc::clone(&self.walk_permits);
        // Lazy: nothing runs until the stream is polled. Dropping the stream
        // drops the receiver, which stops the walk at its next send.
        stream::once(async move {
            let (tx, rx) = mpsc::channel(CHANNEL_CAPACITY);
            match permits.acquire_owned().await {
                Ok(permit) => {
                    tokio::task::spawn_blocking(move || {
                        walk(&root, &tx);
                        drop(permit);
                    });
                }
                Err(_) => {
                    let _ = tx.try_send(Err(SourceError::Io("arrêt en cours".into())));
                }
            }
            stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|item| (item, rx))
            })
        })
        .flatten()
        .boxed()
    }

    async fn locate(&self, entry: &EntryRef) -> Result<PlaybackLocator, SourceError> {
        let (root, entry) = (self.root.clone(), entry.clone());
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
        let (root, entry, len) = (self.root.clone(), entry.clone(), buf.len());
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

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, SourceError> + Send + 'static,
) -> Result<T, SourceError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| SourceError::Io(e.to_string()))?
}

/// Sends every regular file under `root`. Symbolic links are skipped: following
/// them could loop or leave the source, and a dangling one would make every
/// listing incomplete.
fn walk(root: &Path, tx: &mpsc::Sender<Item>) {
    // A missing root (unplugged disk, deleted folder) is an outage, not an
    // empty folder: reporting it as such keeps the scan from deleting anything.
    if !root.is_dir() {
        let _ = tx.blocking_send(Err(unreachable(root)));
        return;
    }
    let walker = WalkDir::new(root).sort_by_file_name().into_iter();
    for result in walker {
        let item = match result {
            Ok(e) if !e.file_type().is_file() => continue,
            Ok(e) => to_entry(root, &e),
            Err(e) => Err(SourceError::Io(e.to_string())),
        };
        if tx.blocking_send(item).is_err() {
            return;
        }
    }
}

fn to_entry(root: &Path, e: &walkdir::DirEntry) -> Item {
    let rel = e
        .path()
        .strip_prefix(root)
        .ok()
        .and_then(Path::to_str)
        .ok_or_else(|| SourceError::Io(format!("nom illisible : {}", e.path().display())))?;
    let entry = EntryRef::new(rel)?;
    let meta = e
        .metadata()
        .map_err(|err| SourceError::Io(err.to_string()))?;
    let modified_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    Ok(SourceEntry {
        entry,
        size: meta.len(),
        modified_ms,
    })
}

/// Absolute path of `entry`, refusing anything that resolves outside `root`
/// (a symbolic link inside the folder pointing elsewhere, say).
fn resolve(root: &Path, entry: &EntryRef) -> Result<PathBuf, SourceError> {
    let root = root.canonicalize().map_err(|_| unreachable(root))?;
    let path = entry
        .components()
        .fold(root.clone(), |path, part| path.join(part))
        .canonicalize()
        .map_err(|e| io_error(&root, entry, e))?;
    if !path.starts_with(&root) {
        return Err(SourceError::InvalidEntry(entry.to_string()));
    }
    if !path.is_file() {
        return Err(SourceError::NotFound(entry.clone()));
    }
    Ok(path)
}

fn io_error(root: &Path, entry: &EntryRef, e: std::io::Error) -> SourceError {
    if !root.is_dir() {
        unreachable(root)
    } else if e.kind() == std::io::ErrorKind::NotFound {
        SourceError::NotFound(entry.clone())
    } else {
        SourceError::Io(e.to_string())
    }
}

fn unreachable(root: &Path) -> SourceError {
    SourceError::Unreachable(format!("dossier absent : {}", root.display()))
}
