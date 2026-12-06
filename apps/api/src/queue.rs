//! Redis judging queue (docs/PLAN.md §4).
//!
//! The API pushes `{"submission_id": "<uuid>"}` onto the queue list; the
//! worker BRPOPs from the right end, so LPUSH (head) keeps the queue FIFO.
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
