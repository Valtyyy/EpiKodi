//! Guardrails of ADR-004 against a fake client with programmable failures.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream;
use om_core::testing::MemoryCredentialStore;
use om_core::{
    CredentialRef, CredentialStore, EntryRef, PlaybackLocator, SourceEntry, SourceError,
    SourceHealth, SourceProvider,
};
use tokio::time::Instant;

use super::client_port::{
    DirItem, DirStream, SmbAuth, SmbConnector, SmbFailure, SmbFile, SmbShare,
};
use super::{DEADLINE, MAX_READ, SmbLocation, SmbSourceProvider};

#[derive(Clone, Default)]
enum Mode {
    #[default]
    Ok,
    Fail(SmbFailure),
    /// Never answers, like a paused server.
    Freeze,
}

impl Mode {
    async fn apply(&self) -> Result<(), SmbFailure> {
        match self {
            Mode::Ok => Ok(()),
            Mode::Fail(f) => Err(f.clone()),
            Mode::Freeze => std::future::pending().await,
        }
    }
}

/// In-memory share. Paths are `\`-separated, relative to the share root.
#[derive(Default)]
struct Fake {
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    reparse: Mutex<BTreeSet<String>>,
    unreadable_names: Mutex<BTreeSet<String>>,
    password: Mutex<Option<String>>,
    connect: Mutex<Mode>,
    list_faults: Mutex<BTreeMap<String, Mode>>,
    read: Mutex<Mode>,
    /// Added to every call, like a slow link.
    latency: Mutex<Duration>,
    /// Latency of listing one folder, overriding `latency`.
    list_latency: Mutex<BTreeMap<String, Duration>>,
    /// Shares from an older epoch get `Network` errors (server restarted).
    epoch: AtomicUsize,
    connects: AtomicUsize,
    opens: AtomicUsize,
    closes: AtomicUsize,
    auths: Mutex<Vec<(String, bool, String)>>,
}

impl Fake {
    fn put(&self, path: &str, data: &[u8]) {
        self.files
            .lock()
            .unwrap()
            .insert(path.into(), data.to_vec());
    }

    fn set_connect(&self, mode: Mode) {
        *self.connect.lock().unwrap() = mode;
    }

    fn set_list_fault(&self, dir: &str, mode: Mode) {
        self.list_faults.lock().unwrap().insert(dir.into(), mode);
    }

    fn set_read(&self, mode: Mode) {
        *self.read.lock().unwrap() = mode;
    }

    fn restart_server(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }

    fn connects(&self) -> usize {
        self.connects.load(Ordering::SeqCst)
    }

    async fn delay(&self) {
        let latency = *self.latency.lock().unwrap();
        round_trip(latency).await;
    }

    fn children(&self, dir: &str) -> Option<Vec<DirItem>> {
        let files = self.files.lock().unwrap();
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}\\")
        };
        let mut seen = BTreeSet::new();
        let mut items = Vec::new();
        for (path, data) in files.iter() {
            let Some(rest) = path.strip_prefix(&prefix) else {
                continue;
            };
            let (name, is_dir) = match rest.split_once('\\') {
                Some((name, _)) => (name, true),
                None => (rest, false),
            };
            if !seen.insert(name.to_owned()) {
                continue;
            }
            items.push(DirItem {
                name: Some(name.to_owned()),
                is_dir,
                is_reparse: self
                    .reparse
                    .lock()
                    .unwrap()
                    .contains(&format!("{prefix}{name}")),
                size: if is_dir { 0 } else { data.len() as u64 },
                modified_ms: 1_700_000_000_000,
            });
        }
        if self.unreadable_names.lock().unwrap().contains(dir) {
            items.push(DirItem {
                name: None,
                is_dir: false,
                is_reparse: false,
                size: 1,
                modified_ms: 0,
            });
        }
        let exists = dir.is_empty() || !items.is_empty();
        exists.then_some(items)
    }
}

struct FakeConnector(Arc<Fake>);

