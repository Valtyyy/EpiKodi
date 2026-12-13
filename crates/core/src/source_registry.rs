//! Source registry, health monitor and circuit breaker (ARCHITECTURE §4
//! « Santé d'une source », ADR-0004 §1.5).
//!
//! Every provider (local folder, SMB, extension) is registered here under its
//! source id. Callers get a guarded handle: while a source is `Unreachable`,
//! calls fail at once instead of waiting for a deadline again (C6), and only a
//! successful background probe closes the circuit.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::future::join_all;
use futures_util::stream::{self, BoxStream};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tokio::time::{Instant, timeout};

use crate::{
    AppEvent, EntryRef, EventBus, PlaybackLocator, SettingsView, SourceEntry, SourceError,
    SourceHealth, SourceProvider, UiBridge, UiEvent,
};

/// The state of one source, as shown to the interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct SourceStatus {
    pub source_id: String,
    pub health: SourceHealth,
}

/// Thresholds of the circuit breaker. The defaults are the ones the SMB spike
/// recommends (ADR-0004 §1.5), measured on a local bench only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthPolicy {
    /// Consecutive network failures that open the circuit.
    pub max_failures: u32,
    /// Consecutive timeouts that open the circuit.
    pub max_timeouts: u32,
    /// Time between two background probes of every source.
    pub probe_interval: Duration,
    /// Longest silence between two listed entries. Providers bound their own
    /// listing (a local folder allows 60 s for a disk spinning up): this is a
    /// safety net for a provider that would not.
    pub enumerate_gap: Duration,
    /// Median latency above which a source is `Slow`.
    pub slow_above: Duration,
    /// Median latency under which a `Slow` source is `Online` again. Between
    /// both thresholds the state is kept, so it does not flicker.
    pub online_below: Duration,
    /// Number of latencies the median is computed on.
    pub latency_window: usize,
}

impl Default for HealthPolicy {
    fn default() -> Self {
        Self {
            max_failures: 3,
            max_timeouts: 2,
            probe_interval: Duration::from_secs(15),
            enumerate_gap: Duration::from_secs(60),
            slow_above: Duration::from_secs(1),
            online_below: Duration::from_millis(500),
            latency_window: 3,
        }
    }
}

/// What a call or a probe tells about the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// The source answered. `latency` is only measured on operations whose
    /// duration does not depend on the amount of data (probe, `locate`).
    /// Only a probe may close an open circuit.
    Answered {
        latency: Option<Duration>,
        from_probe: bool,
    },
    NetworkFailure,
    Timeout,
    /// The provider's own probe says the source is down.
    ProbeUnreachable,
    /// A failure about one entry (missing file, permission): says nothing on
    /// the source as a whole, and does not count for the circuit breaker.
    Neutral,
}

impl Outcome {
    fn of_error(error: &SourceError) -> Self {
        match error {
            SourceError::Unreachable(_) => Self::NetworkFailure,
            SourceError::Timeout => Self::Timeout,
            // The share answered and refused us: not an outage, the user must
            // fix the source (ADR-004 rule 2).
            SourceError::CredentialsRefused
            | SourceError::NotFound(_)
            | SourceError::InvalidEntry(_)
            | SourceError::Unsupported(_)
            | SourceError::Unlisted(_)
            | SourceError::Io(_) => Self::Neutral,
        }
    }
}

#[derive(Debug)]
struct Circuit {
    health: SourceHealth,
    failures: u32,
    timeouts: u32,
    latencies: VecDeque<Duration>,
}

impl Circuit {
    fn new() -> Self {
        Self {
            health: SourceHealth::Online,
            failures: 0,
            timeouts: 0,
            latencies: VecDeque::new(),
        }
    }

    fn is_open(&self) -> bool {
        self.health == SourceHealth::Unreachable
    }

