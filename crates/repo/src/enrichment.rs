//! SQLite implementation of `EnrichmentRepository` (`enrichment_job`).

use std::sync::Arc;

use async_trait::async_trait;
use om_core::repository::not_found;
use om_core::{
    AppError, Clock, EnrichmentJob, EnrichmentRepository, JobOutcome, JobStatus, PARKED_AT_MS,
    Provider,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection, SqlitePool};

use crate::db::{Violation, db_error, from_sql, to_sql, violation};

pub struct SqliteEnrichmentRepository {
    pool: SqlitePool,
    clock: Arc<dyn Clock>,
}

impl SqliteEnrichmentRepository {
    pub fn new(pool: SqlitePool, clock: Arc<dyn Clock>) -> Self {
        Self { pool, clock }
    }

    fn now(&self) -> i64 {
        to_sql(self.clock.now_ms())
    }
}

macro_rules! job_columns {
    () => {
        "id, media_item_id, provider, status, attempts, next_attempt_at, last_error, \
         created_at, updated_at"
    };
}

const PARKED: i64 = PARKED_AT_MS as i64;

fn job_id(item_id: &str, provider: Provider) -> String {
    format!("job:{item_id}:{}", provider.as_str())
}

/// Queues a job due at `now` unless the work has one for this provider. Also
/// used by `attach_works`, inside the transaction that creates the work.
pub(crate) async fn insert_job(
    conn: &mut SqliteConnection,
    item_id: &str,
    provider: Provider,
    now: i64,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT OR IGNORE INTO enrichment_job \
         (id, media_item_id, provider, next_attempt_at, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?4, ?4)",
    )
    .bind(job_id(item_id, provider))
    .bind(item_id)
    .bind(provider.as_str())
    .bind(now)
    .execute(&mut *conn)
    .await
    .map_err(|e| match violation(&e) {
        Some(Violation::ForeignKey) => not_found("Média", item_id),
        _ => db_error(e),
    })?;
    Ok(())
}

fn job_from_row(row: &SqliteRow) -> Result<EnrichmentJob, AppError> {
    let provider: &str = row.try_get("provider").map_err(db_error)?;
    let status: &str = row.try_get("status").map_err(db_error)?;
    Ok(EnrichmentJob {
        id: row.try_get("id").map_err(db_error)?,
        media_item_id: row.try_get("media_item_id").map_err(db_error)?,
        provider: Provider::parse(provider)
            .ok_or_else(|| db_error(format!("fournisseur inconnu : {provider}")))?,
        status: JobStatus::parse(status)
            .ok_or_else(|| db_error(format!("état de tâche inconnu : {status}")))?,
        attempts: u32::try_from(from_sql(row.try_get("attempts").map_err(db_error)?))
            .unwrap_or(u32::MAX),
        next_attempt_at_ms: from_sql(row.try_get("next_attempt_at").map_err(db_error)?),
        last_error: row.try_get("last_error").map_err(db_error)?,
        created_at_ms: from_sql(row.try_get("created_at").map_err(db_error)?),
        updated_at_ms: from_sql(row.try_get("updated_at").map_err(db_error)?),
    })
}

#[async_trait]
impl EnrichmentRepository for SqliteEnrichmentRepository {
    async fn enqueue(&self, item_id: &str, provider: Provider) -> Result<(), AppError> {
        let mut conn = self.pool.acquire().await.map_err(db_error)?;
        insert_job(&mut conn, item_id, provider, self.now()).await
    }

    async fn job(
        &self,
        item_id: &str,
        provider: Provider,
    ) -> Result<Option<EnrichmentJob>, AppError> {
        sqlx::query(concat!(
            "SELECT ",
            job_columns!(),
            " FROM enrichment_job WHERE media_item_id = ?1 AND provider = ?2"
        ))
        .bind(item_id)
        .bind(provider.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error)?
        .as_ref()
        .map(job_from_row)
        .transpose()
    }

