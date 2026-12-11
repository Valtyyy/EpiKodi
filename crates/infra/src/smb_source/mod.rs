//! `SourceProvider` for an SMB share, over the `smb` crate with the guardrails
//! of ADR-004: an outer deadline on every remote call, a client thrown away
//! after any network error, guest access through `/GUEST`, refused
//! credentials kept apart from outages.
//!
//! One provider per source, each with its own client and no shared lock: a
//! frozen or slow share only ever delays its own calls (C6).

mod client;
mod client_port;
mod location;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::{self, BoxStream, FuturesUnordered};
use om_core::{
    CredentialRef, CredentialStore, EntryRef, PlaybackLocator, SecretError, SecretValue,
    SourceEntry, SourceError, SourceHealth, SourceProvider,
};
use tokio::task::{JoinError, JoinHandle};

use client_port::{DirItem, SmbAuth, SmbConnector, SmbFailure, SmbFile, SmbShare};
pub use location::{InvalidSmbLocation, SmbLocation};

/// Every remote call: connect and logon, open, one listing batch, one read (ADR-004 rule 1).
pub(crate) const DEADLINE: Duration = Duration::from_secs(5);
/// `close()` blocks 10 s on a frozen server (spike 2.3 §3.3): bounded and detached.
pub(crate) const CLOSE_DEADLINE: Duration = Duration::from_secs(2);
/// Folders listed at once during a scan (ADR-004 rule 3).
const PARALLEL_LISTINGS: usize = 4;
/// Largest single read: the gateway asks for 1 MiB blocks (ADR-004 rule 3),
/// well under the `max_read_size` of Samba and Windows servers.
const MAX_READ: usize = 1 << 20;
/// Files kept open for the gateway, so each block does not pay an open round trip.
const OPEN_FILES: usize = 4;
/// Guest logon accepted by the crate; found in its tests, pinned by an
/// integration test against Samba (ADR-004 rule 4).
const GUEST_USER: &str = "/GUEST";

pub struct SmbSourceProvider {
    inner: Arc<Inner>,
}

struct Inner {
    location: SmbLocation,
    credential: Option<CredentialRef>,
    credentials: Arc<dyn CredentialStore>,
    connector: Arc<dyn SmbConnector>,
    slot: Mutex<Option<Session>>,
    /// One logon at a time for this source only.
    connecting: tokio::sync::Mutex<()>,
    generation: AtomicU64,
    files: Mutex<VecDeque<OpenFile>>,
    /// Password the server last refused. Not retried until the keyring holds
    /// another one: each failed logon counts toward the account lockout of a
    /// Windows domain, and the health monitor probes on its own.
    refused: Mutex<Option<SecretValue>>,
}

#[derive(Clone)]
struct Session {
    share: Arc<dyn SmbShare>,
    generation: u64,
}

struct OpenFile {
    entry: EntryRef,
    generation: u64,
    file: Arc<Handle>,
}

/// An open file, closed (bounded, detached) when its last user drops it: a
/// handle evicted from the cache stays valid for a read still using it.
struct Handle(Option<Arc<dyn SmbFile>>);

impl Handle {
    fn file(&self) -> &dyn SmbFile {
        // Only `drop` takes the file out.
        self.0.as_deref().expect("file present until drop")
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if let Some(file) = self.0.take() {
            detach(async move { file.close().await });
        }
    }
}

enum Failure {
    Smb(SmbFailure),
    Timeout,
    Keyring(SecretError),
    MissingPassword,
}

impl SmbSourceProvider {
    /// `credential` is the source's `credential_ref`. With a user in the
    /// location, the password is read from the keyring at each logon, so a
    /// changed password applies at the next connection; a user without
    /// `credential` is refused without any logon. Without a user, the share is
    /// opened as guest.
    pub fn new(
        location: SmbLocation,
        credential: Option<CredentialRef>,
        credentials: Arc<dyn CredentialStore>,
    ) -> Self {
        Self::with_connector(
            location,
            credential,
            credentials,
            Arc::new(client::SmbCrateConnector),
        )
    }

    pub(crate) fn with_connector(
        location: SmbLocation,
        credential: Option<CredentialRef>,
        credentials: Arc<dyn CredentialStore>,
        connector: Arc<dyn SmbConnector>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                location,
                credential,
                credentials,
                connector,
                slot: Mutex::new(None),
                connecting: tokio::sync::Mutex::new(()),
                generation: AtomicU64::new(0),
                files: Mutex::new(VecDeque::new()),
                refused: Mutex::new(None),
            }),
        }
    }
}