    /// Applies an outcome; returns the new health if it changed.
    fn record(&mut self, outcome: Outcome, policy: &HealthPolicy) -> Option<SourceHealth> {
        let before = self.health;
        match outcome {
            Outcome::Answered {
                latency,
                from_probe,
            } => {
                // A call started before the circuit opened may still succeed:
                // only a probe proves the source is back.
                if self.is_open() && !from_probe {
                    return None;
                }
                self.failures = 0;
                self.timeouts = 0;
                if self.is_open() {
                    self.health = SourceHealth::Online;
                }
                if let Some(latency) = latency {
                    self.push_latency(latency, policy);
                }
            }
            Outcome::NetworkFailure => {
                self.failures += 1;
                if self.failures >= policy.max_failures {
                    self.open();
                }
            }
            Outcome::Timeout => {
                self.timeouts += 1;
                if self.timeouts >= policy.max_timeouts {
                    self.open();
                }
            }
            Outcome::ProbeUnreachable => self.open(),
            Outcome::Neutral => {}
        }
        (self.health != before).then_some(self.health)
    }

    fn open(&mut self) {
        self.health = SourceHealth::Unreachable;
        self.failures = 0;
        self.timeouts = 0;
        // Latencies from before the outage say nothing about the next connection.
        self.latencies.clear();
    }

    fn push_latency(&mut self, latency: Duration, policy: &HealthPolicy) {
        self.latencies.push_back(latency);
        while self.latencies.len() > policy.latency_window.max(1) {
            self.latencies.pop_front();
        }
        let mut sorted: Vec<_> = self.latencies.iter().copied().collect();
        sorted.sort_unstable();
        let median = sorted[sorted.len() / 2];
        if median > policy.slow_above {
            self.health = SourceHealth::Slow;
        } else if median < policy.online_below {
            self.health = SourceHealth::Online;
        }
    }
}

struct Slot {
    provider: Arc<dyn SourceProvider>,
    /// One per registration: a handle taken before a re-registration keeps
    /// its own circuit and no longer reports for the source id.
    circuit: Arc<Mutex<Circuit>>,
}

struct Inner {
    slots: Mutex<BTreeMap<String, Slot>>,
    settings: SettingsView,
    events: EventBus,
    ui: Arc<dyn UiBridge>,
    policy: HealthPolicy,
    wake: Notify,
}

/// A poisoned lock only means a panic elsewhere; the circuit state stays usable.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Inner {
    /// Per-call deadline, read on every call so a settings change applies to
    /// the next operation.
    fn deadline(&self) -> Duration {
        Duration::from_millis(u64::from(self.settings.current().network_timeout_ms))
    }

    fn record(&self, source_id: &str, circuit: &Arc<Mutex<Circuit>>, outcome: Outcome) {
        let current = lock(&self.slots)
            .get(source_id)
            .is_some_and(|slot| Arc::ptr_eq(&slot.circuit, circuit));
        // Broadcast under the circuit lock, so two changes cannot be announced
        // in the wrong order. Both sends are synchronous and never wait.
        let mut state = lock(circuit);
        if let Some(health) = state.record(outcome, &self.policy)
            && current
        {
            self.announce(source_id, health);
        }
    }

    fn announce(&self, source_id: &str, health: SourceHealth) {
        self.events.publish(AppEvent::SourceHealthChanged {
            source_id: source_id.to_owned(),
            health,
        });
        self.ui.send(UiEvent::SourceHealth {
            source_id: source_id.to_owned(),
            health,
        });
    }
}

/// Registry of the sources' providers. Scan and playback only see the guarded
/// `SourceProvider` it hands out, so they never know where files come from.
#[derive(Clone)]
pub struct SourceRegistry {
    inner: Arc<Inner>,
}

