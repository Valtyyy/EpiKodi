//! `SourceProvider` for an SMB share, over the `smb` crate with the guardrails
//! of ADR-004: an outer deadline on every remote call, a client thrown away
//! after any network error, guest access through `/GUEST`, refused
//! credentials kept apart from outages.
//!
//! One provider per source, each with its own client and no shared lock: a
//! frozen or slow share only ever delays its own calls (C6).

mod client;
mod client_port;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::{self, BoxStream};
use om_core::{
    CredentialRef, CredentialStore, EntryRef, PlaybackLocator, SecretError, SecretValue,
    SourceEntry, SourceError, SourceHealth, SourceProvider,
};
use tokio::task::JoinSet;

use client_port::{DirItem, SmbAuth, SmbConnector, SmbFailure, SmbFile, SmbShare};
pub use om_core::{InvalidSmbLocation, SmbLocation};

/// Every remote call: connect and logon, open, each listed item, one read (ADR-004 rule 1).
const DEADLINE: Duration = Duration::from_secs(5);
/// Logging off blocks 10 s on a frozen server (spike 2.3 §3.3): bounded and detached.
const CLOSE_DEADLINE: Duration = Duration::from_secs(2);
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
    slot: Mutex<Option<Arc<Session>>>,
    /// One logon at a time for this source only.
    connecting: tokio::sync::Mutex<()>,
    /// Password the server last refused. Not retried until the keyring holds
    /// another one: each failed logon counts toward the account lockout of a
    /// Windows domain, and the health monitor probes on its own.
    refused: Mutex<Option<SecretValue>>,
}

/// A logged-on client and the files it opened: both go when it is discarded.
struct Session {
    share: Arc<dyn SmbShare>,
    /// Most recently used first. A handle evicted here stays valid for a read
    /// still holding it, and closes itself when the last holder drops it.
    files: Mutex<VecDeque<(EntryRef, Arc<dyn SmbFile>)>>,
}

impl Session {
    fn cached(&self, entry: &EntryRef) -> Option<Arc<dyn SmbFile>> {
        let mut files = lock(&self.files);
        let at = files.iter().position(|(e, _)| e == entry)?;
        let hit = files.remove(at)?;
        let file = hit.1.clone();
        files.push_front(hit);
        Some(file)
    }

    fn remember(&self, entry: &EntryRef, file: Arc<dyn SmbFile>) {
        let mut files = lock(&self.files);
        files.retain(|(e, _)| e != entry);
        files.push_front((entry.clone(), file));
        files.truncate(OPEN_FILES);
    }

    fn forget(&self, entry: &EntryRef) {
        lock(&self.files).retain(|(e, _)| e != entry);
    }
}

enum Failure {
    Smb(SmbFailure),
    Timeout,
    Keyring(SecretError),
    /// No password to try, or one the server already refused.
    Refused,
}

impl Failure {
    fn poisons_client(&self) -> bool {
        match self {
            Failure::Timeout => true,
            Failure::Smb(f) => f.poisons_client(),
            Failure::Keyring(_) | Failure::Refused => false,
        }
    }
}