impl Inner {
    async fn auth(&self) -> Result<SmbAuth, Failure> {
        let Some(user) = &self.location.user else {
            return Ok(SmbAuth {
                user: GUEST_USER.into(),
                password: SecretValue::new(""),
                guest: true,
            });
        };
        let user = match &self.location.domain {
            Some(domain) => format!("{domain}\\{user}"),
            None => user.clone(),
        };
        // No keyring means no logon: there is no plaintext fallback (ADR-004 rule 6).
        let key = self.credential.as_ref().ok_or(Failure::MissingPassword)?;
        let password = self
            .credentials
            .get(key)
            .await
            .map_err(Failure::Keyring)?
            .ok_or(Failure::MissingPassword)?;
        Ok(SmbAuth {
            user,
            password,
            guest: false,
        })
    }

    fn current(&self) -> Option<Session> {
        lock(&self.slot).clone()
    }

    async fn session(&self) -> Result<Session, Failure> {
        if let Some(session) = self.current() {
            return Ok(session);
        }
        let _connecting = self.connecting.lock().await;
        if let Some(session) = self.current() {
            return Ok(session);
        }
        let auth = self.auth().await?;
        if !auth.guest && lock(&self.refused).as_ref() == Some(&auth.password) {
            return Err(Failure::Smb(SmbFailure::Auth));
        }
        // The crate does not bound `share_connect` on a frozen host (spike 2.3 §3.1).
        let share =
            match tokio::time::timeout(DEADLINE, self.connector.connect(&self.location, &auth))
                .await
            {
                Ok(Ok(share)) => share,
                Ok(Err(SmbFailure::Auth)) => {
                    if !auth.guest {
                        *lock(&self.refused) = Some(auth.password);
                    }
                    return Err(Failure::Smb(SmbFailure::Auth));
                }
                // At logon, `Access Denied` means these credentials may not open
                // the share (guest on an authenticated share): refused, not an
                // outage. The logon itself succeeded, so it is retried later.
                Ok(Err(SmbFailure::Denied)) => return Err(Failure::Smb(SmbFailure::Auth)),
                Ok(Err(failure)) => return Err(Failure::Smb(failure)),
                Err(_) => return Err(Failure::Timeout),
            };
        *lock(&self.refused) = None;
        let session = Session {
            share,
            generation: self.generation.fetch_add(1, Ordering::SeqCst) + 1,
        };
        *lock(&self.slot) = Some(session.clone());
        Ok(session)
    }

    /// Drops the client of `generation` if it is still the current one. Its
    /// cached files go with it; the next call logs on again.
    fn discard(&self, generation: u64) {
        let dropped = {
            let mut slot = lock(&self.slot);
            match &*slot {
                Some(s) if s.generation == generation => slot.take(),
                _ => None,
            }
        };
        let stale: VecDeque<_> = {
            let mut files = lock(&self.files);
            let (stale, kept) = files.drain(..).partition(|f| f.generation == generation);
            *files = kept;
            stale
        };
        drop(stale);
        if let Some(session) = dropped {
            detach(async move { session.share.close().await });
        }
    }