impl SourceRegistry {
    pub fn new(
        settings: SettingsView,
        events: EventBus,
        ui: Arc<dyn UiBridge>,
        policy: HealthPolicy,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                slots: Mutex::new(BTreeMap::new()),
                settings,
                events,
                ui,
                policy,
                wake: Notify::new(),
            }),
        }
    }

    /// Registers or replaces the provider of a source. The state starts at
    /// `Online`, is announced, and the monitor probes the source at once.
    pub fn register(&self, source_id: impl Into<String>, provider: Arc<dyn SourceProvider>) {
        let source_id = source_id.into();
        let circuit = Arc::new(Mutex::new(Circuit::new()));
        lock(&self.inner.slots).insert(source_id.clone(), Slot { provider, circuit });
        self.inner.announce(&source_id, SourceHealth::Online);
        self.inner.wake.notify_waiters();
    }

    /// Returns whether the source was registered.
    pub fn unregister(&self, source_id: &str) -> bool {
        lock(&self.inner.slots).remove(source_id).is_some()
    }

    /// The guarded provider of a source: calls are bounded by the network
    /// deadline, counted by the circuit breaker, and fail at once while the
    /// source is `Unreachable`.
    pub fn provider(&self, source_id: &str) -> Option<Arc<dyn SourceProvider>> {
        let slots = lock(&self.inner.slots);
        let slot = slots.get(source_id)?;
        Some(Arc::new(GuardedProvider {
            source_id: source_id.to_owned(),
            provider: Arc::clone(&slot.provider),
            circuit: Arc::clone(&slot.circuit),
            inner: Arc::clone(&self.inner),
        }))
    }

    /// Last known state. Never calls the provider: safe on an interface path.
    pub fn health(&self, source_id: &str) -> Option<SourceHealth> {
        let slots = lock(&self.inner.slots);
        slots.get(source_id).map(|slot| lock(&slot.circuit).health)
    }

    /// Every registered source, ordered by id.
    pub fn snapshot(&self) -> Vec<SourceStatus> {
        lock(&self.inner.slots)
            .iter()
            .map(|(source_id, slot)| SourceStatus {
                source_id: source_id.clone(),
                health: lock(&slot.circuit).health,
            })
            .collect()
    }

    /// Background monitor: probes every source each `probe_interval`, and
    /// right after a registration. Never returns; the composition root spawns it.
    pub async fn run_monitor(self) {
        loop {
            // Enabled before probing, so a registration during the round still
            // wakes the next one. `notify_waiters` stores no permit: a
            // registration before the monitor starts is covered by its first round.
            let mut registered = std::pin::pin!(self.inner.wake.notified());
            registered.as_mut().enable();
            self.probe_all().await;
            let _ = timeout(self.inner.policy.probe_interval, registered).await;
        }
    }

    /// Probes every source concurrently: each result is recorded as soon as it
    /// arrives, so a frozen source delays no other (C6).
    async fn probe_all(&self) {
        let targets: Vec<_> = lock(&self.inner.slots)
            .iter()
            .map(|(id, slot)| {
                (
                    id.clone(),
                    Arc::clone(&slot.provider),
                    Arc::clone(&slot.circuit),
                )
            })
            .collect();
        let deadline = self.inner.deadline();
        join_all(targets.into_iter().map(|(id, provider, circuit)| {
            let inner = Arc::clone(&self.inner);
            async move {
                let started = Instant::now();
                let outcome = match timeout(deadline, provider.health()).await {
                    Ok(SourceHealth::Unreachable) => Outcome::ProbeUnreachable,
                    Ok(SourceHealth::Online | SourceHealth::Slow) => Outcome::Answered {
                        latency: Some(started.elapsed()),
                        from_probe: true,
                    },
                    Err(_) => Outcome::Timeout,
                };
                inner.record(&id, &circuit, outcome);
            }
        }))
        .await;
    }
}

/// Progress of a guarded listing: the provider's stream is only opened at the
/// first poll, and never reopened once the listing has ended.
enum Listing<'a> {
    NotStarted,
    Running(BoxStream<'a, Result<SourceEntry, SourceError>>),
    Done,
}

struct GuardedProvider {
    source_id: String,
    provider: Arc<dyn SourceProvider>,
    circuit: Arc<Mutex<Circuit>>,
    inner: Arc<Inner>,
}

