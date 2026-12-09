//! Redis queue consumption loop (docs/PLAN.md §4) — processing-list queue
//! with retries, bounded concurrency and graceful drain (Phase 11).
//!
//! ## The queue
//!
//! The API pushes JSON onto `prepass:judge` — `{"submission_id": "<uuid>"}`
//! for uploads, `{"curation_request_id": "<uuid>"}` for curation
//! auto-checks, (Phase 20)
//! `{"job_type": "validate_statement", "validate_statement_id": "<uuid>",
//! "validate_row_id": "<uuid>"}` for on-demand statement validations, and
//! (Phase 23)
//! `{"job_type": "generate_statement_tests", "generate_statement_id": "<uuid>",
//! "generate_row_id": "<uuid>"}` for test-generator runs. The `job_type`
//! field is the discriminator for the new shapes; LEGACY payloads carry no
//! `job_type` and dispatch on their id field (the discriminator defaults to
//! submission — see [`JobPayload::dispatch`] for the full matrix; new
//! worker + old jobs work). Pre-Phase-11 producers omit `attempt`; a missing
//! attempt means 1.
//! This worker CLAIMS a job with
//! `BLMOVE prepass:judge prepass:judge:processing RIGHT RIGHT <timeout>`
//! (Redis ≥ 6.2; the `redis` 0.32 crate supports BLMOVE natively — no
//! BRPOPLPUSH fallback needed). The claim pops the TAIL, matching the API's
//! LPUSH-to-the-head producer — the queue stays FIFO, exactly like the
//! pre-Phase-11 BRPOP behavior. Jobs are ACKED with
//! `LREM prepass:judge:processing 1 <exact payload bytes>` once the job is
//! finished, failed-with-reason, or discarded. The ack is byte-exact against
//! the string the worker popped; requeues use the canonical
//! [`JobPayload::to_payload_string`] serialization (fixed field order), so
//! every requeued copy of a job looks identical.
//!
//! Payloads carry `attempt` (1-based). Transient [`JudgeError`]s requeue the
//! job with attempt+1 until `JUDGE_MAX_ATTEMPTS` (default 3), then fail the
//! submission / reject the curation request / fail the validation row
//! (`statement_validations` → `error`, Phase 20) with a reason naming the
//! attempts. Permanent errors (not found, malformed payload, program-caused
//! staging failures) fail immediately — see [`JudgeError::is_transient`].
//!
//! ## Startup recovery & reconciliation with the Phase 8 reaper
//!
//! On startup the worker drains `prepass:judge:processing`
//! ([`recover_processing_queue`]) BEFORE the Phase 8 in-flight reaper runs:
//! every entry is a job a worker claimed but never acked (it died, or this
//! is a second worker starting while an older one is still alive — the
//! documented overlap window, docs/DEPLOY.md §"Horizontal scaling"). Entries
//! with `attempt < max` are requeued with attempt+1 (their submissions go
//! back to `queued`, stale judge runs ended; Phase 20 validation jobs carry
//! BOTH ids — the requeued job finalizes its OWN row, overwriting a reaper
//! 'error' with the real results, so a crash mid-validation never loses the
//! run); exhausted entries are failed/rejected/failed-with-reason with a
//! reason (submission failed, curation request rejected, validation row →
//! 'error').
//!
//! BOTH requeue paths do the same DB reset — the in-loop transient-failure
//! requeue (`requeue_job`) mirrors the recovery one — so "requeued jobs are
//! back to `queued`" holds whenever the reaper runs.
//!
//! The two mechanisms are complementary and never overlap: the reaper
//! ([`fail_stale_in_flight`]) only sees work the QUEUE cannot account for —
//! rows stuck in compiling/running whose payload was lost outside the
//! processing list's reach (a Redis data loss/flush, a job popped by a
//! pre-Phase-11 BRPOP worker that died, operator disruption). Requeued
//! jobs are back to `queued` by the time the reaper runs, so it cannot
//! double-handle them; nothing the queue tracks is dropped on the floor.
//!
//! ## Concurrency & shutdown
//!
//! `WORKER_CONCURRENCY` (default 1) bounds the number of jobs processed at
//! once; jobs are fully isolated (per-submission, per-attempt staging dirs).
//! SIGTERM/SIGINT stop claiming, let in-flight jobs finish and ack (bounded
//! by [`GRACEFUL_DRAIN_TIMEOUT`]), then exit. `--once` mode is unchanged.
//!
//! Ops-grade behavior on startup:
//!   - a docker CLI probe (fail fast when the daemon is unreachable)
//!   - the processing-list recovery + the Phase 8 reaper (above)
//!   - a periodic heartbeat file (drives the compose healthcheck)

use std::sync::Arc;
use std::time::{Duration, Instant};

use redis::AsyncCommands;
use tokio::sync::watch;

use crate::check::{self, CheckError};
use crate::config::WorkerConfig;
use crate::db;
use crate::generation;
use crate::models::{JobDispatch, JobPayload};
use crate::runner::{self, JudgeError, JudgeOutcome};