    /// One remote call under the deadline. A client that failed is never reused.
    async fn bounded<T>(
        &self,
        session: &Session,
        call: impl Future<Output = Result<T, SmbFailure>>,
    ) -> Result<T, Failure> {
        match tokio::time::timeout(DEADLINE, call).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(failure)) => {
                if failure.poisons_client() {
                    self.discard(session.generation);
                }
                Err(Failure::Smb(failure))
            }
            Err(_) => {
                self.discard(session.generation);
                Err(Failure::Timeout)
            }
        }
    }

    /// `missing` is what a server answering "no such path" means here: a
    /// missing file, an unlisted folder, or a missing source root. Only a
    /// server that answered can say so, an outage never maps to it (C6).
    fn source_error(&self, failure: Failure, missing: impl FnOnce() -> SourceError) -> SourceError {
        match failure {
            Failure::Timeout => SourceError::Timeout,
            Failure::Keyring(e) => SourceError::Unreachable(e.to_string()),
            Failure::MissingPassword | Failure::Smb(SmbFailure::Auth) => {
                SourceError::CredentialsRefused
            }
            Failure::Smb(SmbFailure::Network(reason)) => {
                SourceError::Unreachable(format!("{} ({reason})", self.location))
            }
            Failure::Smb(SmbFailure::NoShare) => {
                SourceError::Unreachable(format!("partage introuvable : {}", self.location))
            }
            Failure::Smb(SmbFailure::NotFound) => missing(),
            Failure::Smb(SmbFailure::Denied) => SourceError::Io("accès refusé".into()),
            Failure::Smb(SmbFailure::Other(reason)) => SourceError::Io(reason),
        }
    }

    fn root_missing(&self) -> SourceError {
        SourceError::Unreachable(format!("dossier introuvable : {}", self.location))
    }

    async fn probe(&self) -> Result<(), Failure> {
        let session = self.session().await?;
        let path = self.location.remote_path([]);
        let mut items = self
            .bounded(&session, session.share.list_dir(&path))
            .await?;
        self.bounded(&session, async { items.next().await.transpose() })
            .await?;
        Ok(())
    }

    /// Lists one folder (`None`: the source root). Each batch has its own
    /// deadline, so a large folder is not cut off by a single 5 s budget.
    async fn list(self: Arc<Self>, dir: Option<EntryRef>) -> Listed {
        let listed = async {
            let session = self.session().await?;
            let path = self
                .location
                .remote_path(dir.iter().flat_map(|d| d.components()));
            let mut stream = self
                .bounded(&session, session.share.list_dir(&path))
                .await?;
            let mut items = Vec::new();
            while let Some(item) = self
                .bounded(&session, async { stream.next().await.transpose() })
                .await?
            {
                items.push(item);
            }
            Ok(items)
        }
        .await;
        (dir, listed)
    }

    fn absorb(
        &self,
        walk: &mut Walk,
        dir: Option<EntryRef>,
        listed: Result<Vec<DirItem>, Failure>,
    ) {
        let items = match (listed, dir.clone()) {
            (Ok(items), _) => items,
            // Only this subtree is unknown: the rest of the listing stays usable.
            (Err(Failure::Smb(SmbFailure::Denied | SmbFailure::NotFound)), Some(dir)) => {
                walk.out.push_back(Err(SourceError::Unlisted(dir)));
                return;
            }
            (Err(failure), dir) => {
                let error = match dir {
                    None => self.source_error(failure, || self.root_missing()),
                    Some(dir) => self.source_error(failure, || SourceError::Unlisted(dir)),
                };
                walk.fail(error);
                return;
            }
        };
        let prefix = dir.as_ref().map(|d| format!("{d}/")).unwrap_or_default();
        for item in items {
            let Some(name) = item.name else {
                walk.out.push_back(Err(SourceError::Unsupported(format!(
                    "{prefix}<nom non UTF-16>"
                ))));
                continue;
            };
            let rel = format!("{prefix}{name}");
            let Ok(entry) = EntryRef::new(rel.as_str()) else {
                walk.out.push_back(Err(SourceError::Unsupported(rel)));
                continue;
            };
            match (item.is_dir, item.is_reparse) {
                // A junction or folder link can loop: not followed, and nothing
                // under it may be taken for deleted.
                (true, true) => walk.out.push_back(Err(SourceError::Unlisted(entry))),
                (true, false) => walk.pending.push_back(Some(entry)),
                // Reparse files are listed: deduplicated and cloud files carry it too.
                (false, _) => walk.out.push_back(Ok(SourceEntry {
                    entry,
                    size: item.size,
                    modified_ms: item.modified_ms,
                })),
            }
        }
    }

    /// An open handle on `entry`, from the cache unless `fresh`.
    async fn file(&self, entry: &EntryRef, fresh: bool) -> Result<(Session, Arc<Handle>), Failure> {
        let session = self.session().await?;
        if !fresh && let Some(file) = self.cached(entry, session.generation) {
            return Ok((session, file));
        }
        let path = self.location.remote_path(entry.components());
        let file = self
            .bounded(&session, session.share.open_file(&path))
            .await?;
        let file = Arc::new(Handle(Some(file)));
        self.remember(entry, session.generation, file.clone());
        Ok((session, file))
    }

    fn cached(&self, entry: &EntryRef, generation: u64) -> Option<Arc<Handle>> {
        let mut files = lock(&self.files);
        let at = files
            .iter()
            .position(|f| &f.entry == entry && f.generation == generation)?;
        let open = files.remove(at)?;
        let file = open.file.clone();
        files.push_front(open);
        Some(file)
    }

    /// Caches a handle of the current session only. Evicted handles close once
    /// their last reader is done.
    fn remember(&self, entry: &EntryRef, generation: u64, file: Arc<Handle>) {
        if self.current().map(|s| s.generation) != Some(generation) {
            return;
        }
        let evicted: Vec<_> = {
            let mut files = lock(&self.files);
            let (evicted, mut kept): (VecDeque<_>, VecDeque<_>) = files
                .drain(..)
                .partition(|f| &f.entry == entry || f.generation < generation);
            kept.push_front(OpenFile {
                entry: entry.clone(),
                generation,
                file,
            });
            let excess: Vec<_> = (OPEN_FILES..kept.len())
                .filter_map(|_| kept.pop_back())
                .collect();
            *files = kept;
            evicted.into_iter().chain(excess).collect()
        };
        drop(evicted);
    }

    fn forget(&self, entry: &EntryRef) {
        let forgotten: VecDeque<_> = {
            let mut files = lock(&self.files);
            let (forgotten, kept) = files.drain(..).partition(|f| &f.entry == entry);
            *files = kept;
            forgotten
        };
        drop(forgotten);
    }
}

