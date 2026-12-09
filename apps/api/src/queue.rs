//! Redis judging queue (docs/PLAN.md §4).
//!
//! The API pushes `{"submission_id": "<uuid>"}` onto the queue list with
//! LPUSH (head). The worker claims with `BLMOVE <queue> <queue>:processing
//! RIGHT RIGHT` — popping the TAIL — so LPUSH (head) + claim-from-tail keeps
//! the queue FIFO (the same contract the pre-Phase-11 BRPOP worker had; do
//! not "optimize" the producer to RPUSH without flipping the claim side).
//! A failed enqueue means the submission could not enter judging — the caller
//! is expected to mark the submission failed with a reason instead of
//! pretending it is queued.
//!
//! Phase 20 adds a third job type on the SAME queue: on-demand statement
//! validations, pushed as
//! `{"job_type": "validate_statement", "validate_statement_id": "<uuid>",
//! "validate_row_id": "<uuid>"}` ([`enqueue_statement_validation`]) — both
//! ids: the statement to check + the `statement_validations` row the job
//! finalizes (finalize-own-row). Phase 23 adds a fourth: test-generator
//! runs, pushed as
//! `{"job_type": "generate_statement_tests", "generate_statement_id": "<uuid>",
//! "generate_row_id": "<uuid>"}` ([`enqueue_statement_generation`]) — the
//! same both-ids/finalize-own-row contract for the `statement_generations`
//! row. The `job_type` field is the discriminator — submission/curation
//! payloads are unchanged (field-additive only), and a payload without
//! `job_type` defaults to a submission job (the worker's
//! `JobPayload::dispatch` documents the full matrix).

use redis::AsyncCommands;
use uuid::Uuid;

use crate::error::ApiError;

/// Push a judging job onto the queue. Errors are surfaced as 503 so the
/// submission is not left dangling in `queued`.
pub async fn enqueue_submission(
    redis_url: &str,
    queue: &str,
    submission_id: Uuid,
) -> Result<(), ApiError> {
    let client = redis::Client::open(redis_url)
        .map_err(|e| ApiError::ServiceUnavailable(format!("judging queue unavailable: {e}")))?;
    let mut conn = client
        .get_multiplexed_async_connection()
        .await
        .map_err(|e| ApiError::ServiceUnavailable(format!("judging queue unavailable: {e}")))?;

    let payload = serde_json::json!({ "submission_id": submission_id.to_string() }).to_string();
    conn.lpush::<_, _, ()>(queue, payload)
        .await
        .map_err(|e| ApiError::ServiceUnavailable(format!("could not enqueue submission: {e}")))?;
    Ok(())
}

/// Push a curation auto-check onto the judging queue. Errors are surfaced as
/// 503 so the caller can roll back the request row it created moments ago.
pub async fn enqueue_curation_check(
    redis_url: &str,
    queue: &str,
    request_id: Uuid,
) -> Result<(), ApiError> {
    let client = redis::Client::open(redis_url)
        .map_err(|e| ApiError::ServiceUnavailable(format!("judging queue unavailable: {e}")))?;
    let mut conn = client
        .get_multiplexed_async_connection()
        .await
        .map_err(|e| ApiError::ServiceUnavailable(format!("judging queue unavailable: {e}")))?;

    let payload = serde_json::json!({ "curation_request_id": request_id.to_string() }).to_string();
    conn.lpush::<_, _, ()>(queue, payload).await.map_err(|e| {
        ApiError::ServiceUnavailable(format!("could not enqueue curation check: {e}"))
    })?;
    Ok(())
}