/// Suffix the worker appends to the queue key for the processing list
/// (`prepass:judge` → `prepass:judge:processing`). The API derives the same
/// key for the admin stats (apps/api/src/queue.rs) — keep the two in sync.
pub fn processing_key(queue: &str) -> String {
    format!("{queue}:processing")
}

/// Graceful-drain bound: after a shutdown signal, in-flight jobs get this
/// long to finish (and ack); then the worker exits regardless. Unfinished
/// jobs stay in the processing list — the next worker startup recovers them
/// (requeue with attempt+1, or fail when attempts are exhausted). The
/// production compose stack applies its own SIGKILL grace on top (docker
/// stop semantics) — see docs/DEPLOY.md §"Horizontal scaling".
pub const GRACEFUL_DRAIN_TIMEOUT: Duration = Duration::from_secs(30);

/// Connect to Redis and process jobs until shutdown (SIGTERM/SIGINT →
/// graceful drain).
pub async fn run_queue(
    config: Arc<WorkerConfig>,
    pool: sqlx::PgPool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Signal plumbing: SIGTERM/SIGINT flip the shutdown flag; the claim loop
    // stops claiming and drains. Tests drive `run_queue_with_shutdown`
    // directly (no real signals in a test process).
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    spawn_signal_listener(shutdown_tx);
    run_queue_with_shutdown(config, pool, shutdown_rx).await
}

/// The queue loop with an externally controllable shutdown flag — the seam
/// tests use to drain without sending real signals.
pub async fn run_queue_with_shutdown(
    config: Arc<WorkerConfig>,
    pool: sqlx::PgPool,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Fail fast when the docker daemon is unreachable — a worker that cannot
    // spawn sandboxes is useless and would only log errors forever.
    probe_docker(&config)?;

    let client = redis::Client::open(config.redis_url.clone())?;
    let mut conn = client
        .get_multiplexed_async_connection()
        .await
        .map_err(|e| format!("redis connection failed: {e}"))?;

    // Phase 11 startup recovery — BEFORE the Phase 8 reaper, so requeued
    // jobs are back to 'queued' when the reaper runs (no double-handling;
    // see the module docs + fail_stale_in_flight).
    recover_processing_queue(&config, &mut conn, &pool).await?;

    // Phase 8 reaper — now scoped to work the queue cannot account for.
    fail_stale_in_flight(&pool).await?;

    // Heartbeat in the background (~1 s) — also covers long-running jobs,
    // which the old inline loop could not (the claim loop blocks on a free
    // slot while a job runs).
    spawn_heartbeat_task(config.clone(), shutdown.clone());

    let processing = processing_key(&config.redis_queue);
    let permits = Arc::new(tokio::sync::Semaphore::new(
        config.worker_concurrency.max(1),
    ));
    let mut in_flight: Vec<tokio::task::JoinHandle<()>> = Vec::new();

    tracing::info!(
        queue = %config.redis_queue,
        processing = %processing,
        concurrency = config.worker_concurrency,
        max_attempts = config.judge_max_attempts,
        "waiting for judging jobs"
    );

    'claims: loop {
        if is_shutdown(&shutdown) {
            break 'claims;
        }
        // BLMOVE claim (blocks ≤ 1 s). Deliberately NOT cancelled on shutdown
        // mid-flight: dropping the future after the command landed
        // server-side would orphan the payload in the processing list without
        // this worker ever seeing it. The flag is checked between claims —
        // shutdown is noticed within ~1 s.
        // NOTE: BLMOVE returns the moved ELEMENT only (unlike BRPOPLPUSH's
        // (source, element) pair).
        // Direction: the API LPUSHes new jobs to the HEAD (apps/api/src/queue.rs),
        // so claiming from the TAIL (`Direction::Right`) keeps the queue FIFO —
        // exactly what the pre-Phase-11 BRPOP-from-the-tail behavior did.
        // Claiming from the head would invert the queue to LIFO and starve the
        // oldest submissions under sustained load (reviewer-pinned:
        // `reviewer_queue_claims_jobs_in_arrival_order`).
        let popped: Option<String> = match conn
            .blmove(
                config.redis_queue.clone(),
                processing.clone(),
                redis::Direction::Right,
                redis::Direction::Right,
                1.0,
            )
            .await
        {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(error = %e, "redis blmove error — retry after pause");
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue 'claims;
            }
        };
        let Some(payload) = popped else {
            continue 'claims; // timeout — no job arrived
        };

        if is_shutdown(&shutdown) {
            // Claimed right as the shutdown signal arrived — hand it back
            // un-processed instead of starting a new job.
            unclaim(&mut conn, &config.redis_queue, &processing, &payload).await;
            break 'claims;
        }

        // Bounded concurrency: wait for a free slot. The job stays claimed in
        // the processing list while waiting (crash-safe — the next worker's
        // startup recovery would requeue it).
        let permit = match wait_for_slot(&permits, &mut shutdown).await {
            Ok(p) => p,
            Err(()) => {
                unclaim(&mut conn, &config.redis_queue, &processing, &payload).await;
                break 'claims;
            }
        };

        // Cheap clones per job: PgPool/WorkerConfig are Arc-backed, the
        // MultiplexedConnection is internally shared, and the processing key
        // is a small string. (The `async move` capture happens per iteration —
        // moving the originals would break the loop.)
        let job_conn = conn.clone();
        let job_pool = pool.clone();
        let job_config = config.clone();
        let job_processing = processing.clone();
        let handle = tokio::spawn(async move {
            let _permit = permit; // held for the whole job — bounds concurrency
            let mut job_conn = job_conn;
            process_claimed_job(
                &job_pool,
                &job_config,
                &mut job_conn,
                &job_processing,
                payload,
            )
            .await;
        });
        in_flight.push(handle);
        // Keep the vec bounded: finished handles are reaped.
        in_flight.retain(|h| !h.is_finished());
    }

    drain_in_flight(&mut in_flight).await;
    Ok(())
}