    async fn claim_due(
        &self,
        provider: Provider,
        now_ms: u64,
    ) -> Result<Option<EnrichmentJob>, AppError> {
        // One statement: selecting and claiming cannot be split by another writer.
        sqlx::query(concat!(
            "UPDATE enrichment_job SET status = 'running', updated_at = ?4 WHERE id = \
             (SELECT id FROM enrichment_job WHERE provider = ?1 AND status = 'pending' \
             AND next_attempt_at <= ?2 AND next_attempt_at < ?3 \
             ORDER BY next_attempt_at, created_at, id LIMIT 1) RETURNING ",
            job_columns!()
        ))
        .bind(provider.as_str())
        .bind(to_sql(now_ms))
        .bind(PARKED)
        .bind(self.now())
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error)?
        .as_ref()
        .map(job_from_row)
        .transpose()
    }

    async fn finish(&self, job_id: &str, outcome: JobOutcome) -> Result<(), AppError> {
        let now = self.now();
        let query = match &outcome {
            JobOutcome::Done => sqlx::query(
                "UPDATE enrichment_job SET status = 'done', attempts = attempts + 1, \
                 last_error = NULL, updated_at = ?2 WHERE id = ?1",
            )
            .bind(job_id)
            .bind(now),
            JobOutcome::Failed { error } => sqlx::query(
                "UPDATE enrichment_job SET status = 'failed', attempts = attempts + 1, \
                 last_error = ?3, updated_at = ?2 WHERE id = ?1",
            )
            .bind(job_id)
            .bind(now)
            .bind(error),
            JobOutcome::Retry { at_ms, error } => sqlx::query(
                "UPDATE enrichment_job SET status = 'pending', attempts = attempts + 1, \
                 next_attempt_at = ?4, last_error = ?3, updated_at = ?2 WHERE id = ?1",
            )
            .bind(job_id)
            .bind(now)
            .bind(error)
            .bind(to_sql(*at_ms).min(PARKED - 1)),
            JobOutcome::Parked { error } => sqlx::query(
                "UPDATE enrichment_job SET status = 'pending', next_attempt_at = ?4, \
                 last_error = ?3, updated_at = ?2 WHERE id = ?1",
            )
            .bind(job_id)
            .bind(now)
            .bind(error)
            .bind(PARKED),
        };
        let done = query.execute(&self.pool).await.map_err(db_error)?;
        if done.rows_affected() == 0 {
            return Err(not_found("Tâche", job_id));
        }
        Ok(())
    }

    async fn next_due_at(&self, provider: Provider) -> Result<Option<u64>, AppError> {
        let at: Option<i64> = sqlx::query_scalar(
            "SELECT MIN(next_attempt_at) FROM enrichment_job \
             WHERE provider = ?1 AND status = 'pending' AND next_attempt_at < ?2",
        )
        .bind(provider.as_str())
        .bind(PARKED)
        .fetch_one(&self.pool)
        .await
        .map_err(db_error)?;
        Ok(at.map(from_sql))
    }

    async fn park_pending(&self, provider: Provider, error: &str) -> Result<u64, AppError> {
        let done = sqlx::query(
            "UPDATE enrichment_job SET next_attempt_at = ?2, last_error = ?3, updated_at = ?4 \
             WHERE provider = ?1 AND status = 'pending' AND next_attempt_at <> ?2",
        )
        .bind(provider.as_str())
        .bind(PARKED)
        .bind(error)
        .bind(self.now())
        .execute(&self.pool)
        .await
        .map_err(db_error)?;
        Ok(done.rows_affected())
    }

    async fn wake(&self, provider: Provider, now_ms: u64, parked: bool) -> Result<u64, AppError> {
        let done = sqlx::query(
            "UPDATE enrichment_job SET next_attempt_at = ?2, updated_at = ?3 \
             WHERE provider = ?1 AND status = 'pending' AND next_attempt_at > ?2 \
             AND (?4 OR next_attempt_at <> ?5)",
        )
        .bind(provider.as_str())
        .bind(to_sql(now_ms))
        .bind(self.now())
        .bind(parked)
        .bind(PARKED)
        .execute(&self.pool)
        .await
        .map_err(db_error)?;
        Ok(done.rows_affected())
    }

    async fn recover(&self) -> Result<u64, AppError> {
        let done = sqlx::query(
            "UPDATE enrichment_job SET status = 'pending', updated_at = ?1 \
             WHERE status = 'running'",
        )
        .bind(self.now())
        .execute(&self.pool)
        .await
        .map_err(db_error)?;
        Ok(done.rows_affected())
    }
}