#[async_trait]
impl SmbConnector for FakeConnector {
    async fn connect(
        &self,
        _location: &SmbLocation,
        auth: &SmbAuth,
    ) -> Result<Arc<dyn SmbShare>, SmbFailure> {
        let fake = &self.0;
        fake.connects.fetch_add(1, Ordering::SeqCst);
        fake.auths.lock().unwrap().push((
            auth.user.clone(),
            auth.guest,
            auth.password.expose().to_owned(),
        ));
        fake.delay().await;
        let mode = fake.connect.lock().unwrap().clone();
        mode.apply().await?;
        let expected = fake.password.lock().unwrap().clone();
        if let Some(expected) = expected
            && (auth.guest || auth.password.expose() != expected)
        {
            return Err(SmbFailure::Auth);
        }
        Ok(Arc::new(FakeShare {
            fake: fake.clone(),
            epoch: fake.epoch.load(Ordering::SeqCst),
        }))
    }
}

struct FakeShare {
    fake: Arc<Fake>,
    epoch: usize,
}

impl FakeShare {
    fn alive(&self) -> Result<(), SmbFailure> {
        if self.fake.epoch.load(Ordering::SeqCst) == self.epoch {
            Ok(())
        } else {
            Err(SmbFailure::Network("Client connection is stopped".into()))
        }
    }
}

#[async_trait]
impl SmbShare for FakeShare {
    async fn list_dir(&self, path: &str) -> Result<DirStream, SmbFailure> {
        let latency = self.fake.list_latency.lock().unwrap().get(path).copied();
        match latency {
            Some(latency) => round_trip(latency).await,
            None => self.fake.delay().await,
        }
        self.alive()?;
        let fault = self.fake.list_faults.lock().unwrap().get(path).cloned();
        fault.unwrap_or_default().apply().await?;
        let items = self.fake.children(path).ok_or(SmbFailure::NotFound)?;
        Ok(stream::iter(items.into_iter().map(Ok)).boxed())
    }

    async fn open_file(&self, path: &str) -> Result<Arc<dyn SmbFile>, SmbFailure> {
        self.fake.delay().await;
        self.alive()?;
        self.fake.opens.fetch_add(1, Ordering::SeqCst);
        let data = self
            .fake
            .files
            .lock()
            .unwrap()
            .get(path)
            .cloned()
            .ok_or(SmbFailure::NotFound)?;
        Ok(Arc::new(FakeFile {
            share: FakeShare {
                fake: self.fake.clone(),
                epoch: self.epoch,
            },
            data,
            closed: AtomicBool::new(false),
        }))
    }

    async fn close(&self) {
        self.fake.closes.fetch_add(1, Ordering::SeqCst);
    }
}

struct FakeFile {
    share: FakeShare,
    data: Vec<u8>,
    closed: AtomicBool,
}

#[async_trait]
impl SmbFile for FakeFile {
    fn len(&self) -> u64 {
        self.data.len() as u64
    }

    async fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, SmbFailure> {
        self.share.fake.delay().await;
        self.share.alive()?;
        if self.closed.load(Ordering::SeqCst) {
            return Err(SmbFailure::Other("Resource is already closed".into()));
        }
        let mode = self.share.fake.read.lock().unwrap().clone();
        mode.apply().await?;
        let start = (offset as usize).min(self.data.len());
        let n = buf.len().min(self.data.len() - start);
        buf[..n].copy_from_slice(&self.data[start..start + n]);
        Ok(n)
    }