/// One claimed job, end to end: parse → process → ack / requeue / fail.
async fn process_claimed_job(
    pool: &sqlx::PgPool,
    config: &Arc<WorkerConfig>,
    conn: &mut redis::aio::MultiplexedConnection,
    processing: &str,
    raw_payload: String,
) {
    write_heartbeat(config);

    let job: JobPayload = match serde_json::from_str(&raw_payload) {
        Ok(j) => j,
        Err(e) => {
            // Malformed payload — permanent: discard and ack so the entry
            // does not linger in the processing list.
            tracing::warn!(error = %e, payload = %raw_payload, "discarding malformed job");
            ack_job(conn, processing, &raw_payload).await;
            return;
        }
    };

    let attempt = job.attempt_no();
    let max_attempts = config.judge_max_attempts.max(1);

    // Phase 20: dispatch on the job-type discriminator (legacy payloads
    // default to the id-field meaning — see JobPayload::dispatch). An
    // unknown/inconsistent combination is discarded like a malformed
    // payload: it can never be processed safely.
    let failure = match job.dispatch() {
        JobDispatch::Submission(submission_id) => {
            match run_submission_job(pool, config, submission_id, attempt).await {
                Ok(()) => None,
                Err(e) => Some(JobFailure {
                    kind: JobKind::Submission(submission_id),
                    is_transient: e.is_transient(),
                    reason: e.to_string(),
                }),
            }
        }
        JobDispatch::CurationCheck(request_id) => {
            match run_curation_check_job(pool, config, request_id, attempt).await {
                Ok(()) => None,
                Err(e) => Some(JobFailure {
                    kind: JobKind::Curation(request_id),
                    is_transient: e.is_transient(),
                    reason: e.to_string(),
                }),
            }
        }
        JobDispatch::Validation {
            statement_id,
            row_id,
        } => match run_validation_job(pool, config, statement_id, row_id, attempt).await {
            Ok(()) => None,
            Err(e) => Some(JobFailure {
                kind: JobKind::Validation(row_id),
                is_transient: e.is_transient(),
                reason: e.to_string(),
            }),
        },
        JobDispatch::Generation {
            statement_id,
            row_id,
        } => match run_generation_job(pool, config, statement_id, row_id, attempt).await {
            Ok(()) => None,
            Err(e) => Some(JobFailure {
                kind: JobKind::Generation(row_id),
                is_transient: e.is_transient(),
                reason: e.to_string(),
            }),
        },
        JobDispatch::Malformed => {
            tracing::warn!(payload = %raw_payload, "discarding job with an unknown/inconsistent job type or id");
            ack_job(conn, processing, &raw_payload).await;
            return;
        }
    };

    let Some(failure) = failure else {
        // Reached a terminal state (scored / failed-with-reason / rejected
        // by design) — ack.
        ack_job(conn, processing, &raw_payload).await;
        return;
    };

    if failure.is_transient && attempt < max_attempts {
        // Transient, retries left — requeue with attempt+1 (acked inside).
        requeue_job(
            pool,
            conn,
            &config.redis_queue,
            processing,
            &job,
            attempt + 1,
            &raw_payload,
        )
        .await;
        return;
    }

    // Permanent, or transient with no attempts left — fail with a reason.
    // The exhausted reason NAMES the attempts (the acceptance criterion);
    // curation notes follow the Phase 6 auto-check-failure contract
    // ("auto-check could not complete: …" — decision rejected + statement
    // curation_status flipped while pending, via finalize_curation_check).
    let reason = if failure.is_transient {
        format!("exhausted {attempt} attempts — {}", failure.reason)
    } else {
        failure.reason.clone()
    };
    let reason = match failure.kind {
        JobKind::Curation(_) => format!("auto-check could not complete: {reason}"),
        // Phase 20: the validation row fails with a reason (status 'error')
        // — a lost validation job never crashes the worker or leaves the
        // row stuck in 'running'.
        JobKind::Validation(_) => format!("validation could not complete: {reason}"),
        // Phase 23: the same contract for generation rows.
        JobKind::Generation(_) => format!("generation could not complete: {reason}"),
        JobKind::Submission(_) => reason,
    };
    tracing::error!(
        kind = ?failure.kind,
        attempt,
        transient = failure.is_transient,
        "job failed terminally — marking failed with reason"
    );
    fail_job(pool, &failure.kind, &reason).await;
    ack_job(conn, processing, &raw_payload).await;
}

