//! Redis queue consumption loop (docs/PLAN.md §4).
//!
//! The API pushes JSON onto the queue list — `{"submission_id": "<uuid>"}`
//! for uploads and `{"curation_request_id": "<uuid>"}` for curation
//! auto-checks. This worker BRPOPs the list and processes jobs one at a time
//! (concurrency can be raised later; the sandbox does not benefit from
//! over-subscription on a typical self-hosted box).
//!
//! Ops-grade behavior on startup:
//!   - a docker CLI probe (fail fast when the daemon is unreachable)
//!   - a reaper that fails any submissions stuck in compiling/running (the
//!     previous worker died mid-run — the jobs must not linger forever)
//!   - a periodic heartbeat file (drives the compose healthcheck)

use std::sync::Arc;

use redis::AsyncCommands;

use crate::check;
use crate::config::WorkerConfig;
use crate::models::JobPayload;
use crate::runner::{self, JudgeOutcome};

/// Connect to Redis and process jobs until shutdown.
pub async fn run_queue(
    config: Arc<WorkerConfig>,
    pool: sqlx::PgPool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Fail fast when the docker daemon is unreachable — a worker that cannot
    // spawn sandboxes is useless and would only log errors forever.
    probe_docker(&config)?;

    // Fail anything the previous worker left in flight. `queued` jobs are
    // left alone — a new worker will pick them up.
    fail_stale_in_flight(&pool).await?;

    write_heartbeat(&config);

    let client = redis::Client::open(config.redis_url.clone())?;
    let mut conn = client
        .get_multiplexed_async_connection()
        .await
        .map_err(|e| format!("redis connection failed: {e}"))?;

    tracing::info!(queue = %config.redis_queue, "waiting for judging jobs");

    loop {
        let popped: Option<(String, String)> =
            match conn.brpop(config.redis_queue.clone(), 1.0).await {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!(error = %e, "redis brpop error — retry after pause");
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    continue;
                }
            };
        let Some((_key, payload)) = popped else {
            write_heartbeat(&config);
            continue; // timeout — no job arrived
        };

        write_heartbeat(&config);

        let job: JobPayload = match serde_json::from_str(&payload) {
            Ok(j) => j,
            Err(e) => {
                tracing::warn!(error = %e, payload = %payload, "discarding malformed job");
                continue;
            }
        };

        if let Some(submission_id) = job.submission_id {
            process_submission_job(&pool, &config, submission_id).await;
        } else if let Some(request_id) = job.curation_request_id {
            process_curation_check_job(&pool, &config, request_id).await;
        } else {
            tracing::warn!(payload = %payload, "discarding job with neither submission_id nor curation_request_id");
        }
    }
}

/// Fail fast when the docker CLI cannot talk to a daemon. Jobs would waste
/// resources and the submission would rot in some non-terminal state.
fn probe_docker(config: &WorkerConfig) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let out = std::process::Command::new(&config.docker_bin)
        .args(["info"])
        .output()
        .map_err(|e| format!("docker CLI probe failed to spawn: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "docker CLI probe failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )
        .into());
    }
    Ok(())
}

/// Mark submissions that were in flight when the previous worker died as
/// failed, with a reason. Queued jobs are left alone.
///
/// Public so integration tests can drive it directly.
pub async fn fail_stale_in_flight(
    pool: &sqlx::PgPool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let reason = "worker restarted — the submission was interrupted";
    let rows = sqlx::query(
        "UPDATE submissions SET status = 'failed', failure_reason = $1 \
         WHERE status IN ('compiling', 'running') \
         RETURNING id",
    )
    .bind(reason)
    .fetch_all(pool)
    .await?;

    // A submission's in-flight judge runs must end too.
    sqlx::query(
        "UPDATE judge_runs SET status = 'failed' WHERE status IN ('compiling', 'running') \
         AND submission_id IN (SELECT id FROM submissions WHERE status = 'failed')",
    )
    .execute(pool)
    .await?;

    if !rows.is_empty() {
        tracing::warn!(
            count = rows.len(),
            "marked stale in-flight submissions as failed (previous worker died)"
        );
    }
    Ok(())
}

/// Write the liveness heartbeat (current unix epoch seconds) so the compose
/// healthcheck can report the worker as alive. Never fails the queue loop.
fn write_heartbeat(config: &WorkerConfig) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Err(e) = std::fs::write(&config.heartbeat_file, now.to_string()) {
        tracing::warn!(path = %config.heartbeat_file, error = %e, "could not write worker heartbeat");
    }
}

async fn process_submission_job(
    pool: &sqlx::PgPool,
    config: &Arc<WorkerConfig>,
    submission_id: uuid::Uuid,
) {
    tracing::info!(%submission_id, "processing submission");

    let outcome = runner::process_submission(pool, config, submission_id).await;
    match outcome {
        Ok(JudgeOutcome {
            scored: true,
            aggregate_pct,
            duration_ms,
        }) => {
            tracing::info!(
                %submission_id,
                aggregate_pct = %aggregate_pct,
                duration_ms, "scored"
            );
        }
        Ok(JudgeOutcome {
            scored: false,
            aggregate_pct,
            duration_ms,
        }) => {
            tracing::warn!(
                %submission_id,
                aggregate_pct = %aggregate_pct,
                duration_ms, "submission failed (compile error / unsupported)"
            );
        }
        Err(e) => {
            tracing::error!(%submission_id, error = %e, "judging failed — submission marked failed");
            mark_failed(pool, submission_id, Some(&e.to_string())).await;
        }
    }
}

async fn process_curation_check_job(
    pool: &sqlx::PgPool,
    config: &Arc<WorkerConfig>,
    request_id: uuid::Uuid,
) {
    tracing::info!(%request_id, "processing curation auto-check");

    match check::process_curation_check(pool, config, request_id).await {
        Ok(outcome) => {
            if outcome.passed {
                tracing::info!(
                    %request_id,
                    detail_len = outcome.detail.len(),
                    "curation auto-check passed"
                );
            } else {
                tracing::warn!(%request_id, "curation auto-check rejected");
            }
        }
        Err(e) => {
            // The request was marked rejected with a detail in the DB by the
            // check itself (or could not be loaded); log and move on.
            tracing::error!(%request_id, error = %e, "curation auto-check failed");
        }
    }
}

/// Mark a submission (and its in-flight judge runs) failed. When a reason
/// is given it is stored on the submission (`failure_reason`) so the user
/// sees WHY the run failed — e.g. the Phase 9 staging disk watchdog kill.
async fn mark_failed(pool: &sqlx::PgPool, submission_id: uuid::Uuid, reason: Option<&str>) {
    if let Some(reason) = reason {
        let _ = sqlx::query(
            "UPDATE submissions SET status = 'failed', failure_reason = $1 WHERE id = $2 AND status IN ('queued', 'compiling', 'running')",
        )
        .bind(reason)
        .bind(submission_id)
        .execute(pool)
        .await;
    } else {
        let _ = sqlx::query(
            "UPDATE submissions SET status = 'failed' WHERE id = $1 AND status IN ('queued', 'compiling', 'running')",
        )
        .bind(submission_id)
        .execute(pool)
        .await;
    }
    let _ = sqlx::query(
        "UPDATE judge_runs SET status = 'failed' WHERE submission_id = $1 AND status IN ('queued', 'compiling', 'running')",
    )
    .bind(submission_id)
    .execute(pool)
    .await;
}