/// Bounds one call; the crate's own timeout reads like ours (whichever fires first).
async fn deadline<T>(call: impl Future<Output = Result<T, SmbFailure>>) -> Result<T, Failure> {
    match tokio::time::timeout(DEADLINE, call).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(SmbFailure::Timeout)) | Err(_) => Err(Failure::Timeout),
        Ok(Err(failure)) => Err(Failure::Smb(failure)),
    }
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
            });
        };
        let user = match &self.location.domain {
            Some(domain) => format!("{domain}\\{user}"),
            None => user.clone(),
        };
        // No keyring means no logon: there is no plaintext fallback (ADR-004 rule 6).
        let key = self.credential.as_ref().ok_or(Failure::Refused)?;
        let password = self
            .credentials
            .get(key)
            .await
            .map_err(Failure::Keyring)?
            .ok_or(Failure::Refused)?;
        if lock(&self.refused).as_ref() == Some(&password) {
            return Err(Failure::Refused);
        }
        Ok(SmbAuth { user, password })
    }

    fn current(&self) -> Option<Arc<Session>> {
        lock(&self.slot).clone()
    }

    async fn session(&self) -> Result<Arc<Session>, Failure> {
        if let Some(session) = self.current() {
            return Ok(session);
        }
        let _connecting = self.connecting.lock().await;
        if let Some(session) = self.current() {
            return Ok(session);
        }
        let auth = self.auth().await?;
        // The crate does not bound `share_connect` on a frozen host (spike 2.3 §3.1).
        let share = match deadline(self.connector.connect(&self.location, &auth)).await {
            Ok(share) => share,
            Err(Failure::Smb(SmbFailure::Auth)) => {
                if !self.location.is_guest() {
                    *lock(&self.refused) = Some(auth.password);
                }
                return Err(Failure::Refused);
            }
            // At logon, `Access Denied` means these credentials may not open
            // the share (guest on an authenticated share): refused, not an
            // outage. The logon itself succeeded, so it is retried later.
            Err(Failure::Smb(SmbFailure::Denied)) => return Err(Failure::Refused),
            Err(failure) => return Err(failure),
        };
        *lock(&self.refused) = None;
        let session = Arc::new(Session {
            share,
            files: Mutex::new(VecDeque::new()),
        });
        *lock(&self.slot) = Some(session.clone());
        Ok(session)
    }

    /// Drops `session` if it is still the current one; the next call logs on again.
    fn discard(&self, session: &Arc<Session>) {
        let mut slot = lock(&self.slot);
        if slot.as_ref().is_some_and(|s| Arc::ptr_eq(s, session)) {
            *slot = None;
            let share = session.share.clone();
            detach(async move { share.close().await });
        }
    }

    /// One remote call under the deadline. A client that failed is never reused.
    async fn bounded<T>(
        &self,
        session: &Arc<Session>,
        call: impl Future<Output = Result<T, SmbFailure>>,
    ) -> Result<T, Failure> {
        deadline(call).await.inspect_err(|failure| {
            if failure.poisons_client() {
                self.discard(session);
            }
        })
    }

    /// `missing` is what a server answering "no such path" means here: a
    /// missing file, an unlisted folder, or a missing source root. Only a
    /// server that answered can say so, an outage never maps to it (C6).
    fn source_error(&self, failure: Failure, missing: SourceError) -> SourceError {
        match failure {
            Failure::Timeout | Failure::Smb(SmbFailure::Timeout) => SourceError::Timeout,
            Failure::Keyring(e) => SourceError::Unreachable(e.to_string()),
            Failure::Refused | Failure::Smb(SmbFailure::Auth) => SourceError::CredentialsRefused,
            Failure::Smb(SmbFailure::Network(reason)) => {
                SourceError::Unreachable(format!("{} ({reason})", self.location))
            }
            Failure::Smb(SmbFailure::NoShare) => {
                SourceError::Unreachable(format!("partage introuvable : {}", self.location))
            }
            Failure::Smb(SmbFailure::NotFound) => missing,
            Failure::Smb(SmbFailure::Denied) => SourceError::Io("accès refusé".into()),
            Failure::Smb(SmbFailure::Other(reason)) => SourceError::Io(reason),
        }
    }

    fn file_error(&self, failure: Failure, entry: &EntryRef) -> SourceError {
        self.source_error(failure, SourceError::NotFound(entry.clone()))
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

    /// Lists one folder (`None`: the source root). Each item has its own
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

    fn absorb(&self, walk: &mut Walk, (dir, listed): Listed) {
        let items = match listed {
            Ok(items) => items,
            // Only this subtree is unknown: the rest of the listing stays usable.
            Err(Failure::Smb(SmbFailure::Denied | SmbFailure::NotFound)) if dir.is_some() => {
                walk.out.extend(dir.map(|d| Err(SourceError::Unlisted(d))));
                return;
            }
            Err(failure) => {
                let root_missing =
                    SourceError::Unreachable(format!("dossier introuvable : {}", self.location));
                walk.fail(self.source_error(failure, root_missing));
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
            let Ok(entry) = EntryRef::new(format!("{prefix}{name}")) else {
                walk.out
                    .push_back(Err(SourceError::Unsupported(format!("{prefix}{name}"))));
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

    /// Opens `entry` and caches the handle for the next reads.
    async fn open(&self, entry: &EntryRef) -> Result<(Arc<Session>, Arc<dyn SmbFile>), Failure> {
        let session = self.session().await?;
        let path = self.location.remote_path(entry.components());
        let file = self
            .bounded(&session, session.share.open_file(&path))
            .await?;
        session.remember(entry, file.clone());
        Ok((session, file))
    }

    async fn file(&self, entry: &EntryRef) -> Result<(Arc<Session>, Arc<dyn SmbFile>), Failure> {
        let session = self.session().await?;
        match session.cached(entry) {
            Some(file) => Ok((session, file)),
            None => self.open(entry).await,
        }
    }
}

/// A listed folder (`None`: the source root) and its items.
type Listed = (Option<EntryRef>, Result<Vec<DirItem>, Failure>);

struct Walk {
    pending: VecDeque<Option<EntryRef>>,
    /// Each folder is listed in its own task, so its deadlines run while the
    /// scan is busy elsewhere: a slow consumer never turns into a false
    /// `Timeout`. Dropping the set aborts them.
    running: JoinSet<Listed>,
    out: VecDeque<Result<SourceEntry, SourceError>>,
}

impl Walk {
    /// Ends the listing with `error`: the scan detects no deletion (C6).
    fn fail(&mut self, error: SourceError) {
        self.out.push_back(Err(error));
        self.pending.clear();
        self.running = JoinSet::new();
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
            running: JoinSet::new(),
            out: VecDeque::new(),
        };
        stream::unfold((walk, self.inner.clone()), |(mut walk, inner)| async move {
            loop {
                // Refill first: listings keep running while `out` is drained.
                while walk.running.len() < PARALLEL_LISTINGS
                    && let Some(dir) = walk.pending.pop_front()
                {
                    walk.running.spawn(inner.clone().list(dir));
                }
                if let Some(item) = walk.out.pop_front() {
                    return Some((item, (walk, inner)));
                }
                // Empty: every folder was listed, or the walk failed.
                match walk.running.join_next().await? {
                    Ok(listed) => inner.absorb(&mut walk, listed),
                    Err(_) => walk.fail(SourceError::Io("listage interrompu".into())),
                }
            }
        })
        .boxed()
    }

    async fn locate(&self, entry: &EntryRef) -> Result<PlaybackLocator, SourceError> {
        let inner = &self.inner;
        let (_, file) = inner
            .open(entry)
            .await
            .map_err(|f| inner.file_error(f, entry))?;
        Ok(PlaybackLocator::Gateway {
            entry: entry.clone(),
            size: file.len(),
        })
    }

    async fn read_at(
        &self,
        entry: &EntryRef,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, SourceError> {
        let inner = &self.inner;
        let (session, file) = inner
            .file(entry)
            .await
            .map_err(|f| inner.file_error(f, entry))?;
        if buf.is_empty() || offset >= file.len() {
            return Ok(0);
        }
        let n = buf.len().min(MAX_READ);
        inner
            .bounded(&session, file.read_at(offset, &mut buf[..n]))
            .await
            .map_err(|f| {
                session.forget(entry);
                inner.file_error(f, entry)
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
