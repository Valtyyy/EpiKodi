//! A Samba outage in the middle of a scan deletes nothing (C6, #44): the real
//! `SmbSourceProvider`, behind the registry's circuit breaker, feeds the
//! `ScanService`; the server is stopped (`docker stop`) or frozen
//! (`docker pause`) while the share is being listed.
//!
//! Needs the Samba test server and the `docker` CLI, so ignored by default:
//! ```text
//! crates/infra/tests/samba/make-fixtures.sh
//! docker compose -f crates/infra/tests/samba/compose.yml up -d --build --wait
//! cargo test -p infra --test smb_outage -- --ignored
//! ```
//! The tests stop the container named by `OM_SMB_TEST_CONTAINER`
//! (`om-samba-test` by default) and start it again, even when they fail.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use infra::{SmbLocation, SmbSourceProvider};
use om_core::testing::{
    ManualClock, MemoryCredentialStore, MemoryRepositories, MemoryTagReader, RecordingUiBridge,
};
use om_core::{
    CredentialRef, EntryRef, EventBus, HealthPolicy, LibraryService, MediaFile, NewSource,
    PlaybackLocator, Repositories, ScanError, ScanService, Settings, SettingsView, Source,
    SourceEntry, SourceError, SourceHealth, SourceKind, SourceProvider, SourceRegistry,
};

const SOURCE: &str = "nas";
const CREDENTIAL: &str = "smb:test";
const START_MS: u64 = 1_000_000;
const GRACE_DAYS: u32 = 7;
const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
/// Time allowed for the circuit to open, or for Samba to come back.
const STATE_CHANGE: Duration = Duration::from_secs(60);

/// Both tests act on the same container: one at a time, whatever
/// `--test-threads` says.
static SERVER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn server() -> String {
    let host = std::env::var("OM_SMB_TEST_HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let port = std::env::var("OM_SMB_TEST_PORT").unwrap_or_else(|_| "1445".into());
    format!("{host}:{port}")
}

fn container() -> String {
    std::env::var("OM_SMB_TEST_CONTAINER").unwrap_or_else(|_| "om-samba-test".into())
}

#[derive(Debug, Clone, Copy)]
enum Fault {
    /// The server goes away: connections are refused or reset.
    Stop,
    /// The server freezes: connections stay open and nothing answers.
    Pause,
}

impl Fault {
    fn inject(self) -> &'static [&'static str] {
        match self {
            Fault::Stop => &["stop", "--time", "1"],
            Fault::Pause => &["pause"],
        }
    }

    fn lift(self) -> &'static [&'static str] {
        match self {
            Fault::Stop => &["start"],
            Fault::Pause => &["unpause"],
        }
    }
}

async fn docker(args: &[&str]) {
    let status = tokio::process::Command::new("docker")
        .args(args)
        .arg(container())
        .stdout(std::process::Stdio::null())
        .status()
        .await
        .expect("the docker CLI runs");
    assert!(status.success(), "docker {args:?} failed: {status}");
}

/// Lifts the fault when dropped, so a failed assertion does not leave the
/// server down for the next test. Lifting twice is harmless.
struct Lift(Fault);