/// A listed folder (`None`: the source root) and its items.
type Listed = (Option<EntryRef>, Result<Vec<DirItem>, Failure>);

/// A folder listed in its own task, so its deadlines run while the scan is
/// busy elsewhere: a slow consumer never turns into a false `Timeout`.
/// Aborted when the scan drops the stream.
struct Listing(JoinHandle<Listed>);

impl Future for Listing {
    type Output = Result<Listed, JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx)
    }
}

impl Drop for Listing {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Walk {
    pending: VecDeque<Option<EntryRef>>,
    running: FuturesUnordered<Listing>,
    out: VecDeque<Result<SourceEntry, SourceError>>,
    done: bool,
}

impl Walk {
    /// Ends the listing with `error`: the scan detects no deletion (C6).
    fn fail(&mut self, error: SourceError) {
        self.out.push_back(Err(error));
        self.done = true;
        self.pending.clear();
        self.running.clear();
    }
}

#[async_trait]
impl SourceProvider for SmbSourceProvider {
    /// `Unreachable` also covers refused credentials: the port has no state
    /// for them. The registry (#40) reads `CredentialsRefused` from the other
    /// calls (ADR-0010).
    async fn health(&self) -> SourceHealth {
        match self.inner.probe().await {
            Ok(()) => SourceHealth::Online,
            Err(_) => SourceHealth::Unreachable,
        }
    }

    // Lazy, and never ends silently on a failure: a stream that ends without
    // an error item is a complete listing.
    fn enumerate(&self) -> BoxStream<'_, Result<SourceEntry, SourceError>> {
        let walk = Walk {
            pending: VecDeque::from([None]),
            running: FuturesUnordered::new(),
            out: VecDeque::new(),
            done: false,
        };
        let inner = self.inner.clone();
        stream::unfold(walk, move |mut walk| {
            let inner = inner.clone();
            async move {
                loop {
                    if let Some(item) = walk.out.pop_front() {
                        return Some((item, walk));
                    }
                    if walk.done {
                        return None;
                    }
                    while walk.running.len() < PARALLEL_LISTINGS
                        && let Some(dir) = walk.pending.pop_front()
                    {
                        walk.running
                            .push(Listing(tokio::spawn(inner.clone().list(dir))));
                    }
                    // Empty: every folder was listed.
                    match walk.running.next().await? {
                        Ok((dir, listed)) => inner.absorb(&mut walk, dir, listed),
                        Err(_) => walk.fail(SourceError::Io("listage interrompu".into())),
                    }
                }
            }
        })
        .boxed()
    }

    async fn locate(&self, entry: &EntryRef) -> Result<PlaybackLocator, SourceError> {
        let inner = &self.inner;
        inner
            .file(entry, true)
            .await
            .map_err(|f| inner.source_error(f, || SourceError::NotFound(entry.clone())))?;
        Ok(PlaybackLocator::Gateway(entry.clone()))
    }

    async fn read_at(
        &self,
        entry: &EntryRef,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, SourceError> {
        let inner = &self.inner;
        let (session, handle) = inner
            .file(entry, false)
            .await
            .map_err(|f| inner.source_error(f, || SourceError::NotFound(entry.clone())))?;
        let file = handle.file();
        if buf.is_empty() || offset >= file.len() {
            return Ok(0);
        }
        let n = buf.len().min(MAX_READ);
        inner
            .bounded(&session, file.read_at(offset, &mut buf[..n]))
            .await
            .map_err(|f| {
                inner.forget(entry);
                inner.source_error(f, || SourceError::NotFound(entry.clone()))
            })
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs a close in the background, bounded, so a frozen server never holds a caller.
fn detach(close: impl Future<Output = ()> + Send + 'static) {
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        runtime.spawn(async move {
            let _ = tokio::time::timeout(CLOSE_DEADLINE, close).await;
        });
    }
}
