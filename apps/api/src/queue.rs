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
