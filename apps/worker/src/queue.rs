//! Redis queue consumption loop (docs/PLAN.md §4).
//!
//! The API pushes `{"submission_id": "<uuid>"}` JSON onto the queue list.
//! This worker BRPOPs the list and processes submissions one at a time
//! (concurrency can be raised later; the sandbox does not benefit from
//! over-subscription on a typical self-hosted box).

use std::sync::Arc;

use redis::AsyncCommands;

use crate::config::WorkerConfig;
use crate::models::JobPayload;
use crate::runner::{self, JudgeOutcome};

/// Connect to Redis and process jobs until shutdown.
pub async fn run_queue(
    config: Arc<WorkerConfig>,
    pool: sqlx::PgPool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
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
            continue; // timeout — no job arrived
        };

        let job: JobPayload = match serde_json::from_str(&payload) {
            Ok(j) => j,
            Err(e) => {
                tracing::warn!(error = %e, payload = %payload, "discarding malformed job");
                continue;
            }
        };

        let submission_id = job.submission_id;
        tracing::info!(%submission_id, "processing submission");

        let outcome = runner::process_submission(&pool, &config, submission_id).await;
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
                mark_failed(&pool, submission_id).await;
            }
        }
    }
}

async fn mark_failed(pool: &sqlx::PgPool, submission_id: uuid::Uuid) {
    let _ = sqlx::query(
        "UPDATE submissions SET status = 'failed' WHERE id = $1 AND status IN ('queued', 'compiling', 'running')",
    )
    .bind(submission_id)
    .execute(pool)
    .await;
    let _ = sqlx::query(
        "UPDATE judge_runs SET status = 'failed' WHERE submission_id = $1 AND status IN ('queued', 'compiling', 'running')",
    )
    .bind(submission_id)
    .execute(pool)
    .await;
}