/// Push an on-demand statement validation (Phase 20) onto the judging
/// queue. The payload carries the `job_type` discriminator
/// (`validate_statement`) — the worker dispatches on it; legacy payloads
/// without a `job_type` default to submission jobs (the worker's
/// `JobPayload::dispatch` documents the full matrix). Errors are surfaced
/// as 503 so the caller can roll back the `statement_validations` row it
/// created moments ago (the curation-submit rollback pattern).
pub async fn enqueue_statement_validation(
    redis_url: &str,
    queue: &str,
    statement_id: Uuid,
    row_id: Uuid,
) -> Result<(), ApiError> {
    let client = redis::Client::open(redis_url)
        .map_err(|e| ApiError::ServiceUnavailable(format!("judging queue unavailable: {e}")))?;
    let mut conn = client
        .get_multiplexed_async_connection()
        .await
        .map_err(|e| ApiError::ServiceUnavailable(format!("judging queue unavailable: {e}")))?;

    // BOTH ids: the statement to check + the row the worker finalizes
    // (finalize-own-row, Phase 20 review — a requeued/recovered job
    // finalizes its OWN row; a stale job can never clobber a newer
    // validation's row).
    let payload = serde_json::json!({
        "job_type": "validate_statement",
        "validate_statement_id": statement_id.to_string(),
        "validate_row_id": row_id.to_string(),
    })
    .to_string();
    conn.lpush::<_, _, ()>(queue, payload)
        .await
        .map_err(|e| ApiError::ServiceUnavailable(format!("could not enqueue validation: {e}")))?;
    Ok(())
}

/// Push a test-generator run (Phase 23) onto the judging queue. The payload
/// carries the `job_type` discriminator (`generate_statement_tests`) + BOTH
/// ids — the statement to generate for and the `statement_generations` row
/// the job finalizes (finalize-own-row, the Phase 20 contract). Errors are
/// surfaced as 503 so the caller can roll back the `statement_generations`
/// row it created moments ago (the curation-submit rollback pattern).
pub async fn enqueue_statement_generation(
    redis_url: &str,
    queue: &str,
    statement_id: Uuid,
    row_id: Uuid,
) -> Result<(), ApiError> {
    let client = redis::Client::open(redis_url)
        .map_err(|e| ApiError::ServiceUnavailable(format!("judging queue unavailable: {e}")))?;
    let mut conn = client
        .get_multiplexed_async_connection()
        .await
        .map_err(|e| ApiError::ServiceUnavailable(format!("judging queue unavailable: {e}")))?;

    // BOTH ids: the statement to generate for + the row the worker
    // finalizes (finalize-own-row — a requeued/recovered job finalizes ITS
    // OWN row; a stale job can never clobber a newer generation's row).
    let payload = serde_json::json!({
        "job_type": "generate_statement_tests",
        "generate_statement_id": statement_id.to_string(),
        "generate_row_id": row_id.to_string(),
    })
    .to_string();
    conn.lpush::<_, _, ()>(queue, payload)
        .await
        .map_err(|e| ApiError::ServiceUnavailable(format!("could not enqueue generation: {e}")))?;
    Ok(())
}

/// Number of jobs waiting in the judging queue. Returns `None` when the
/// queue is unreachable or not configured — the admin overview renders this
/// as "unknown", never as a crash.
pub async fn queue_depth(redis_url: &str, queue: &str) -> Option<i64> {
    if redis_url.is_empty() {
        return None;
    }
    let client = redis::Client::open(redis_url).ok()?;
    let mut conn = client.get_multiplexed_async_connection().await.ok()?;
    conn.llen::<_, i64>(queue).await.ok()
}

/// Number of jobs currently CLAIMED by workers — the processing list
/// (`<queue>:processing`, Phase 11). Same best-effort contract as
/// [`queue_depth`]: `None` when the queue is unreachable/unconfigured.
///
/// The key derivation MUST match the worker's
/// (`apps/worker/src/queue.rs::processing_key`).
pub async fn processing_depth(redis_url: &str, queue: &str) -> Option<i64> {
    if redis_url.is_empty() {
        return None;
    }
    let client = redis::Client::open(redis_url).ok()?;
    let mut conn = client.get_multiplexed_async_connection().await.ok()?;
    conn.llen::<_, i64>(format!("{queue}:processing"))
        .await
        .ok()
}