impl GuardedProvider {
    fn check_closed(&self) -> Result<(), SourceError> {
        if lock(&self.circuit).is_open() {
            return Err(SourceError::Unreachable(
                "source injoignable (coupe-circuit)".into(),
            ));
        }
        Ok(())
    }

    fn record(&self, outcome: Outcome) {
        self.inner.record(&self.source_id, &self.circuit, outcome);
    }

    /// Bounds `call` by the network deadline and records its outcome.
    async fn guarded<T: Send>(
        &self,
        measure_latency: bool,
        call: impl Future<Output = Result<T, SourceError>> + Send,
    ) -> Result<T, SourceError> {
        self.check_closed()?;
        let started = Instant::now();
        let result = timeout(self.inner.deadline(), call)
            .await
            .unwrap_or(Err(SourceError::Timeout));
        self.record(match &result {
            Ok(_) => Outcome::Answered {
                latency: measure_latency.then(|| started.elapsed()),
                from_probe: false,
            },
            Err(e) => Outcome::of_error(e),
        });
        result
    }
}

#[async_trait]
impl SourceProvider for GuardedProvider {
    /// The registry's state, not a new probe: no remote call on this path.
    async fn health(&self) -> SourceHealth {
        lock(&self.circuit).health
    }

    fn enumerate(&self) -> BoxStream<'_, Result<SourceEntry, SourceError>> {
        let gap = self.inner.policy.enumerate_gap;
        stream::unfold(Listing::NotStarted, move |listing| async move {
            // Checked before each entry: once the circuit opens, the listing
            // ends at once with no further wait.
            if let Err(e) = self.check_closed() {
                return match listing {
                    Listing::Done => None,
                    _ => Some((Err(e), Listing::Done)),
                };
            }
            let mut listing = match listing {
                Listing::Done => return None,
                Listing::NotStarted => self.provider.enumerate(),
                Listing::Running(listing) => listing,
            };
            match timeout(gap, listing.next()).await {
                Ok(None) => None,
                Ok(Some(item)) => {
                    self.record(match &item {
                        Ok(_) => Outcome::Answered {
                            latency: None,
                            from_probe: false,
                        },
                        Err(e) => Outcome::of_error(e),
                    });
                    Some((item, Listing::Running(listing)))
                }
                Err(_) => {
                    self.record(Outcome::Timeout);
                    Some((Err(SourceError::Timeout), Listing::Done))
                }
            }
        })
        .boxed()
    }

    async fn locate(&self, entry: &EntryRef) -> Result<PlaybackLocator, SourceError> {
        self.guarded(true, self.provider.locate(entry)).await
    }

    // Not measured: the duration depends on the block size (1 MiB for SMB).
    async fn read_at(
        &self,
        entry: &EntryRef,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, SourceError> {
        self.guarded(false, self.provider.read_at(entry, offset, buf))
            .await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use futures_util::stream;

    use super::*;
    use crate::Settings;
    use crate::testing::{MemorySourceProvider, RecordingUiBridge};

    const DEADLINE: Duration = Duration::from_millis(10_000);

    /// Provider whose answers, latency and hangs are set by the test, and
    /// which counts the calls that reach it.
    struct ScriptedProvider {
        calls: AtomicUsize,
        delay: Mutex<Duration>,
        hang: AtomicBool,
        call_result: Mutex<Result<(), SourceError>>,
        health: Mutex<SourceHealth>,
    }

    impl Default for ScriptedProvider {
        fn default() -> Self {
            Self {
                calls: AtomicUsize::new(0),
                delay: Mutex::new(Duration::ZERO),
                hang: AtomicBool::new(false),
                call_result: Mutex::new(Ok(())),
                health: Mutex::new(SourceHealth::Online),
            }
        }
    }

    impl ScriptedProvider {
        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
        fn fail_with(&self, error: Option<SourceError>) {
            *self.call_result.lock().unwrap() = error.map_or(Ok(()), Err);
        }
        fn set_delay(&self, delay: Duration) {
            *self.delay.lock().unwrap() = delay;
        }
        fn set_hang(&self, hang: bool) {
            self.hang.store(hang, Ordering::SeqCst);
        }
        fn set_health(&self, health: SourceHealth) {
            *self.health.lock().unwrap() = health;
        }
        async fn behave(&self) {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.hang.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            let delay = *self.delay.lock().unwrap();
            tokio::time::sleep(delay).await;
        }
    }

    #[async_trait]
    impl SourceProvider for ScriptedProvider {
        async fn health(&self) -> SourceHealth {
            self.behave().await;
            *self.health.lock().unwrap()
        }

        fn enumerate(&self) -> BoxStream<'_, Result<SourceEntry, SourceError>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let first = stream::iter([Ok(SourceEntry {
                entry: EntryRef::new("a.mkv").unwrap(),
                size: 1,
                modified_ms: 0,
            })]);
            // After the first entry the listing goes silent when hanging.
            let rest = stream::once(async move {
                if self.hang.load(Ordering::SeqCst) {
                    std::future::pending::<()>().await;
                }
                Ok(SourceEntry {
                    entry: EntryRef::new("b.mkv").unwrap(),
                    size: 2,
                    modified_ms: 0,
                })
            });
            first.chain(rest).boxed()
        }

        async fn locate(&self, entry: &EntryRef) -> Result<PlaybackLocator, SourceError> {
            self.behave().await;
            self.call_result.lock().unwrap().clone()?;
            Ok(PlaybackLocator::Gateway {
                entry: entry.clone(),
                size: 0,
            })
        }

        async fn read_at(
            &self,
            _entry: &EntryRef,
            _offset: u64,
            _buf: &mut [u8],
        ) -> Result<usize, SourceError> {
            self.behave().await;
            self.call_result.lock().unwrap().clone()?;
            Ok(0)
        }
    }

    struct Fixture {
        registry: SourceRegistry,
        ui: Arc<RecordingUiBridge>,
        bus: EventBus,
    }

    fn fixture() -> Fixture {
        let ui = Arc::new(RecordingUiBridge::default());
        let bus = EventBus::new();
        let settings = Settings {
            network_timeout_ms: DEADLINE.as_millis() as u32,
            ..Settings::default()
        };
        let registry = SourceRegistry::new(
            SettingsView::fixed(settings),
            bus.clone(),
            ui.clone(),
            HealthPolicy::default(),
        );
        Fixture { registry, ui, bus }
    }

    fn with_scripted(f: &Fixture, id: &str) -> (Arc<ScriptedProvider>, Arc<dyn SourceProvider>) {
        let scripted = Arc::new(ScriptedProvider::default());
        f.registry.register(id, scripted.clone());
        (scripted, f.registry.provider(id).unwrap())
    }

    fn entry() -> EntryRef {
        EntryRef::new("a.mkv").unwrap()
    }

    fn health_events(ui: &RecordingUiBridge) -> Vec<SourceHealth> {
        ui.events()
            .into_iter()
            .filter_map(|e| match e {
                UiEvent::SourceHealth { health, .. } => Some(health),
                _ => None,
            })
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn three_network_failures_open_the_circuit_and_later_calls_do_not_wait() {
        let f = fixture();
        let (scripted, source) = with_scripted(&f, "nas");
        scripted.fail_with(Some(SourceError::Unreachable("down".into())));

        for _ in 0..2 {
            assert!(source.locate(&entry()).await.is_err());
            assert_eq!(f.registry.health("nas"), Some(SourceHealth::Online));
        }
        assert!(source.locate(&entry()).await.is_err());
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Unreachable));

        // Now even a provider that would hang is never called again.
        scripted.set_hang(true);
        let calls = scripted.calls();
        let started = Instant::now();
        let err = source.locate(&entry()).await.unwrap_err();
        assert!(matches!(err, SourceError::Unreachable(_)), "{err:?}");
        assert!(source.read_at(&entry(), 0, &mut [0; 4]).await.is_err());
        let listed: Vec<_> = source.enumerate().collect().await;
        assert!(matches!(listed[..], [Err(SourceError::Unreachable(_))]));
        assert_eq!(scripted.calls(), calls);
        assert_eq!(started.elapsed(), Duration::ZERO);
        assert_eq!(source.health().await, SourceHealth::Unreachable);
    }

    #[tokio::test(start_paused = true)]
    async fn two_timeouts_open_the_circuit() {
        let f = fixture();
        let (scripted, source) = with_scripted(&f, "nas");
        scripted.set_hang(true);

        let started = Instant::now();
        assert_eq!(
            source.read_at(&entry(), 0, &mut [0; 4]).await,
            Err(SourceError::Timeout)
        );
        assert_eq!(started.elapsed(), DEADLINE);
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Online));
        assert_eq!(source.locate(&entry()).await, Err(SourceError::Timeout));
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Unreachable));
    }

    #[tokio::test(start_paused = true)]
    async fn a_success_between_failures_resets_the_count() {
        let f = fixture();
        let (scripted, source) = with_scripted(&f, "nas");
        for _ in 0..3 {
            scripted.fail_with(Some(SourceError::Unreachable("down".into())));
            let _ = source.locate(&entry()).await;
            let _ = source.locate(&entry()).await;
            scripted.fail_with(None);
            source.locate(&entry()).await.unwrap();
        }
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Online));
    }

    #[tokio::test(start_paused = true)]
    async fn entry_errors_do_not_count() {
        let f = fixture();
        let (scripted, source) = with_scripted(&f, "nas");
        for error in [
            SourceError::NotFound(entry()),
            SourceError::Io("permission refusée".into()),
            SourceError::CredentialsRefused,
        ] {
            scripted.fail_with(Some(error));
            for _ in 0..5 {
                let _ = source.locate(&entry()).await;
            }
        }
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Online));
    }

    #[tokio::test(start_paused = true)]
    async fn probes_open_and_close_the_circuit() {
        let f = fixture();
        let (scripted, source) = with_scripted(&f, "nas");

        scripted.set_health(SourceHealth::Unreachable);
        f.registry.probe_all().await;
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Unreachable));

        // A call that was already in flight does not close it: only a probe does.
        let circuit = Arc::clone(&lock(&f.registry.inner.slots)["nas"].circuit);
        let late_success = Outcome::Answered {
            latency: None,
            from_probe: false,
        };
        f.registry.inner.record("nas", &circuit, late_success);
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Unreachable));

        scripted.set_health(SourceHealth::Online);
        f.registry.probe_all().await;
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Online));
        source.locate(&entry()).await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_hanging_probe_counts_as_a_timeout() {
        let f = fixture();
        let (scripted, _) = with_scripted(&f, "nas");
        scripted.set_hang(true);
        f.registry.probe_all().await;
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Online));
        f.registry.probe_all().await;
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Unreachable));
    }

    #[tokio::test(start_paused = true)]
    async fn median_latency_decides_slow_with_hysteresis() {
        let f = fixture();
        let (scripted, _) = with_scripted(&f, "nas");

        scripted.set_delay(Duration::from_millis(1_200));
        f.registry.probe_all().await;
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Slow));

        scripted.set_delay(Duration::from_millis(700));
        for _ in 0..3 {
            f.registry.probe_all().await;
            assert_eq!(f.registry.health("nas"), Some(SourceHealth::Slow));
        }

        scripted.set_delay(Duration::from_millis(300));
        f.registry.probe_all().await;
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Slow));
        f.registry.probe_all().await;
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Online));
    }

    #[tokio::test(start_paused = true)]
    async fn every_change_is_broadcast_once() {
        let f = fixture();
        let mut rx = f.bus.subscribe();
        let (scripted, source) = with_scripted(&f, "nas");

        scripted.fail_with(Some(SourceError::Unreachable("down".into())));
        for _ in 0..6 {
            let _ = source.locate(&entry()).await;
        }
        f.registry.probe_all().await;
        f.registry.probe_all().await;

        use SourceHealth::*;
        assert_eq!(health_events(&f.ui), [Online, Unreachable, Online]);
        let mut published = Vec::new();
        while let Ok(event) = rx.try_recv() {
            published.push(event);
        }
        assert_eq!(
            published,
            [Online, Unreachable, Online].map(|health| AppEvent::SourceHealthChanged {
                source_id: "nas".into(),
                health,
            })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_frozen_source_does_not_delay_another() {
        let f = fixture();
        let (frozen, _) = with_scripted(&f, "frozen");
        frozen.set_hang(true);
        let down = Arc::new(MemorySourceProvider::default());
        down.set_unreachable(true);
        f.registry.register("disk", down);

        let registry = f.registry.clone();
        let probing = tokio::spawn(async move { registry.probe_all().await });
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(f.registry.health("disk"), Some(SourceHealth::Unreachable));
        assert!(!probing.is_finished());
        probing.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn the_monitor_probes_at_registration_then_periodically() {
        let f = fixture();
        tokio::spawn(f.registry.clone().run_monitor());
        let (scripted, _) = with_scripted(&f, "nas");
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(scripted.calls(), 1);

        tokio::time::sleep(HealthPolicy::default().probe_interval).await;
        assert_eq!(scripted.calls(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_listing_times_out_and_ends() {
        let f = fixture();
        let (scripted, source) = with_scripted(&f, "nas");
        scripted.set_hang(true);

        let listed: Vec<_> = source.enumerate().collect().await;
        assert_eq!(listed.len(), 2);
        assert!(listed[0].is_ok());
        assert_eq!(listed[1], Err(SourceError::Timeout));
        // One timeout is not enough to open the circuit.
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Online));
    }

    #[tokio::test(start_paused = true)]
    async fn a_complete_listing_passes_through() {
        let f = fixture();
        let memory = Arc::new(MemorySourceProvider::default());
        memory.put("Films/a.mkv", b"abc", 1);
        memory.put("Films/b.mkv", b"de", 2);
        f.registry.register("disk", memory);
        let source = f.registry.provider("disk").unwrap();

        let listed: Vec<_> = source.enumerate().map(|e| e.unwrap().size).collect().await;
        assert_eq!(listed, [3, 2]);
        let mut buf = [0; 8];
        assert_eq!(
            source
                .read_at(&EntryRef::new("Films/a.mkv").unwrap(), 1, &mut buf)
                .await,
            Ok(2)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn re_registering_resets_the_state_and_unregister_removes() {
        let f = fixture();
        let (scripted, old) = with_scripted(&f, "nas");
        scripted.set_health(SourceHealth::Unreachable);
        f.registry.probe_all().await;
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Unreachable));

        let (_, _) = with_scripted(&f, "nas");
        assert_eq!(f.registry.health("nas"), Some(SourceHealth::Online));
        // The stale handle keeps its own circuit and announces nothing.
        let before = f.ui.events().len();
        let _ = old.locate(&entry()).await;
        assert_eq!(f.ui.events().len(), before);

        f.registry
            .register("disk", Arc::new(MemorySourceProvider::default()));
        assert_eq!(
            f.registry.snapshot(),
            [
                SourceStatus {
                    source_id: "disk".into(),
                    health: SourceHealth::Online
                },
                SourceStatus {
                    source_id: "nas".into(),
                    health: SourceHealth::Online
                },
            ]
        );
        assert!(f.registry.unregister("nas"));
        assert!(!f.registry.unregister("nas"));
        assert!(f.registry.provider("nas").is_none());
        assert_eq!(f.registry.snapshot().len(), 1);
    }
}