    async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

/// A request then its answer: a call polled once and then left alone does
/// not finish on time, like a real multi-step SMB exchange.
async fn round_trip(latency: Duration) {
    if !latency.is_zero() {
        tokio::time::sleep(latency / 2).await;
        tokio::time::sleep(latency / 2).await;
    }
}

fn library() -> Arc<Fake> {
    let fake = Arc::new(Fake::default());
    fake.put("Films\\Alien (1979)\\alien.mkv", b"alien");
    fake.put("Films\\heat.mkv", b"heat-movie");
    fake.put("Series\\S01\\e01.mkv", b"e01");
    fake.put("readme.txt", b"hi");
    fake
}

fn guest(fake: &Arc<Fake>) -> SmbSourceProvider {
    SmbSourceProvider::with_connector(
        SmbLocation::parse("smb://nas/public").unwrap(),
        None,
        Arc::new(MemoryCredentialStore::default()),
        Arc::new(FakeConnector(fake.clone())),
    )
}

fn authenticated(fake: &Arc<Fake>, store: Arc<MemoryCredentialStore>) -> SmbSourceProvider {
    SmbSourceProvider::with_connector(
        SmbLocation::parse("smb://WORK;bob@nas/secure").unwrap(),
        Some(CredentialRef::new("smb:nas").unwrap()),
        store,
        Arc::new(FakeConnector(fake.clone())),
    )
}

fn entry(path: &str) -> EntryRef {
    EntryRef::new(path).unwrap()
}

async fn listing(p: &SmbSourceProvider) -> Vec<Result<SourceEntry, SourceError>> {
    p.enumerate().collect().await
}

fn paths(items: &[Result<SourceEntry, SourceError>]) -> BTreeSet<String> {
    items
        .iter()
        .filter_map(|i| i.as_ref().ok())
        .map(|e| e.entry.to_string())
        .collect()
}

#[tokio::test(start_paused = true)]
async fn lists_every_file_with_size_and_date() {
    let fake = library();
    let items = listing(&guest(&fake)).await;
    assert!(items.iter().all(Result::is_ok), "{items:?}");
    assert_eq!(
        paths(&items),
        BTreeSet::from(
            [
                "Films/Alien (1979)/alien.mkv",
                "Films/heat.mkv",
                "Series/S01/e01.mkv",
                "readme.txt"
            ]
            .map(String::from)
        )
    );
    let heat = items
        .iter()
        .flatten()
        .find(|e| e.entry.as_str() == "Films/heat.mkv")
        .unwrap();
    assert_eq!((heat.size, heat.modified_ms), (10, 1_700_000_000_000));
    assert_eq!(fake.connects(), 1, "one logon for the whole scan");
}

#[tokio::test(start_paused = true)]
async fn lists_below_the_configured_folder() {
    let fake = library();
    let p = SmbSourceProvider::with_connector(
        SmbLocation::parse("smb://nas/public/Films").unwrap(),
        None,
        Arc::new(MemoryCredentialStore::default()),
        Arc::new(FakeConnector(fake.clone())),
    );
    let items = listing(&p).await;
    assert_eq!(
        paths(&items),
        BTreeSet::from(["Alien (1979)/alien.mkv", "heat.mkv"].map(String::from))
    );
    let mut buf = [0; 4];
    assert_eq!(p.read_at(&entry("heat.mkv"), 0, &mut buf).await, Ok(4));
}

#[tokio::test(start_paused = true)]
async fn reparse_folders_are_unlisted_and_reparse_files_listed() {
    let fake = library();
    fake.reparse.lock().unwrap().insert("Series".into());
    // A Windows deduplicated or cloud file: still a file of the library (C6).
    fake.reparse
        .lock()
        .unwrap()
        .insert("Films\\heat.mkv".into());
    let items = listing(&guest(&fake)).await;
    assert!(items.contains(&Err(SourceError::Unlisted(entry("Series")))));
    assert!(!paths(&items).iter().any(|p| p.starts_with("Series")));
    assert!(paths(&items).contains("Films/heat.mkv"));
}

#[tokio::test(start_paused = true)]
async fn reports_odd_names() {
    let fake = library();
    fake.unreadable_names.lock().unwrap().insert("Films".into());
    let items = listing(&guest(&fake)).await;
    assert!(
        items
            .iter()
            .any(|i| matches!(i, Err(SourceError::Unsupported(n)) if n.starts_with("Films/")))
    );
    assert!(
        items
            .iter()
            .all(|i| !matches!(i, Err(e) if !matches!(e, SourceError::Unsupported(_))))
    );
}

#[tokio::test(start_paused = true)]
async fn denied_subfolder_is_unlisted_and_the_rest_is_complete() {
    let fake = library();
    fake.set_list_fault("Series", Mode::Fail(SmbFailure::Denied));
    let items = listing(&guest(&fake)).await;
    assert!(items.contains(&Err(SourceError::Unlisted(entry("Series")))));
    assert!(paths(&items).contains("Films/heat.mkv"));
    assert!(paths(&items).contains("readme.txt"));
}

#[tokio::test(start_paused = true)]
async fn network_failure_mid_walk_ends_with_an_error_never_silently() {
    let fake = library();
    fake.set_list_fault(
        "Films",
        Mode::Fail(SmbFailure::Network("Connection reset".into())),
    );
    let items = listing(&guest(&fake)).await;
    assert!(
        matches!(items.last(), Some(Err(SourceError::Unreachable(_)))),
        "{items:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn missing_root_is_an_outage_not_an_empty_share() {
    let fake = Arc::new(Fake::default());
    let p = SmbSourceProvider::with_connector(
        SmbLocation::parse("smb://nas/public/Gone").unwrap(),
        None,
        Arc::new(MemoryCredentialStore::default()),
        Arc::new(FakeConnector(fake)),
    );
    let items = listing(&p).await;
    assert!(
        matches!(&items[..], [Err(SourceError::Unreachable(_))]),
        "{items:?}"
    );
    assert_eq!(p.health().await, SourceHealth::Unreachable);
}

#[tokio::test(start_paused = true)]
async fn missing_share_is_an_outage() {
    let fake = library();
    fake.set_connect(Mode::Fail(SmbFailure::NoShare));
    let items = listing(&guest(&fake)).await;
    assert!(matches!(&items[..], [Err(SourceError::Unreachable(m))] if m.contains("partage")));
}

#[tokio::test(start_paused = true)]
async fn frozen_logon_times_out_after_the_deadline() {
    let fake = library();
    fake.set_connect(Mode::Freeze);
    let p = guest(&fake);
    let start = Instant::now();
    assert_eq!(listing(&p).await, [Err(SourceError::Timeout)]);
    assert_eq!(start.elapsed(), DEADLINE);
    assert_eq!(p.health().await, SourceHealth::Unreachable);
}

#[tokio::test(start_paused = true)]
async fn frozen_read_times_out_and_the_client_is_rebuilt() {
    let fake = library();
    let p = guest(&fake);
    let mut buf = [0; 8];
    assert_eq!(p.read_at(&entry("readme.txt"), 0, &mut buf).await, Ok(2));

    fake.set_read(Mode::Freeze);
    let start = Instant::now();
    assert_eq!(
        p.read_at(&entry("readme.txt"), 0, &mut buf).await,
        Err(SourceError::Timeout)
    );
    assert_eq!(start.elapsed(), DEADLINE);
    tokio::task::yield_now().await;
    assert_eq!(fake.closes.load(Ordering::SeqCst), 1, "old client closed");

    fake.set_read(Mode::Ok);
    assert_eq!(p.read_at(&entry("readme.txt"), 0, &mut buf).await, Ok(2));
    assert_eq!(fake.connects(), 2, "a client that failed is never reused");
}

#[tokio::test(start_paused = true)]
async fn restarted_server_needs_a_new_client() {
    let fake = library();
    let p = guest(&fake);
    assert_eq!(p.health().await, SourceHealth::Online);
    fake.restart_server();
    assert!(matches!(
        p.read_at(&entry("readme.txt"), 0, &mut [0; 4]).await,
        Err(SourceError::Unreachable(_))
    ));
    assert_eq!(p.health().await, SourceHealth::Online);
    assert_eq!(fake.connects(), 2);
}

#[tokio::test(start_paused = true)]
async fn guest_logon_uses_the_guest_user() {
    let fake = library();
    assert_eq!(guest(&fake).health().await, SourceHealth::Online);
    assert_eq!(
        fake.auths.lock().unwrap()[0],
        ("/GUEST".to_owned(), true, String::new())
    );
}

#[tokio::test(start_paused = true)]
async fn ntlm_logon_reads_the_password_from_the_keyring() {
    let fake = library();
    *fake.password.lock().unwrap() = Some("secret".into());
    let store = Arc::new(MemoryCredentialStore::with(&[("smb:nas", "secret")]));
    let p = authenticated(&fake, store.clone());
    assert_eq!(p.health().await, SourceHealth::Online);
    assert_eq!(
        fake.auths.lock().unwrap()[0],
        ("WORK\\bob".to_owned(), false, "secret".to_owned())
    );
    assert_eq!(store.calls(), 1);
}

#[tokio::test(start_paused = true)]
async fn refused_credentials_are_not_an_outage() {
    let fake = library();
    *fake.password.lock().unwrap() = Some("secret".into());
    let store = Arc::new(MemoryCredentialStore::with(&[("smb:nas", "wrong")]));
    let p = authenticated(&fake, store.clone());
    assert_eq!(listing(&p).await, [Err(SourceError::CredentialsRefused)]);
    assert_eq!(
        p.locate(&entry("readme.txt")).await,
        Err(SourceError::CredentialsRefused)
    );
    assert_eq!(p.health().await, SourceHealth::Unreachable);
    // Each failed logon counts toward a domain lockout: the refused password
    // is tried once, not at every call.
    assert_eq!(fake.connects(), 1);

    // A fixed password applies at the next logon, nothing is cached.
    store
        .set(
            &CredentialRef::new("smb:nas").unwrap(),
            om_core::SecretValue::new("secret"),
        )
        .await
        .unwrap();
    assert_eq!(
        p.locate(&entry("readme.txt")).await,
        Ok(PlaybackLocator::Gateway(entry("readme.txt")))
    );
}

#[tokio::test(start_paused = true)]
async fn guest_refused_by_an_authenticated_share_is_refused_credentials() {
    let fake = library();
    fake.set_connect(Mode::Fail(SmbFailure::Denied));
    assert_eq!(
        listing(&guest(&fake)).await,
        [Err(SourceError::CredentialsRefused)]
    );
}

#[tokio::test(start_paused = true)]
async fn missing_password_or_locked_keyring_never_logs_on() {
    let fake = library();
    let empty = Arc::new(MemoryCredentialStore::default());
    assert_eq!(
        listing(&authenticated(&fake, empty)).await,
        [Err(SourceError::CredentialsRefused)]
    );

    let locked = Arc::new(MemoryCredentialStore::with(&[("smb:nas", "secret")]));
    locked.set_locked(true);
    let items = listing(&authenticated(&fake, locked)).await;
    assert!(matches!(&items[..], [Err(SourceError::Unreachable(m))] if m.contains("Trousseau")));
    assert_eq!(fake.connects(), 0, "no logon attempt without the password");

    let no_ref = SmbSourceProvider::with_connector(
        SmbLocation::parse("smb://bob@nas/secure").unwrap(),
        None,
        Arc::new(MemoryCredentialStore::default()),
        Arc::new(FakeConnector(fake.clone())),
    );
    assert_eq!(
        listing(&no_ref).await,
        [Err(SourceError::CredentialsRefused)]
    );
    assert_eq!(fake.connects(), 0, "never an empty password");
}

#[tokio::test(start_paused = true)]
async fn locate_returns_the_gateway() {
    let fake = library();
    let p = guest(&fake);
    assert_eq!(
        p.locate(&entry("Films/heat.mkv")).await,
        Ok(PlaybackLocator::Gateway(entry("Films/heat.mkv")))
    );
    assert_eq!(
        p.locate(&entry("Films/gone.mkv")).await,
        Err(SourceError::NotFound(entry("Films/gone.mkv")))
    );
}

#[tokio::test(start_paused = true)]
async fn reads_reuse_the_open_handle_and_stop_at_eof() {
    let fake = library();
    let p = guest(&fake);
    let heat = entry("Films/heat.mkv");
    p.locate(&heat).await.unwrap();
    let mut buf = [0; 4];
    assert_eq!(p.read_at(&heat, 0, &mut buf).await, Ok(4));
    assert_eq!(&buf, b"heat");
    assert_eq!(p.read_at(&heat, 8, &mut buf).await, Ok(2));
    assert_eq!(p.read_at(&heat, 10, &mut buf).await, Ok(0));
    assert_eq!(fake.opens.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn one_read_is_capped_at_one_mib() {
    let fake = Arc::new(Fake::default());
    fake.put("big.mkv", &vec![7; MAX_READ * 2]);
    let mut buf = vec![0; MAX_READ * 2];
    assert_eq!(
        guest(&fake).read_at(&entry("big.mkv"), 0, &mut buf).await,
        Ok(MAX_READ)
    );
}

/// Acceptance criterion of #39: a slow or frozen share never slows another one.
#[tokio::test(start_paused = true)]
async fn a_frozen_or_slow_share_does_not_slow_another_share() {
    let frozen = library();
    frozen.set_connect(Mode::Freeze);
    let slow = library();
    *slow.latency.lock().unwrap() = Duration::from_secs(1);
    let healthy = library();

    let (frozen_p, slow_p, healthy_p) = (guest(&frozen), guest(&slow), guest(&healthy));
    let start = Instant::now();

    let (frozen_items, slow_items, (healthy_items, healthy_done)) =
        tokio::join!(listing(&frozen_p), listing(&slow_p), async {
            let items = listing(&healthy_p).await;
            let mut buf = [0; 5];
            healthy_p
                .read_at(&entry("Films/Alien (1979)/alien.mkv"), 0, &mut buf)
                .await
                .unwrap();
            (items, start.elapsed())
        });
    assert_eq!(healthy_done, Duration::ZERO, "healthy share never waited");
    assert_eq!(paths(&healthy_items).len(), 4);
    assert_eq!(paths(&slow_items).len(), 4);
    assert_eq!(frozen_items, [Err(SourceError::Timeout)]);
    assert_eq!(start.elapsed(), DEADLINE);
}

#[tokio::test(start_paused = true)]
async fn concurrent_reads_of_one_file_never_close_each_other() {
    let fake = library();
    *fake.latency.lock().unwrap() = Duration::from_millis(200);
    let p = guest(&fake);
    let heat = entry("Films/heat.mkv");
    let (mut a, mut b) = ([0; 4], [0; 4]);
    let (ra, rb) = tokio::join!(p.read_at(&heat, 0, &mut a), p.read_at(&heat, 4, &mut b));
    assert_eq!((ra, rb), (Ok(4), Ok(4)));
    assert_eq!((&a, &b), (b"heat", b"-mov"));

    // `locate` refreshes the handle while a read is still using the old one.
    let mut c = [0; 2];
    let (located, rc) = tokio::join!(p.locate(&heat), p.read_at(&heat, 8, &mut c));
    assert!(located.is_ok());
    assert_eq!(rc, Ok(2));
    assert_eq!(fake.connects(), 1, "the session survived");
}

#[tokio::test(start_paused = true)]
async fn a_slow_consumer_never_causes_a_false_timeout() {
    let fake = Arc::new(Fake::default());
    for i in 0..20 {
        fake.put(&format!("A\\a{i:02}.mkv"), b"a");
    }
    fake.put("B\\b.mkv", b"b");
    fake.list_latency.lock().unwrap().extend([
        ("A".to_owned(), Duration::from_secs(1)),
        ("B".to_owned(), Duration::from_secs(4)),
    ]);
    let p = guest(&fake);
    let mut stream = p.enumerate();
    let mut items = Vec::new();
    while let Some(item) = stream.next().await {
        items.push(item);
        // The scan writes each entry to SQLite: B's listing must keep going meanwhile.
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert!(items.iter().all(Result::is_ok), "{items:?}");
    assert_eq!(paths(&items).len(), 21);
    assert_eq!(fake.connects(), 1);
}
