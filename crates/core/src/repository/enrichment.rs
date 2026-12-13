use async_trait::async_trait;

use crate::AppError;

/// A metadata provider with its own queue lane. Matches the
/// `enrichment_job.provider` column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Provider {
    Tmdb,
    MusicBrainz,
}

impl Provider {
    pub const ALL: [Provider; 2] = [Provider::Tmdb, Provider::MusicBrainz];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tmdb => "tmdb",
            Self::MusicBrainz => "musicbrainz",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == raw)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStatus {
    Pending,
    /// Claimed by the executor. Left over after a crash, it goes back to
    /// `Pending` at the next start (`recover`).
    Running,
    Done,
    /// A final error: retrying would give the same answer.
    Failed,
}

impl JobStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        [Self::Pending, Self::Running, Self::Done, Self::Failed]
            .into_iter()
            .find(|s| s.as_str() == raw)
    }
}

/// `next_attempt_at` of a parked job: pending, but never due until woken.
/// The largest value SQLite stores, so both implementations agree.
pub const PARKED_AT_MS: u64 = i64::MAX as u64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrichmentJob {
    pub id: String,
    pub media_item_id: String,
    pub provider: Provider,
    pub status: JobStatus,
    /// Attempts that reached the provider; a parked job does not count one.
    pub attempts: u32,
    pub next_attempt_at_ms: u64,
    /// An error code (`MetadataError::code`), never a secret.
    pub last_error: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

impl EnrichmentJob {
    pub fn is_parked(&self) -> bool {
        self.status == JobStatus::Pending && self.next_attempt_at_ms == PARKED_AT_MS
    }
}

/// How a claimed job ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobOutcome {
    Done,
    Failed {
        error: String,
    },
    /// Back to pending until `at_ms`, one more attempt counted.
    Retry {
        at_ms: u64,
        error: String,
    },
    /// Back to pending until woken, no attempt counted: the provider is off
    /// until the user acts (no TMDB key, key refused).
    Parked {
        error: String,
    },
}

/// The persistent enrichment queue (`enrichment_job`). Jobs are created by
/// `LibraryRepository::attach_works`, in the transaction that creates their
/// work, so that a crash cannot leave a work that is never enriched.
#[async_trait]
pub trait EnrichmentRepository: Send + Sync {
    /// Queues a job due now, unless the work already has one for this
    /// provider. `not_found` if the work does not exist.
    async fn enqueue(&self, item_id: &str, provider: Provider) -> Result<(), AppError>;

    async fn job(
        &self,
        item_id: &str,
        provider: Provider,
    ) -> Result<Option<EnrichmentJob>, AppError>;

    /// Marks the oldest-due pending job of the provider due at `now_ms` as
    /// running, and returns it.
    async fn claim_due(
        &self,
        provider: Provider,
        now_ms: u64,
    ) -> Result<Option<EnrichmentJob>, AppError>;

    /// Records the end of a running job. `not_found` for an unknown id.
    async fn finish(&self, job_id: &str, outcome: JobOutcome) -> Result<(), AppError>;

    /// Earliest `next_attempt_at` of the provider's pending jobs, parked ones
    /// excluded.
    async fn next_due_at(&self, provider: Provider) -> Result<Option<u64>, AppError>;

    /// Parks every pending job of the provider. Returns how many.
    async fn park_pending(&self, provider: Provider, error: &str) -> Result<u64, AppError>;

    /// Makes every pending job of the provider due at `now_ms` at the latest,
    /// parked ones too if `parked` (a key was saved, the app starts): the
    /// network coming back does not lift a missing or refused key. Returns
    /// how many moved.
    async fn wake(&self, provider: Provider, now_ms: u64, parked: bool) -> Result<u64, AppError>;

    /// Puts jobs left running by a previous process back to pending, due at
    /// their former date. Returns how many.
    async fn recover(&self) -> Result<u64, AppError>;
}