/// Which row a failed job belongs to.
#[derive(Debug, Clone, Copy)]
enum JobKind {
    Submission(uuid::Uuid),
    Curation(uuid::Uuid),
    /// Phase 20: the validation job's OWN `statement_validations` ROW id
    /// (failed with status 'error' + reason — finalize-own-row: the job
    /// never touches another validation's row).
    Validation(uuid::Uuid),
    /// Phase 23: the generator job's OWN `statement_generations` ROW id
    /// (failed with status 'error' + reason — the same finalize-own-row
    /// contract).
    Generation(uuid::Uuid),
}

/// A failed job attempt + its Phase 11 classification.
struct JobFailure {
    kind: JobKind,
    is_transient: bool,
    reason: String,
}

async fn run_submission_job(
    pool: &sqlx::PgPool,
    config: &Arc<WorkerConfig>,
    submission_id: uuid::Uuid,
    attempt: u32,
) -> Result<(), JudgeError> {
    tracing::info!(%submission_id, attempt, "processing submission");
    let outcome =
        runner::process_submission_with_attempt(pool, config, submission_id, attempt).await?;
    match outcome {
        JudgeOutcome {
            scored: true,
            aggregate_pct,
            duration_ms,
        } => {
            tracing::info!(
                %submission_id,
                aggregate_pct = %aggregate_pct,
                duration_ms, "scored"
            );
        }
        JudgeOutcome {
            scored: false,
            aggregate_pct,
            duration_ms,
        } => {
            tracing::warn!(
                %submission_id,
                aggregate_pct = %aggregate_pct,
                duration_ms,
                "submission failed (compile error / unsupported)"
            );
        }
    }
    Ok(())
}

async fn run_curation_check_job(
    pool: &sqlx::PgPool,
    config: &Arc<WorkerConfig>,
    request_id: uuid::Uuid,
    attempt: u32,
) -> Result<(), CheckError> {
    tracing::info!(%request_id, attempt, "processing curation auto-check");
    let outcome = check::process_curation_check(pool, config, request_id, attempt).await?;
    if outcome.passed {
        tracing::info!(
            %request_id,
            detail_len = outcome.detail.len(),
            "curation auto-check passed"
        );
    } else {
        tracing::warn!(%request_id, "curation auto-check rejected");
    }
    Ok(())
}

/// Phase 20: process an on-demand statement validation — the reference
/// solutions vs ALL subtasks, recorded on the job's OWN `statement_validations`
/// row (running → passed/failed; the error state is driven by the failure
/// paths below, so the row always reaches a terminal state).
async fn run_validation_job(
    pool: &sqlx::PgPool,
    config: &Arc<WorkerConfig>,
    statement_id: uuid::Uuid,
    row_id: uuid::Uuid,
    attempt: u32,
) -> Result<(), CheckError> {
    tracing::info!(%statement_id, %row_id, attempt, "processing statement validation");
    let outcome =
        check::process_statement_validation(pool, config, statement_id, row_id, attempt).await?;
    if outcome.passed {
        tracing::info!(%statement_id, %row_id, "validation passed");
    } else {
        tracing::warn!(%statement_id, %row_id, "validation failed");
    }
    Ok(())
}

/// Phase 23: process a test-generator run — the generator per seed in the
/// sandbox + expected outputs via the reference solutions (+ the stress
/// re-judge), recorded on the job's OWN `statement_generations` row
/// (running → completed/failed; the error state is driven by the failure
/// paths below, so the row always reaches a terminal state).
async fn run_generation_job(
    pool: &sqlx::PgPool,
    config: &Arc<WorkerConfig>,
    statement_id: uuid::Uuid,
    row_id: uuid::Uuid,
    attempt: u32,
) -> Result<(), generation::GenerationError> {
    tracing::info!(%statement_id, %row_id, attempt, "processing statement generation");
    let outcome =
        generation::process_generation(pool, config, statement_id, row_id, attempt).await?;
    if outcome.candidate_count > 0 {
        tracing::info!(
            %statement_id,
            %row_id,
            candidate_count = outcome.candidate_count,
            "generation produced candidates"
        );
    } else {
        tracing::warn!(%statement_id, %row_id, "generation produced no candidates");
    }
    Ok(())
}

/// Fail a job terminally: submissions are marked failed with the reason;
/// curation requests are rejected with the note (mirroring the Phase 6
/// auto-check-failure path: decision='rejected' + statement
/// curation_status='rejected' while pending); validation rows (Phase 20)
/// and generation rows (Phase 23) are failed with status 'error' + the
/// reason (never stuck in 'running').
async fn fail_job(pool: &sqlx::PgPool, kind: &JobKind, reason: &str) {
    match kind {
        JobKind::Submission(id) => mark_failed(pool, *id, Some(reason)).await,
        JobKind::Curation(id) => {
            if let Err(e) = db::finalize_curation_check(pool, *id, false, reason).await {
                tracing::error!(error = %e, %id, "could not reject the curation request");
            }
        }
        JobKind::Validation(row_id) => {
            // Finalize-own-row: the job fails ITS OWN row — never another
            // validation's.
            if let Err(e) = db::fail_validation_row(pool, *row_id, reason).await {
                tracing::error!(error = %e, %row_id, "could not fail the validation row");
            }
        }
        JobKind::Generation(row_id) => {
            // Finalize-own-row: the job fails ITS OWN row — never another
            // generation's.
            if let Err(e) = db::fail_generation_row(pool, *row_id, reason).await {
                tracing::error!(error = %e, %row_id, "could not fail the generation row");
            }
        }
    }
}