impl Drop for Lift {
    fn drop(&mut self) {
        let _ = std::process::Command::new("docker")
            .args(self.0.lift())
            .arg(container())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// The SMB provider, plus a fault injected once an armed listing has yielded
/// its first file. The walk only starts new folder listings as it is
/// consumed, so most of the share is still to be listed when the server goes:
/// the listing fails without any timing guess.
struct FaultAfterFirstFile {
    smb: SmbSourceProvider,
    armed: Mutex<Option<Fault>>,
}

impl FaultAfterFirstFile {
    fn arm(&self, fault: Fault) {
        *self.armed.lock().unwrap() = Some(fault);
    }
}

#[async_trait]
impl SourceProvider for FaultAfterFirstFile {
    async fn health(&self) -> SourceHealth {
        self.smb.health().await
    }

    fn enumerate(&self) -> BoxStream<'_, Result<SourceEntry, SourceError>> {
        let mut fault = self.armed.lock().unwrap().take();
        self.smb
            .enumerate()
            .then(move |item| {
                let inject = if item.is_ok() { fault.take() } else { None };
                async move {
                    if let Some(fault) = inject {
                        docker(fault.inject()).await;
                    }
                    item
                }
            })
            .boxed()
    }

    async fn locate(&self, entry: &EntryRef) -> Result<PlaybackLocator, SourceError> {
        self.smb.locate(entry).await
    }

    async fn read_at(
        &self,
        entry: &EntryRef,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, SourceError> {
        self.smb.read_at(entry, offset, buf).await
    }
}

struct Fixture {
    scan: ScanService,
    registry: SourceRegistry,
    repos: Repositories,
    clock: Arc<ManualClock>,
    provider: Arc<FaultAfterFirstFile>,
}

fn settings() -> Settings {
    Settings {
        purge_grace_days: GRACE_DAYS,
        ..Settings::default()
    }
}

async fn fixture() -> Fixture {
    let clock = Arc::new(ManualClock::new(START_MS));
    let repos = MemoryRepositories::new(clock.clone()).repositories();
    let location = format!("smb://tester@{}/secure", server());
    repos
        .sources
        .insert(NewSource {
            id: SOURCE.into(),
            kind: SourceKind::Smb,
            name: "NAS".into(),
            location: location.clone(),
            credential_ref: Some(CREDENTIAL.into()),
        })
        .await
        .unwrap();

    let smb = SmbSourceProvider::new(
        SmbLocation::parse(&location).unwrap(),
        Some(CredentialRef::new(CREDENTIAL).unwrap()),
        Arc::new(MemoryCredentialStore::with(&[(CREDENTIAL, "secret")])),
    );
    let provider = Arc::new(FaultAfterFirstFile {
        smb,
        armed: Mutex::new(None),
    });
    let registry = SourceRegistry::new(
        SettingsView::fixed(settings()),
        EventBus::new(),
        Arc::new(RecordingUiBridge::default()),
        HealthPolicy {
            // Only a probe closes the circuit: frequent ones keep the test short.
            probe_interval: Duration::from_millis(500),
            ..HealthPolicy::default()
        },
    );
    registry.register(SOURCE, provider.clone());
    // Aborted with the test's runtime.
    tokio::spawn(registry.clone().run_monitor());

    let scan = ScanService::new(
        registry.clone(),
        repos.sources.clone(),
        repos.media.clone(),
        SettingsView::fixed(settings()),
        clock.clone(),
        Arc::new(MemoryTagReader::default()),
        LibraryService::new(
            repos.media.clone(),
            repos.library.clone(),
            clock.clone(),
            EventBus::new(),
        ),
    );
    Fixture {
        scan,
        registry,
        repos,
        clock,
        provider,
    }
}

impl Fixture {
    async fn files(&self) -> Vec<MediaFile> {
        self.repos.media.list_files(SOURCE).await.unwrap()
    }

    async fn source(&self) -> Source {
        self.repos.sources.get(SOURCE).await.unwrap().unwrap()
    }

    /// Nothing written since `files` and `source` were read: no file marked
    /// missing, no new generation, no scan date.
    async fn assert_untouched(&self, files: &[MediaFile], source: &Source) {
        assert_eq!(self.files().await, files);
        assert_eq!(&self.source().await, source);
    }

    async fn wait_health(&self, wanted: impl Fn(SourceHealth) -> bool, what: &str) {
        let waited = tokio::time::timeout(STATE_CHANGE, async {
            while !self.registry.health(SOURCE).is_some_and(&wanted) {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await;
        assert!(
            waited.is_ok(),
            "source not {what} after {STATE_CHANGE:?}: {:?}",
            self.registry.health(SOURCE)
        );
    }
}

async fn outage_mid_scan_deletes_nothing(fault: Fault) {
    let _server = SERVER.lock().await;
    let f = fixture().await;

    let first = f.scan.rescan(SOURCE).await.expect("first scan");
    assert!(first.added > 0, "empty share: run make-fixtures.sh");
    let (files, source) = (f.files().await, f.source().await);
    assert!(files.iter().all(|file| file.missing_since_ms.is_none()));

    let _lift = Lift(fault);
    f.provider.arm(fault);
    let err = f
        .scan
        .rescan(SOURCE)
        .await
        .expect_err("the listing cannot complete");
    assert!(
        matches!(
            err,
            ScanError::Interrupted(SourceError::Unreachable(_) | SourceError::Timeout)
        ),
        "{err:?}"
    );
    f.assert_untouched(&files, &source).await;

    // The monitor's probe sees the outage and opens the circuit.
    f.wait_health(|h| h == SourceHealth::Unreachable, "unreachable")
        .await;
    let err = f.scan.rescan(SOURCE).await.expect_err("the source is down");
    assert!(
        matches!(err, ScanError::Unreachable(_) | ScanError::Interrupted(_)),
        "{err:?}"
    );
    f.assert_untouched(&files, &source).await;

    // Past the grace period, nothing was marked missing, so nothing is purged.
    f.clock.advance((u64::from(GRACE_DAYS) + 1) * DAY_MS);
    assert_eq!(f.scan.purge(SOURCE).await.unwrap(), 0);
    f.assert_untouched(&files, &source).await;

    docker(fault.lift()).await;
    f.wait_health(|h| h != SourceHealth::Unreachable, "reachable")
        .await;
    let report = f.scan.rescan(SOURCE).await.expect("scan after recovery");
    assert_eq!(
        (
            report.added,
            report.unchanged,
            report.restored,
            report.marked_missing
        ),
        (0, first.added, 0, 0),
        "{report:?}"
    );
    let ids = |files: &[MediaFile]| files.iter().map(|f| f.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&f.files().await), ids(&files));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the Samba test server (tests/samba) and docker"]
async fn stopping_samba_mid_scan_deletes_nothing() {
    outage_mid_scan_deletes_nothing(Fault::Stop).await;
}

/// A frozen server never answers (ADR-0004): only the provider's deadline
/// ends the listing.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the Samba test server (tests/samba) and docker"]
async fn freezing_samba_mid_scan_deletes_nothing() {
    outage_mid_scan_deletes_nothing(Fault::Pause).await;
}