// ---------------------------------------------------------------------
// Redis queue mechanics
// ---------------------------------------------------------------------

/// Acknowledge a finished job: remove its exact payload bytes from the
/// processing list (LREM count=1 — byte-exact against the popped string).
/// Best effort: a failure leaves the entry behind, and the next startup
/// recovery re-handles it (a duplicate, never a loss).
async fn ack_job(
    conn: &mut redis::aio::MultiplexedConnection,
    processing: &str,
    raw_payload: &str,
) {
    if let Err(e) = ack_job_inner(conn, processing, raw_payload).await {
        tracing::warn!(
            error = %e,
            "could not ack job — the entry lingers in the processing list \
             (the next startup recovery will re-handle it)"
        );
    }
}

async fn ack_job_inner(
    conn: &mut redis::aio::MultiplexedConnection,
    processing: &str,
    raw_payload: &str,
) -> redis::RedisResult<()> {
    let _removed: usize = conn.lrem(processing, 1, raw_payload).await?;
    Ok(())
}

/// Requeue a claimed job with the next attempt number (canonical
/// serialization). LPUSH first, LREM second: a crash between the two may
/// DUPLICATE the job (both copies get processed — wasteful but safe), while
/// the reverse order could LOSE it outright.
///
/// The submission branch mirrors the startup-recovery DB reset: the
/// submission goes back to `queued` (the requeued job picks it up) and the
/// failed attempt's in-flight judge run is ended. Without it, a retry that
/// later succeeds would leave a phantom compiling/running judge run behind,
/// and a crash between requeue and retry would let the Phase 8 reaper fail a
/// submission whose job is still alive on the queue (stale `failure_reason`
/// rendered over a later score). Curation requests need no DB change: the
/// decision stays `pending` and the requeued check re-runs. Validation jobs
/// (Phase 20) need none either: the row stays `running`, and the requeued
/// job — carrying BOTH ids — finalizes ITS OWN row when it runs
/// (finalize-own-row: even if the startup reaper errored the row first, the
/// requeued job overwrites the error with the real results).
#[allow(clippy::too_many_arguments)]
async fn requeue_job(
    pool: &sqlx::PgPool,
    conn: &mut redis::aio::MultiplexedConnection,
    queue: &str,
    processing: &str,
    job: &JobPayload,
    next_attempt: u32,
    raw_payload: &str,
) {
    let next = match (
        job.submission_id,
        job.curation_request_id,
        job.validate_statement_id,
        job.validate_row_id,
        job.generate_statement_id,
        job.generate_row_id,
    ) {
        (Some(id), _, _, _, _, _) => JobPayload::submission(id, next_attempt),
        (None, Some(id), _, _, _, _) => JobPayload::curation(id, next_attempt),
        (None, None, Some(stmt), Some(row), _, _) => {
            JobPayload::validation(stmt, row, next_attempt)
        }
        (None, None, None, None, Some(stmt), Some(row)) => {
            JobPayload::generation(stmt, row, next_attempt)
        }
        // No recoverable id group (a malformed validation/generation shape —
        // one id missing — lands here too): nothing to requeue. Unreachable
        // in normal flow (dispatch() discards malformed jobs before this),
        // kept exhaustive + defensive.
        _ => return,
    };
    let serialized = next.to_payload_string();
    match conn.lpush::<_, _, ()>(queue, &serialized).await {
        Ok(()) => {}
        Err(e) => tracing::error!(
            error = %e,
            "could not requeue job — it will NOT be retried (the Phase 8 reaper \
             fails the stale row at the next worker startup)"
        ),
    }
    if let Some(submission_id) = job.submission_id {
        // Same reset the startup recovery performs (see
        // recover_processing_queue): back to 'queued' + end the failed
        // attempt's in-flight judge run.
        if let Err(e) = sqlx::query(
            "UPDATE submissions SET status = 'queued', failure_reason = NULL \
             WHERE id = $1 AND status IN ('compiling', 'running')",
        )
        .bind(submission_id)
        .execute(pool)
        .await
        {
            tracing::error!(
                error = %e, %submission_id,
                "requeue: could not reset the submission status — the Phase 8 \
                 reaper may fail it instead of it being retried"
            );
        }
        if let Err(e) = sqlx::query(
            "UPDATE judge_runs SET status = 'failed' \
             WHERE submission_id = $1 AND status IN ('compiling', 'running')",
        )
        .bind(submission_id)
        .execute(pool)
        .await
        {
            tracing::error!(error = %e, %submission_id, "requeue: could not end the stale judge run");
        }
    }
    if let Err(e) = ack_job_inner(conn, processing, raw_payload).await {
        tracing::warn!(
            error = %e,
            "could not remove the requeued job from the processing list — the \
             next startup recovery will requeue it again (duplicate, not loss)"
        );
    }
}

/// Hand a just-claimed job back to the queue UN-processed (the shutdown
/// signal raced with the claim). Same LPUSH-first ordering as
/// [`requeue_job`]; the attempt number is preserved.
async fn unclaim(
    conn: &mut redis::aio::MultiplexedConnection,
    queue: &str,
    processing: &str,
    raw_payload: &str,
) {
    match conn.lpush::<_, _, ()>(queue, raw_payload).await {
        Ok(()) => {}
        Err(e) => tracing::error!(
            error = %e,
            "could not hand a claimed job back during shutdown — it stays in \
             the processing list and the next startup recovery will requeue it"
        ),
    }
    if let Err(e) = ack_job_inner(conn, processing, raw_payload).await {
        tracing::warn!(error = %e, "could not remove the un-claimed job from the processing list");
    }
}

/// Wait for a free concurrency slot, waking early on shutdown. The job stays
/// claimed in the processing list while this waits (crash-safe — the next
/// worker's startup recovery would requeue it).
async fn wait_for_slot(
    permits: &Arc<tokio::sync::Semaphore>,
    shutdown: &mut watch::Receiver<bool>,
) -> Result<tokio::sync::OwnedSemaphorePermit, ()> {
    if is_shutdown(shutdown) {
        return Err(());
    }
    // The select's temporaries (incl. the `changed()` borrow of the
    // receiver) are dropped when it completes. `changed` resolves when the
    // flag flips (the sender only ever sends `true`) or the channel closes —
    // both mean "stop waiting".
    let acquired = tokio::select! {
        p = Arc::clone(permits).acquire_owned() => p,
        res = shutdown.changed() => {
            if res.is_err() {
                tracing::warn!("shutdown channel closed while waiting for a concurrency slot");
            }
            return Err(());
        }
    };
    match acquired {
        Ok(p) => Ok(p),
        // AcquireError only occurs on a closed semaphore — we never close
        // it; treat it as shutdown rather than spinning.
        Err(e) => {
            tracing::error!(error = %e, "semaphore acquire failed — stopping the claim loop");
            Err(())
        }
    }
}

fn is_shutdown(shutdown: &watch::Receiver<bool>) -> bool {
    *shutdown.borrow()
}

/// Spawn the SIGTERM/SIGINT listener that flips the shutdown flag.
fn spawn_signal_listener(shutdown_tx: watch::Sender<bool>) {
    tokio::spawn(async move {
        let terminate = async {
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(mut sig) => {
                    sig.recv().await;
                }
                Err(e) => {
                    tracing::warn!(error = %e, "cannot watch SIGTERM — graceful drain will not trigger");
                    std::future::pending::<()>().await;
                }
            }
        };
        let interrupt = async {
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()) {
                Ok(mut sig) => {
                    sig.recv().await;
                }
                Err(e) => {
                    tracing::warn!(error = %e, "cannot watch SIGINT");
                    std::future::pending::<()>().await;
                }
            }
        };
        tokio::select! {
            _ = terminate => {}
            _ = interrupt => {}
        }
        tracing::info!("shutdown signal received — stopping claims, draining in-flight jobs");
        let _ = shutdown_tx.send(true);
    });
}

/// The liveness heartbeat in the background (~1 s), so the compose
/// healthcheck stays green even while a long job occupies the claim loop.
fn spawn_heartbeat_task(config: Arc<WorkerConfig>, mut shutdown: watch::Receiver<bool>) {
    tokio::spawn(async move {
        loop {
            write_heartbeat(&config);
            let woke = tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(1)) => false,
                res = shutdown.changed() => {
                    if res.is_err() {
                        break; // channel closed — nothing will ever set the flag
                    }
                    true
                }
            };
            if woke && is_shutdown(&shutdown) {
                break;
            }
        }
    });
}

/// Graceful drain: wait for the in-flight jobs (each acks its own job when
/// done), bounded by [`GRACEFUL_DRAIN_TIMEOUT`]. On timeout the worker exits
/// anyway — unfinished jobs stay in the processing list and the NEXT worker
/// startup recovers them.
async fn drain_in_flight(in_flight: &mut Vec<tokio::task::JoinHandle<()>>) {
    if in_flight.is_empty() {
        return;
    }
    tracing::info!(count = in_flight.len(), "draining in-flight jobs (bounded)");
    let deadline = Instant::now() + GRACEFUL_DRAIN_TIMEOUT;
    for handle in in_flight.drain(..) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining, handle).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!(error = %e, "in-flight job task failed"),
            Err(_) => {
                tracing::warn!(
                    timeout_secs = GRACEFUL_DRAIN_TIMEOUT.as_secs(),
                    "drain timed out — exiting; the unfinished jobs remain in the \
                     processing list and will be recovered at the next worker startup"
                );
                break;
            }
        }
    }
}

// ---------------------------------------------------------------------
// Startup recovery + Phase 8 reaper
// ---------------------------------------------------------------------

/// Phase 11 startup recovery: drain the processing list
/// (`prepass:judge:processing`).
///
/// Every entry is a job a worker claimed (BLMOVE) but never acked — the
/// worker died, or this worker is starting while an older one is still alive
/// (the documented overlap window; stop-before-start avoids it, see
/// docs/DEPLOY.md §"Horizontal scaling"). For each entry:
///
/// - `attempt < JUDGE_MAX_ATTEMPTS` → requeue to the main queue with
///   attempt+1 (canonical serialization; the job TYPE is preserved —
///   Phase 20 validation jobs requeue as validation jobs carrying BOTH
///   ids). Submission rows go back to `queued` and their stale in-flight
///   judge runs are ended — which is exactly what keeps the Phase 8 reaper
///   (run right after this) from failing queue-tracked work. Curation
///   requests need no DB change: the decision stays `pending` and the
///   requeued check re-runs. Validation jobs need none either: the row
///   stays `running` — the reaper (right after this) may error it, but the
///   requeued job finalizes ITS OWN row with the real results when it runs
///   (finalize-own-row: a worker crash mid-validation no longer loses the
///   run).
/// - `attempt >= JUDGE_MAX_ATTEMPTS` → fail the submission / reject the
///   curation request / fail the validation row (status 'error' + reason)
///   with a reason naming the attempts ("exhausted N attempts").
///
/// Entries are popped (LPOP) one at a time — a crash mid-recovery leaves the
/// rest in the processing list for the next startup. Public so integration
/// tests can drive it directly.
pub async fn recover_processing_queue(
    config: &WorkerConfig,
    conn: &mut redis::aio::MultiplexedConnection,
    pool: &sqlx::PgPool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let processing = processing_key(&config.redis_queue);
    let max_attempts = config.judge_max_attempts.max(1);
    let mut requeued = 0usize;
    let mut exhausted = 0usize;
    let mut discarded = 0usize;

    loop {
        let entry: Option<String> = match conn.lpop(&processing, None).await {
            Ok(v) => v,
            Err(e) => {
                return Err(format!("redis lpop during recovery failed: {e}").into());
            }
        };
        let Some(raw) = entry else { break };

        let job: JobPayload = match serde_json::from_str(&raw) {
            Ok(j) => j,
            Err(e) => {
                tracing::warn!(error = %e, payload = %raw, "recovery: discarding malformed processing-list entry");
                discarded += 1;
                continue;
            }
        };
        let attempt = job.attempt_no();

        if attempt < max_attempts {
            let next = match (
                job.submission_id,
                job.curation_request_id,
                job.validate_statement_id,
                job.validate_row_id,
                job.generate_statement_id,
                job.generate_row_id,
            ) {
                (Some(id), _, _, _, _, _) => JobPayload::submission(id, attempt + 1),
                (None, Some(id), _, _, _, _) => JobPayload::curation(id, attempt + 1),
                (None, None, Some(stmt), Some(row), _, _) => {
                    JobPayload::validation(stmt, row, attempt + 1)
                }
                (None, None, None, None, Some(stmt), Some(row)) => {
                    JobPayload::generation(stmt, row, attempt + 1)
                }
                // No recoverable id group (a malformed validation/generation
                // shape — one id missing — lands here too): discard, same
                // stance as the dispatch matrix.
                _ => {
                    discarded += 1;
                    continue;
                }
            };
            if let Err(e) = conn
                .lpush::<_, _, ()>(&config.redis_queue, next.to_payload_string())
                .await
            {
                tracing::error!(
                    error = %e,
                    "recovery: could not requeue a processing-list entry — the job will NOT be retried"
                );
                continue;
            }
            if let Some(submission_id) = job.submission_id {
                // Back to 'queued' (the requeued job picks it up) + end the
                // stale judge run from the dead attempt.
                if let Err(e) = sqlx::query(
                    "UPDATE submissions SET status = 'queued', failure_reason = NULL \
                     WHERE id = $1 AND status IN ('compiling', 'running')",
                )
                .bind(submission_id)
                .execute(pool)
                .await
                {
                    tracing::error!(
                        error = %e, %submission_id,
                        "recovery: could not reset the submission status — the Phase 8 \
                         reaper may fail it instead of it being retried"
                    );
                }
                if let Err(e) = sqlx::query(
                    "UPDATE judge_runs SET status = 'failed' \
                     WHERE submission_id = $1 AND status IN ('compiling', 'running')",
                )
                .bind(submission_id)
                .execute(pool)
                .await
                {
                    tracing::error!(error = %e, %submission_id, "recovery: could not end the stale judge run");
                }
            }
            requeued += 1;
        } else {
            // Exhausted → fail with a reason naming the attempts.
            if let Some(submission_id) = job.submission_id {
                let reason = format!(
                    "exhausted {attempt} attempts — the judge could not complete this submission (worker recovery)"
                );
                mark_failed(pool, submission_id, Some(&reason)).await;
                tracing::warn!(%submission_id, attempt, "recovery: submission exhausted its attempts — failed");
            }
            if let Some(request_id) = job.curation_request_id {
                let reason = format!("auto-check could not complete: exhausted {attempt} attempts");
                if let Err(e) = db::finalize_curation_check(pool, request_id, false, &reason).await
                {
                    tracing::error!(error = %e, %request_id, "recovery: could not reject the exhausted curation request");
                }
                tracing::warn!(%request_id, attempt, "recovery: curation check exhausted its attempts — request rejected");
            }
            // Phase 20: the validation row fails with a reason — a lost
            // validation job never crashes the worker, never leaves the row
            // stuck in 'running'. Finalize-own-row: the job's OWN row (the
            // payload carries both ids; a half-shaped validation payload
            // was discarded above, so the row id is always present here).
            if let (Some(_stmt), Some(row_id)) = (job.validate_statement_id, job.validate_row_id) {
                let reason = format!(
                    "validation could not complete: exhausted {attempt} attempts (worker recovery)"
                );
                if let Err(e) = db::fail_validation_row(pool, row_id, &reason).await {
                    tracing::error!(error = %e, %row_id, "recovery: could not fail the exhausted validation");
                }
                tracing::warn!(%row_id, attempt, "recovery: validation exhausted its attempts — row failed with reason");
            }
            // Phase 23: the same contract for generation rows.
            if let (Some(_stmt), Some(row_id)) = (job.generate_statement_id, job.generate_row_id) {
                let reason = format!(
                    "generation could not complete: exhausted {attempt} attempts (worker recovery)"
                );
                if let Err(e) = db::fail_generation_row(pool, row_id, &reason).await {
                    tracing::error!(error = %e, %row_id, "recovery: could not fail the exhausted generation");
                }
                tracing::warn!(%row_id, attempt, "recovery: generation exhausted its attempts — row failed with reason");
            }
            exhausted += 1;
        }
    }

    if requeued + exhausted + discarded > 0 {
        tracing::info!(
            requeued,
            exhausted,
            discarded,
            "startup recovery drained the processing list"
        );
    }
    Ok(())
}

/// Mark submissions that were in flight when a previous worker died as
/// failed, with a reason. Queued jobs are left alone.
///
/// **Phase 11 reconciliation:** this reaper now only sees work the QUEUE
/// cannot account for. [`recover_processing_queue`] runs first and requeues
/// every job tracked by the processing list (their submissions are back to
/// `queued` — untouched here) or fails the exhausted ones. What remains for
/// this reaper: rows stuck in compiling/running whose payload was lost
/// outside the queue's reach — a Redis data loss/flush, a job popped by a
/// pre-Phase-11 (BRPOP) worker that died mid-run, or operator disruption.
/// The two mechanisms are complementary: no double-handling, no lost jobs.
///
/// **Phase 20:** the same reaper class covers `statement_validations` rows
/// stuck in `running` — a validation job whose payload was lost outside the
/// queue's reach fails the row with a reason (status 'error'), so the
/// author's polling UI never waits on a job that will never come.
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
            "marked stale in-flight submissions as failed (queue-unaccounted work — \
             the processing-list recovery ran first)"
        );
    }

    // Phase 20: validation rows stuck in 'running' whose job the queue
    // cannot account for (same reaper class, same reconciliation: the
    // processing-list recovery ran first). The detail shape matches the
    // API's ValidationDetail DTO (failures + reason).
    let v_reason = "worker restarted — the validation was interrupted";
    let vrows = sqlx::query(
        "UPDATE statement_validations SET status = 'error', passed = false, \
         detail = jsonb_build_object('failures', '[]'::jsonb, 'reason', $1), \
         completed_at = now() \
         WHERE status = 'running' RETURNING id",
    )
    .bind(v_reason)
    .fetch_all(pool)
    .await?;

    if !vrows.is_empty() {
        tracing::warn!(
            count = vrows.len(),
            "marked stale in-flight validations as failed (queue-unaccounted work — \
             the processing-list recovery ran first)"
        );
    }

    // Phase 23: the same reaper class covers `statement_generations` rows
    // stuck in `running` — a generator job whose payload was lost outside
    // the queue's reach fails the row with a reason (status 'error'), so
    // the author's polling UI never waits on a job that will never come.
    // The detail shape matches the API's GenerationDetail DTO ({reason}).
    let g_reason = "worker restarted — the generation was interrupted";
    let grows = sqlx::query(
        "UPDATE statement_generations SET status = 'error', \
         detail = jsonb_build_object('reason', $1), \
         completed_at = now() \
         WHERE status = 'running' RETURNING id",
    )
    .bind(g_reason)
    .fetch_all(pool)
    .await?;

    if !grows.is_empty() {
        tracing::warn!(
            count = grows.len(),
            "marked stale in-flight generations as failed (queue-unaccounted work — \
             the processing-list recovery ran first)"
        );
    }
    Ok(())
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

/// Mark a submission (and its in-flight judge runs) failed. When a reason
/// is given it is stored on the submission (`failure_reason`) so the user
/// sees WHY the run failed — e.g. the Phase 9 staging disk watchdog kill or
/// the Phase 11 exhausted-attempts reason.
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
