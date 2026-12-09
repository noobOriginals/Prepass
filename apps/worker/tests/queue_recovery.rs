//! Phase 11 acceptance tests: the processing-list queue — killed-worker
//! recovery, retry exhaustion, concurrency without cross-talk, and the
//! exhausted-curation-check path.
//!
//! Gating (mirrors the existing suites, tests/common/mod.rs):
//!   - the Docker-heavy tests (1: killed-worker recovery, 3: concurrency)
//!     need `PREPASS_RUN_DOCKER_TESTS=1` + a daemon + `make test-judging`;
//!   - the retry tests (2: retries fail-with-reason, 5: curation exhausted)
//!     drive a fake docker shim and need only Postgres + Redis — they run in
//!     `make test` too (and skip with a message when either is missing);
//!   - all of them need a reachable Redis (unique test queue keys — never
//!     the shared dev queue) and a throwaway Postgres.
//!
//! Tests 2 and 5 drive the REAL queue loop in-process
//! (`queue::run_queue_with_shutdown` — the same entry the binary uses, with
//! a test-controlled shutdown flag instead of a real signal). Tests 1 and 3
//! spawn the REAL worker binary (`CARGO_BIN_EXE_prepass-worker`).

mod common;

use std::path::PathBuf;

use common::{
    failing_docker_shim, runtime_available, sandbox_available, seed_submission, storage_tmpdir,
    unique_queue_key, SubtaskSpec, TestDb,
};
use prepass_worker::config::WorkerConfig;
use redis::AsyncCommands;
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn base_config(
    redis_url: String,
    redis_queue: String,
    storage_dir: &std::path::Path,
) -> WorkerConfig {
    WorkerConfig {
        database_url: String::new(),
        redis_url,
        redis_queue,
        harness_memory_max_mb: 2048,
        storage_dir: storage_dir.to_string_lossy().to_string(),
        compile_time_limit_ms: 60_000,
        image_python: "python:3.12-alpine".into(),
        image_cpp: "gcc:14".into(),
        image_java: "eclipse-temurin:21-jdk-alpine".into(),
        image_rust: "rust:1-alpine".into(),
        image_go: "golang:1.25-alpine".into(),
        docker_bin: "docker".into(),
        staging_dir: std::env::temp_dir()
            .join(format!(
                "prepass-test-staging-{}",
                uuid::Uuid::new_v4().simple()
            ))
            .to_string_lossy()
            .to_string(),
        staging_host_dir: None,
        staging_volume: None,
        heartbeat_file: std::env::temp_dir()
            .join(format!(
                "prepass-test-heartbeat-{}",
                uuid::Uuid::new_v4().simple()
            ))
            .to_string_lossy()
            .to_string(),
        evaluator_time_limit_ms: 15_000,
        generator_time_limit_ms: 10_000,
        sandbox_runtime: common::runtime_for_tests(),
        disk_max_mb: 256,
        worker_concurrency: 1,
        judge_max_attempts: 3,
        kill_grace_ms: 1000,
    }
}

async fn submission_status(pool: &sqlx::PgPool, id: Uuid) -> Option<String> {
    sqlx::query_scalar::<_, String>("SELECT status::text FROM submissions WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .expect("fetch status")
}

async fn submission_failure_reason(pool: &sqlx::PgPool, id: Uuid) -> Option<String> {
    // Option<String> scalar: the column is NULLABLE (fetch_optional alone
    // would fail decoding a present row with a NULL value).
    sqlx::query_scalar::<_, Option<String>>("SELECT failure_reason FROM submissions WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .expect("fetch failure reason")
        .flatten()
}

async fn judge_run_statuses(pool: &sqlx::PgPool, submission_id: Uuid) -> Vec<String> {
    sqlx::query_scalar::<_, String>(
        "SELECT status::text FROM judge_runs WHERE submission_id = $1 ORDER BY created_at",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
    .expect("fetch judge runs")
}

/// Spawn the real worker binary against the throwaway DB + a unique queue.
fn spawn_worker(
    db: &TestDb,
    redis_url: &str,
    redis_queue: &str,
    storage_dir: &std::path::Path,
    extra_env: &[(&str, &str)],
) -> std::process::Child {
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_prepass-worker"));
    cmd.env("DATABASE_URL", db.url())
        .env("REDIS_URL", redis_url)
        .env("REDIS_QUEUE", redis_queue)
        .env("STORAGE_DIR", storage_dir)
        .env("STAGING_DIR", storage_dir.join("staging"))
        .env(
            "WORKER_HEARTBEAT_FILE",
            std::env::temp_dir().join(format!("prepass-test-hb-{}", uuid::Uuid::new_v4().simple())),
        )
        .env("RUST_LOG", "warn")
        .env("SANDBOX_RUNTIME", common::runtime_for_tests())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.spawn().expect("spawn prepass-worker")
}

fn stdin_spec(weight: f64, expected: &str, time_limit_ms: i32, time_target_ms: i32) -> SubtaskSpec {
    SubtaskSpec {
        is_example: false,
        weight,
        io_mode: None,
        // The subtasks_input_chk constraint requires a non-null input (the
        // program just ignores it here).
        input_text: Some(String::new()),
        input_files: None,
        expected_output: Some(expected.to_string()),
        expected_files: None,
        time_target_ms,
        time_limit_ms,
        memory_limit_mb: 512,
        comparison: "exact",
        tolerance: None,
        evaluator_source: None,
    }
}

// ---------------------------------------------------------------------------
// Test 1 — killed-worker recovery (needs real Docker)
// ---------------------------------------------------------------------------

/// A worker SIGKILLed mid-job must leave the job in the processing list; a
/// fresh worker's startup recovery requeues it (attempt+1) and it completes
/// with NO manual re-enqueue. The dead attempt's stale judge run is ended;
/// the submission is NOT failed by the Phase 8 reaper (reconciliation).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn killed_worker_job_is_recovered_and_scored() {
    if !sandbox_available() || !runtime_available() {
        eprintln!("skipping killed_worker_job_is_recovered_and_scored (no docker tests / runtime missing)");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping killed_worker_job_is_recovered_and_scored (no DATABASE_URL)");
        return;
    };
    let Some(mut redis_conn) = common::test_redis().await else {
        eprintln!("skipping killed_worker_job_is_recovered_and_scored (no reachable REDIS_URL)");
        db.cleanup().await;
        return;
    };

    let storage = storage_tmpdir();
    // ~3 s run — long enough to SIGKILL the worker mid-job deterministically.
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "import time\ntime.sleep(3)\n",
        &[stdin_spec(1.0, "", 10_000, 1_000)],
    )
    .await;

    let queue = unique_queue_key("killrec");
    let redis_url = std::env::var("REDIS_URL").unwrap();
    let processing = prepass_worker::queue::processing_key(&queue);

    // Worker #1 claims the job …
    let mut w1 = spawn_worker(&db, &redis_url, &queue, &storage, &[]);
    let _: () = redis_conn
        .lpush(
            &queue,
            format!(r#"{{"submission_id":"{}"}}"#, seeded.submission_id),
        )
        .await
        .unwrap();

    // … and is SIGKILLed once the job is claimed AND in flight (status
    // running/compiling ⇒ the judge run exists and the container is up).
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let processing_len: i64 = redis_conn.llen(&processing).await.unwrap_or(-1);
        let status = submission_status(&db.pool, seeded.submission_id)
            .await
            .unwrap_or_default();
        if processing_len > 0 && (status == "compiling" || status == "running") {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "worker #1 never claimed/started the job"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    // SIGKILL — no graceful drain, no ack: the job MUST still be claimed.
    w1.kill().expect("kill worker #1");
    let _ = w1.wait();
    let processing_len: i64 = redis_conn.llen(&processing).await.unwrap();
    assert_eq!(
        processing_len, 1,
        "the killed worker's job must still sit in the processing list"
    );
    // The submission is mid-flight, NOT terminal — the Phase 8 reaper alone
    // would have failed it; the recovery must requeue it instead.
    let status = submission_status(&db.pool, seeded.submission_id)
        .await
        .unwrap();
    assert!(
        status == "compiling" || status == "running",
        "the submission must be in flight when the worker is killed, got {status}"
    );

    // Worker #2 (fresh startup) recovers the orphan — no manual re-enqueue.
    let mut w2 = spawn_worker(&db, &redis_url, &queue, &storage, &[]);

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    let final_status;
    loop {
        let s = submission_status(&db.pool, seeded.submission_id)
            .await
            .unwrap_or_default();
        if s == "scored" || s == "failed" {
            final_status = s;
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the recovered job never reached a terminal state"
        );
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    // The DB flips to 'scored' BEFORE the worker's LREM ack lands — give
    // the ack a bounded moment to complete before stopping worker #2
    // (killing it in between would leave the entry in the processing list,
    // which the NEXT startup would then recover — correct, but not what
    // this test asserts).
    let ack_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let processing_len: i64 = redis_conn.llen(&processing).await.unwrap_or(-1);
        if processing_len == 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < ack_deadline,
            "worker #2 never acked the recovered job"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    w2.kill().ok();
    let _ = w2.wait();

    assert_eq!(
        final_status, "scored",
        "the recovered job must complete (requeued with attempt+1), got {final_status}"
    );
    let reason = submission_failure_reason(&db.pool, seeded.submission_id).await;
    assert!(
        reason.is_none(),
        "a recovered job must not carry a failure reason, got {reason:?}"
    );
    // Judge runs: the dead attempt's (ended as failed by the recovery) + the
    // recovered one (scored, LAST). This is the proof the recovery path ran —
    // and that the Phase 8 reaper did NOT fail the submission itself (that
    // would leave it 'failed' with a reason — asserted above). Reviewer-
    // hardened from a strict 2-run pair equality: under parallel-suite load a
    // transient infra hiccup can add a retried run in between, which made the
    // strict form flaky. The dangling-run hygiene itself is pinned by
    // reviewer_transient_retry_leaves_no_stale_judge_runs.
    let runs = judge_run_statuses(&db.pool, seeded.submission_id).await;
    assert_eq!(
        runs.last().map(String::as_str),
        Some("scored"),
        "the recovered run must be the last one, got {runs:?}"
    );
    assert!(
        runs.iter().any(|r| r == "failed"),
        "the dead attempt's run must be ended (failed), got {runs:?}"
    );
    // The processing list is drained (worker #2 acked the recovered job).
    let processing_len: i64 = redis_conn.llen(&processing).await.unwrap();
    assert_eq!(processing_len, 0, "the processing list must end empty");

    let _ = redis_conn.del::<_, ()>(&queue).await;
    db.cleanup().await;
    let _ = std::fs::remove_dir_all(&storage);
}

// ---------------------------------------------------------------------------
// Test 2 — repeated transient failures fail-with-reason (no Docker needed)
// ---------------------------------------------------------------------------

/// A docker shim that passes the startup probes but fails every `run` → the
/// job is transient-failed, requeued (attempt+1) until JUDGE_MAX_ATTEMPTS,
/// then the submission is `failed` with a reason NAMING the attempts. The
/// processing list ends empty.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_transient_failures_end_in_failed_with_reason() {
    let Some(db) = TestDb::new().await else {
        eprintln!(
            "skipping repeated_transient_failures_end_in_failed_with_reason (no DATABASE_URL)"
        );
        return;
    };
    let Some(mut redis_conn) = common::test_redis().await else {
        eprintln!("skipping repeated_transient_failures_end_in_failed_with_reason (no reachable REDIS_URL)");
        db.cleanup().await;
        return;
    };

    let storage = storage_tmpdir();
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('hello')\n",
        &[stdin_spec(1.0, "hello", 5_000, 1_000)],
    )
    .await;

    let shim = failing_docker_shim();
    let queue = unique_queue_key("retry");
    let mut config = base_config(std::env::var("REDIS_URL").unwrap(), queue.clone(), &storage);
    config.docker_bin = shim.to_string_lossy().to_string();
    config.judge_max_attempts = 2; // fast: fail after exactly 2 attempts
    let config = std::sync::Arc::new(config);

    let processing = prepass_worker::queue::processing_key(&queue);

    // Enqueue BEFORE the loop starts (the startup recovery must not touch it).
    let _: () = redis_conn
        .lpush(
            &queue,
            format!(r#"{{"submission_id":"{}"}}"#, seeded.submission_id),
        )
        .await
        .unwrap();

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let loop_db = db.pool.clone();
    let loop_config = config.clone();
    let handle = tokio::spawn(async move {
        prepass_worker::queue::run_queue_with_shutdown(loop_config, loop_db, shutdown_rx)
            .await
            .expect("queue loop must not fail")
    });

    // Wait for the terminal state (2 fast attempts — seconds, not minutes).
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    let status;
    loop {
        let s = submission_status(&db.pool, seeded.submission_id)
            .await
            .unwrap_or_default();
        if s == "failed" || s == "scored" {
            status = s;
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the retries never reached a terminal state (status: {s})"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    shutdown_tx.send(true).unwrap();
    let _ = handle.await;

    assert_eq!(status, "failed", "the submission must end failed");
    let reason = submission_failure_reason(&db.pool, seeded.submission_id)
        .await
        .unwrap_or_default();
    assert!(
        reason.contains("exhausted 2 attempts"),
        "the reason must name the attempts: {reason:?}"
    );
    assert!(
        reason.to_lowercase().contains("docker"),
        "the reason should carry the underlying error: {reason:?}"
    );
    // The processing list must end empty (every attempt acked/removed).
    let processing_len: i64 = redis_conn.llen(&processing).await.unwrap();
    assert_eq!(processing_len, 0, "the processing list must end empty");
    let queue_len: i64 = redis_conn.llen(&queue).await.unwrap();
    assert_eq!(queue_len, 0, "the queue must end empty");

    let _ = redis_conn.del::<_, ()>(&queue).await;
    let _ = redis_conn.del::<_, ()>(&processing).await;
    db.cleanup().await;
    let _ = std::fs::remove_dir_all(&storage);
    let _ = std::fs::remove_dir_all(shim.parent().unwrap());
}

// ---------------------------------------------------------------------------
// Test 3 — concurrency without cross-talk (needs real Docker)
// ---------------------------------------------------------------------------

/// WORKER_CONCURRENCY=3 processes three distinct submissions in parallel:
/// every result pairs to the RIGHT submission (different expected outputs —
/// a mispairing scores 0) and the wall time proves real parallelism (< 75%
/// of the summed judge-run durations, which would be ~100% serial).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_jobs_run_in_parallel_without_cross_talk() {
    if !sandbox_available() || !runtime_available() {
        eprintln!("skipping concurrent_jobs_run_in_parallel_without_cross_talk (no docker tests / runtime missing)");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping concurrent_jobs_run_in_parallel_without_cross_talk (no DATABASE_URL)");
        return;
    };
    let Some(mut redis_conn) = common::test_redis().await else {
        eprintln!(
            "skipping concurrent_jobs_run_in_parallel_without_cross_talk (no reachable REDIS_URL)"
        );
        db.cleanup().await;
        return;
    };

    let storage = storage_tmpdir();
    // Each program sleeps ~2 s then prints its OWN marker — with distinct
    // expected outputs, a crossed wire scores 0. time_target 3 s keeps the
    // score at 100 despite the sleep (curve: ≤ target → 1.0); the 2 s sleep
    // makes the parallelism signal strong (serial ≈ 3×2.4 s of judge-run
    // time vs ≈ 2.5–3.5 s wall in parallel).
    let mut ids = Vec::new();
    for marker in ["A", "B", "C"] {
        let source = format!("import time\ntime.sleep(2.0)\nprint('{marker}')\n");
        let seeded = seed_submission(
            &db.pool,
            &storage,
            "python",
            "stdin",
            &source,
            &[stdin_spec(1.0, marker, 8_000, 3_000)],
        )
        .await;
        ids.push(seeded.submission_id);
    }

    let queue = unique_queue_key("conc");
    let processing = prepass_worker::queue::processing_key(&queue);
    let redis_url = std::env::var("REDIS_URL").unwrap();

    let mut worker = spawn_worker(
        &db,
        &redis_url,
        &queue,
        &storage,
        &[("WORKER_CONCURRENCY", "3")],
    );

    let started = tokio::time::Instant::now();
    for id in &ids {
        let _: () = redis_conn
            .lpush(&queue, format!(r#"{{"submission_id":"{id}"}}"#))
            .await
            .unwrap();
    }

    // Wait for all three to finish.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(90);
    loop {
        let mut all_done = true;
        for id in &ids {
            let s = submission_status(&db.pool, *id).await.unwrap_or_default();
            if s != "scored" && s != "failed" {
                all_done = false;
            }
        }
        if all_done {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the concurrent jobs never all finished"
        );
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let wall = started.elapsed();
    worker.kill().ok();
    let _ = worker.wait();

    // 1. Every result pairs to the RIGHT submission (all scored 100).
    for (marker, id) in ["A", "B", "C"].into_iter().zip(ids.iter()) {
        let aggregate: Option<f64> = sqlx::query_scalar(
            "SELECT aggregate_score FROM judge_runs WHERE submission_id = $1 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(id)
        .fetch_optional(&db.pool)
        .await
        .unwrap();
        let verdicts: Vec<String> = sqlx::query_scalar(
            "SELECT r.verdict::text FROM subtask_results r \
             JOIN judge_runs jr ON jr.id = r.judge_run_id \
             WHERE jr.submission_id = $1 ORDER BY jr.created_at DESC LIMIT 1",
        )
        .bind(id)
        .fetch_all(&db.pool)
        .await
        .unwrap();
        assert_eq!(
            aggregate,
            Some(100.0),
            "submission for marker {marker} must score 100 (mispairing → wrong output → 0)"
        );
        assert_eq!(
            verdicts,
            vec!["correct".to_string()],
            "submission for marker {marker} must be correct"
        );
    }

    // 2. Real parallelism: three ~2 s jobs + container overhead serially sum
    //    to ≳ 7 s of judge-run time; in parallel the wall must be well under
    //    that. (Serial execution would be ≈ 100% of the sum.)
    let sum_durations_ms: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(duration_ms), 0)::bigint FROM judge_runs WHERE submission_id = ANY($1)",
    )
    .bind(&ids[..])
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(
        sum_durations_ms > 3_000,
        "sanity: the judge runs must carry real duration, got {sum_durations_ms} ms"
    );
    let wall_ms = wall.as_millis() as i64;
    assert!(
        (wall_ms as f64) < 0.75 * (sum_durations_ms as f64),
        "jobs must run in parallel: wall {wall_ms} ms vs summed durations {sum_durations_ms} ms"
    );

    let _ = redis_conn.del::<_, ()>(&queue).await;
    // Kill-race cleanup: the worker is killed right after the last job's DB
    // commit — if the kill lands before that job's LREM ack, the entry is
    // still in the processing list. Delete it so the dev Redis never
    // accumulates orphans (same cleanup as the other tests here).
    let _ = redis_conn.del::<_, ()>(&processing).await;
    db.cleanup().await;
    let _ = std::fs::remove_dir_all(&storage);
}

// ---------------------------------------------------------------------------
// Test 5 — exhausted curation check is rejected with the reason (no Docker)
// ---------------------------------------------------------------------------

/// A curation auto-check whose sandbox keeps failing transiently must, after
/// JUDGE_MAX_ATTEMPTS, reject the request with an "auto-check could not
/// complete" note (mirroring the Phase 6 auto-check-failure path: statement
/// curation_status flips to 'rejected' while pending). The processing list
/// ends empty.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exhausted_curation_check_is_rejected_with_reason() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping exhausted_curation_check_is_rejected_with_reason (no DATABASE_URL)");
        return;
    };
    let Some(mut redis_conn) = common::test_redis().await else {
        eprintln!(
            "skipping exhausted_curation_check_is_rejected_with_reason (no reachable REDIS_URL)"
        );
        db.cleanup().await;
        return;
    };

    // Seed: user + published user-uploaded statement (curation pending) with
    // one reference solution + a pending curation request.
    let user_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, handle, role) VALUES ($1, 'hash', $2, 'user') RETURNING id",
    )
    .bind(format!("{}@test.local", uuid::Uuid::new_v4().simple()))
    .bind(format!("t{}", &uuid::Uuid::new_v4().simple().to_string()[..12]))
    .fetch_one(&db.pool)
    .await
    .expect("insert user");
    let statement_id: Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, category, status, \
         author_id, curation_status, reference_solutions) \
         VALUES ($1, 'Test', 'test', 'python', 'stdin', 'user_uploaded', 'published', $2, \
         'pending', $3) RETURNING id",
    )
    .bind(format!(
        "curation-exhausted-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    ))
    .bind(user_id)
    .bind(serde_json::json!([
        { "language": "python", "source": "print('ok')\n" }
    ]))
    .fetch_one(&db.pool)
    .await
    .expect("insert statement");
    // One example + one hidden subtask (the auto-check runs ALL subtasks).
    for (i, (is_example, expected)) in [(true, "ok"), (false, "ok")].into_iter().enumerate() {
        sqlx::query(
            "INSERT INTO subtasks (statement_id, position, weight, is_example, hidden, \
             input_text, expected_output, time_target_ms, time_limit_ms, memory_limit_mb, comparison) \
             VALUES ($1, $2, 1.0, $3, $4, '', $5, 1000, 5000, 512, 'exact')",
        )
        .bind(statement_id)
        .bind(i as i32)
        .bind(is_example)
        .bind(!is_example)
        .bind(expected)
        .execute(&db.pool)
        .await
        .expect("insert subtask");
    }
    let request_id: Uuid = sqlx::query_scalar(
        "INSERT INTO curation_requests (statement_id, submitter_id, decision) \
         VALUES ($1, $2, 'pending') RETURNING id",
    )
    .bind(statement_id)
    .bind(user_id)
    .fetch_one(&db.pool)
    .await
    .expect("insert curation request");

    let storage = storage_tmpdir();
    let shim = failing_docker_shim();
    let queue = unique_queue_key("curlexh");
    let mut config = base_config(std::env::var("REDIS_URL").unwrap(), queue.clone(), &storage);
    config.docker_bin = shim.to_string_lossy().to_string();
    config.judge_max_attempts = 2;
    let config = std::sync::Arc::new(config);

    let processing = prepass_worker::queue::processing_key(&queue);
    let _: () = redis_conn
        .lpush(
            &queue,
            format!(r#"{{"curation_request_id":"{request_id}"}}"#),
        )
        .await
        .unwrap();

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let loop_db = db.pool.clone();
    let loop_config = config.clone();
    let handle = tokio::spawn(async move {
        prepass_worker::queue::run_queue_with_shutdown(loop_config, loop_db, shutdown_rx)
            .await
            .expect("queue loop must not fail")
    });

    // Wait for the request to be decided.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    let decision;
    loop {
        let d = sqlx::query_scalar::<_, String>(
            "SELECT decision::text FROM curation_requests WHERE id = $1",
        )
        .bind(request_id)
        .fetch_one(&db.pool)
        .await
        .unwrap_or_default();
        if d != "pending" {
            decision = d;
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the exhausted curation check never reached a decision"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    shutdown_tx.send(true).unwrap();
    let _ = handle.await;

    assert_eq!(decision, "rejected");
    let note: String = sqlx::query_scalar("SELECT note FROM curation_requests WHERE id = $1")
        .bind(request_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(
        note.contains("auto-check could not complete"),
        "the note must say the check could not complete: {note:?}"
    );
    assert!(
        note.contains("exhausted 2 attempts"),
        "the note must name the attempts: {note:?}"
    );
    // Phase 6 auto-check-failure parity: the statement flips back to
    // 'rejected' while pending.
    let curation_status: String =
        sqlx::query_scalar("SELECT curation_status::text FROM statements WHERE id = $1")
            .bind(statement_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(curation_status, "rejected");
    let passed: bool =
        sqlx::query_scalar("SELECT reference_solution_passed FROM curation_requests WHERE id = $1")
            .bind(request_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert!(!passed);

    let processing_len: i64 = redis_conn.llen(&processing).await.unwrap();
    assert_eq!(processing_len, 0, "the processing list must end empty");

    let _ = redis_conn.del::<_, ()>(&queue).await;
    let _ = redis_conn.del::<_, ()>(&processing).await;
    db.cleanup().await;
    let _ = std::fs::remove_dir_all(&storage);
    let _ = std::fs::remove_dir_all(shim.parent().unwrap());
}

// ---------------------------------------------------------------------------
// Reviewer-added tests (Phase 11 review) — kept in-tree as part of the
// deliverable. Two of them pin contracts the implementation VIOLATED at
// review time; they failed on the review tree on purpose and went green when
// the fixes landed (both fixes are in — historical note, Phase 12):
//
//   * reviewer_queue_claims_jobs_in_arrival_order — the queue must stay FIFO
//     (the API LPUSHes to the head; the pre-Phase-11 BRPOP-from-tail consumer
//     made that FIFO; apps/api/src/queue.rs still documents it). The first
//     implementation's BLMOVE … LEFT claim popped from the HEAD, making the
//     queue LIFO — fixed by claiming from the tail (Direction::Right).
//   * reviewer_transient_retry_leaves_no_stale_judge_runs — a requeued job
//     must not leave the failed attempt's judge run stuck in
//     compiling/running forever (and must not leave the submission looking
//     in-flight, which lets the Phase 8 reaper fail a queue-tracked job).
//     Fixed: both requeue paths reset the submission + end the stale run.
// ---------------------------------------------------------------------------

/// Seed a curation request (user + published user-uploaded statement + pending
/// request). No subtasks — the recovery tests never run the check itself.
async fn seed_curation_request(pool: &sqlx::PgPool) -> (Uuid, Uuid) {
    let user_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, handle, role) VALUES ($1, 'hash', $2, 'user') RETURNING id",
    )
    .bind(format!("{}@test.local", uuid::Uuid::new_v4().simple()))
    .bind(format!("t{}", &uuid::Uuid::new_v4().simple().to_string()[..12]))
    .fetch_one(pool)
    .await
    .expect("insert user");
    let statement_id: Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, category, status, \
         author_id, curation_status) \
         VALUES ($1, 'Test', 'test', 'python', 'stdin', 'user_uploaded', 'published', $2, 'pending') \
         RETURNING id",
    )
    .bind(format!(
        "rev-curation-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    ))
    .bind(user_id)
    .fetch_one(pool)
    .await
    .expect("insert statement");
    let request_id: Uuid = sqlx::query_scalar(
        "INSERT INTO curation_requests (statement_id, submitter_id, decision) \
         VALUES ($1, $2, 'pending') RETURNING id",
    )
    .bind(statement_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
    .expect("insert curation request");
    (statement_id, request_id)
}

/// Insert a fake in-flight judge run (the row a worker leaves behind when it
/// dies mid-job). Returns the run id.
async fn seed_inflight_judge_run(pool: &sqlx::PgPool, submission_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO judge_runs (submission_id, status) VALUES ($1, 'running') RETURNING id",
    )
    .bind(submission_id)
    .fetch_one(pool)
    .await
    .expect("insert judge run")
}

/// Reviewer test — startup recovery, exhausted branch + reaper reconciliation.
///
/// A processing-list entry at `attempt == JUDGE_MAX_ATTEMPTS` must fail the
/// submission with a reason NAMING the attempts (never requeue); an entry
/// below the bound must requeue (attempt+1, canonical bytes), flip the
/// submission back to `queued` and end its stale judge run — and the Phase 8
/// reaper, run right after, must leave both alone (no double-handling).
/// No Docker needed — runs in `make test`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reviewer_recovery_exhausted_and_requeued_entries_reconcile() {
    let Some(db) = TestDb::new().await else {
        eprintln!(
            "skipping reviewer_recovery_exhausted_and_requeued_entries_reconcile (no DATABASE_URL)"
        );
        return;
    };
    let Some(mut redis_conn) = common::test_redis().await else {
        eprintln!("skipping reviewer_recovery_exhausted_and_requeued_entries_reconcile (no reachable REDIS_URL)");
        db.cleanup().await;
        return;
    };

    let storage = storage_tmpdir();
    let sub_requeued = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('hello')\n",
        &[stdin_spec(1.0, "hello", 5_000, 1_000)],
    )
    .await;
    let sub_exhausted = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('hello')\n",
        &[stdin_spec(1.0, "hello", 5_000, 1_000)],
    )
    .await;
    // The dead worker's in-flight rows for both submissions.
    let run_requeued = seed_inflight_judge_run(&db.pool, sub_requeued.submission_id).await;
    let run_exhausted = seed_inflight_judge_run(&db.pool, sub_exhausted.submission_id).await;

    let queue = unique_queue_key("revrec");
    let processing = prepass_worker::queue::processing_key(&queue);
    let mut config = base_config(std::env::var("REDIS_URL").unwrap(), queue.clone(), &storage);
    config.judge_max_attempts = 3;

    // Entry A: attempt 2 < 3 → must requeue with attempt 3.
    let _: () = redis_conn
        .rpush(
            &processing,
            format!(
                r#"{{"submission_id":"{}","attempt":2}}"#,
                sub_requeued.submission_id
            ),
        )
        .await
        .unwrap();
    // Entry B: attempt 3 == max → must fail with a reason naming the attempts.
    let _: () = redis_conn
        .rpush(
            &processing,
            format!(
                r#"{{"submission_id":"{}","attempt":3}}"#,
                sub_exhausted.submission_id
            ),
        )
        .await
        .unwrap();

    prepass_worker::queue::recover_processing_queue(&config, &mut redis_conn, &db.pool)
        .await
        .expect("recovery must not fail");

    // A: requeued with attempt 3 (canonical serialization), submission back to
    // 'queued' with no failure reason, stale judge run ended.
    let queued_entries: Vec<String> = redis_conn.lrange(&queue, 0, -1).await.unwrap();
    assert_eq!(
        queued_entries,
        vec![format!(
            r#"{{"submission_id":"{}","attempt":3}}"#,
            sub_requeued.submission_id
        )],
        "the sub-max entry must be requeued exactly once, canonical bytes"
    );
    assert_eq!(
        submission_status(&db.pool, sub_requeued.submission_id)
            .await
            .as_deref(),
        Some("queued"),
        "a requeued submission must be back to 'queued' (the reaper must not see it)"
    );
    assert!(
        submission_failure_reason(&db.pool, sub_requeued.submission_id)
            .await
            .is_none()
    );
    let run_status: String =
        sqlx::query_scalar("SELECT status::text FROM judge_runs WHERE id = $1")
            .bind(run_requeued)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(
        run_status, "failed",
        "the dead attempt's judge run must be ended, got {run_status}"
    );

    // B: exhausted → failed with a reason naming the attempts; NOT requeued;
    // its stale judge run ended too.
    assert_eq!(
        submission_status(&db.pool, sub_exhausted.submission_id)
            .await
            .as_deref(),
        Some("failed")
    );
    let reason = submission_failure_reason(&db.pool, sub_exhausted.submission_id)
        .await
        .unwrap_or_default();
    assert!(
        reason.contains("exhausted 3 attempts"),
        "the exhausted reason must name the attempts: {reason:?}"
    );
    let run_status: String =
        sqlx::query_scalar("SELECT status::text FROM judge_runs WHERE id = $1")
            .bind(run_exhausted)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(run_status, "failed");

    // The processing list is drained; nothing else on the main queue.
    let processing_len: i64 = redis_conn.llen(&processing).await.unwrap();
    assert_eq!(processing_len, 0, "recovery must drain the processing list");
    let queue_len: i64 = redis_conn.llen(&queue).await.unwrap();
    assert_eq!(queue_len, 1, "only the sub-max entry is requeued");

    // Reaper reconciliation: running it right after recovery must leave both
    // submissions exactly as recovery left them (no double-handling).
    prepass_worker::queue::fail_stale_in_flight(&db.pool)
        .await
        .expect("reaper must not fail");
    assert_eq!(
        submission_status(&db.pool, sub_requeued.submission_id)
            .await
            .as_deref(),
        Some("queued"),
        "the reaper must not touch the requeued ('queued') submission"
    );
    assert_eq!(
        submission_failure_reason(&db.pool, sub_exhausted.submission_id)
            .await
            .as_deref(),
        Some(reason.as_str()),
        "the reaper must not overwrite the recovery's exhausted reason"
    );

    let _ = redis_conn.del::<_, ()>(&queue).await;
    let _ = redis_conn.del::<_, ()>(&processing).await;
    db.cleanup().await;
    let _ = std::fs::remove_dir_all(&storage);
}

/// Reviewer test — startup recovery, curation branch.
///
/// A processing-list curation entry below the attempt bound is requeued with
/// attempt+1 (canonical bytes) and the request/statement stay `pending` —
/// no DB mutation, the requeued check simply re-runs. No Docker needed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reviewer_recovery_requeues_curation_entry_untouched() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping reviewer_recovery_requeues_curation_entry_untouched (no DATABASE_URL)");
        return;
    };
    let Some(mut redis_conn) = common::test_redis().await else {
        eprintln!(
            "skipping reviewer_recovery_requeues_curation_entry_untouched (no reachable REDIS_URL)"
        );
        db.cleanup().await;
        return;
    };

    let (_statement_id, request_id) = seed_curation_request(&db.pool).await;
    let queue = unique_queue_key("revcur");
    let processing = prepass_worker::queue::processing_key(&queue);
    let config = base_config(
        std::env::var("REDIS_URL").unwrap(),
        queue.clone(),
        &storage_tmpdir(),
    );

    let _: () = redis_conn
        .rpush(
            &processing,
            format!(r#"{{"curation_request_id":"{request_id}","attempt":1}}"#),
        )
        .await
        .unwrap();

    prepass_worker::queue::recover_processing_queue(&config, &mut redis_conn, &db.pool)
        .await
        .expect("recovery must not fail");

    let queued_entries: Vec<String> = redis_conn.lrange(&queue, 0, -1).await.unwrap();
    assert_eq!(
        queued_entries,
        vec![format!(
            r#"{{"curation_request_id":"{request_id}","attempt":2}}"#
        )],
        "the curation entry must be requeued with attempt+1, canonical bytes"
    );
    let decision: String =
        sqlx::query_scalar("SELECT decision::text FROM curation_requests WHERE id = $1")
            .bind(request_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(
        decision, "pending",
        "a requeued curation check must leave the request pending"
    );
    let processing_len: i64 = redis_conn.llen(&processing).await.unwrap();
    assert_eq!(processing_len, 0);

    let _ = redis_conn.del::<_, ()>(&queue).await;
    let _ = redis_conn.del::<_, ()>(&processing).await;
    db.cleanup().await;
}

/// A docker shim whose FIRST `run` fails transiently and every later command
/// (run/wait/inspect/rm/…) is delegated to the real docker binary. The
/// write-then-rename de-flake pattern, like `failing_docker_shim`.
fn stateful_failing_shim(real_docker: &std::path::Path) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "prepass-test-shim-stateful-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).expect("create shim dir");
    let counter = dir.join("run-count");
    let script = dir.join("docker");
    let content = format!(
        r#"#!/bin/sh
cmd="$1"
if [ "$cmd" = "run" ]; then
  n=$(cat "{counter}" 2>/dev/null || echo 0)
  n=$((n+1))
  echo "$n" > "{counter}"
  if [ "$n" -lt 2 ]; then
    echo "docker: Error response from daemon: transient sandbox failure (prepass test shim)" >&2
    exit 125
  fi
fi
exec "{real_docker}" "$@"
"#,
        counter = counter.display(),
        real_docker = real_docker.display()
    );
    let tmp = dir.join(format!("docker.tmp.{}", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, content).expect("write shim");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::rename(&tmp, &script).expect("rename shim");
    script
}

fn real_docker_path() -> Option<std::path::PathBuf> {
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg("command -v docker")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path.is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(path))
    }
}

/// Reviewer test — retry-then-success must leave NO stale judge runs.
///
/// Attempt 1 fails transiently (shim) → requeue → attempt 2 runs on the REAL
/// docker and scores. The failed attempt's judge run must not linger in
/// compiling/running forever (phantom in-flight rows), and the submission must
/// not carry a failure reason. NEEDS real docker (gated, `make test-judging`).
///
/// Historical note (failed on the Phase 11 review tree, fixed before the
/// phase commit): `requeue_job` used to leave the failed attempt's judge run
/// lingering in compiling/running forever — attempt 1's run stayed 'running'
/// with nothing ever revisiting it (the reaper only touches judge runs of
/// FAILED submissions, and this submission ends 'scored'). Both requeue paths
/// now reset the submission and end the stale run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reviewer_transient_retry_leaves_no_stale_judge_runs() {
    if !sandbox_available() {
        eprintln!("skipping reviewer_transient_retry_leaves_no_stale_judge_runs (no docker)");
        return;
    }
    let Some(real_docker) = real_docker_path() else {
        eprintln!(
            "skipping reviewer_transient_retry_leaves_no_stale_judge_runs (docker not on PATH)"
        );
        return;
    };
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping reviewer_transient_retry_leaves_no_stale_judge_runs (no DATABASE_URL)");
        return;
    };
    let Some(mut redis_conn) = common::test_redis().await else {
        eprintln!(
            "skipping reviewer_transient_retry_leaves_no_stale_judge_runs (no reachable REDIS_URL)"
        );
        db.cleanup().await;
        return;
    };

    let storage = storage_tmpdir();
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('hello')\n",
        &[stdin_spec(1.0, "hello", 5_000, 1_000)],
    )
    .await;

    let shim = stateful_failing_shim(&real_docker);
    let queue = unique_queue_key("revstale");
    let mut config = base_config(std::env::var("REDIS_URL").unwrap(), queue.clone(), &storage);
    config.docker_bin = shim.to_string_lossy().to_string();
    config.judge_max_attempts = 3;
    let config = std::sync::Arc::new(config);

    let _: () = redis_conn
        .lpush(
            &queue,
            format!(r#"{{"submission_id":"{}"}}"#, seeded.submission_id),
        )
        .await
        .unwrap();

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let loop_db = db.pool.clone();
    let loop_config = config.clone();
    let handle = tokio::spawn(async move {
        prepass_worker::queue::run_queue_with_shutdown(loop_config, loop_db, shutdown_rx)
            .await
            .expect("queue loop must not fail")
    });

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(90);
    let status;
    loop {
        let s = submission_status(&db.pool, seeded.submission_id)
            .await
            .unwrap_or_default();
        if s == "failed" || s == "scored" {
            status = s;
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the retry never reached a terminal state (status: {s})"
        );
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    }
    shutdown_tx.send(true).unwrap();
    let _ = handle.await;

    assert_eq!(status, "scored", "attempt 2 must recover the job");
    assert!(submission_failure_reason(&db.pool, seeded.submission_id)
        .await
        .is_none());
    // The invariant: no judge run of this submission may linger in a
    // non-terminal state once the submission reached one.
    let dangling: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM judge_runs \
         WHERE submission_id = $1 AND status IN ('queued', 'compiling', 'running')",
    )
    .bind(seeded.submission_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        dangling, 0,
        "the failed attempt's judge run must not linger in a non-terminal state"
    );

    let _ = redis_conn.del::<_, ()>(&queue).await;
    let _ = redis_conn
        .del::<_, ()>(&prepass_worker::queue::processing_key(&queue))
        .await;
    db.cleanup().await;
    let _ = std::fs::remove_dir_all(&storage);
    let _ = std::fs::remove_dir_all(shim.parent().unwrap());
}

/// A docker shim that passes the probes but makes every `run` take ~300 ms
/// before failing — a wide enough window to observe claim order from the
/// test side. (The plain `failing_docker_shim` fails too fast to catch the
/// first claim reliably.)
fn slow_failing_docker_shim() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "prepass-test-shim-slow-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).expect("create shim dir");
    let script = dir.join("docker");
    let content = r#"#!/bin/sh
cmd="$1"
case "$cmd" in
  info)
    if [ "$2" = "--format" ]; then
      echo '{"runc":{"path":"runc"},"io.containerd.runc.v2":{"path":"runc"}}'
    else
      echo "fake docker info (prepass test shim)"
    fi
    ;;
  rm|kill)
    exit 0
    ;;
  run)
    sleep 0.3
    echo "docker: Error response from daemon: sandbox daemon unavailable (prepass test shim)" >&2
    exit 125
    ;;
  *)
    exit 0
    ;;
esac
"#;
    let tmp = dir.join(format!("docker.tmp.{}", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, content).expect("write shim");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::rename(&tmp, &script).expect("rename shim");
    script
}

/// Reviewer test — the queue must consume in ARRIVAL order (FIFO).
///
/// The API pushes with LPUSH (head); jobs enqueued A, B, C therefore sit
/// head→tail as C, B, A. The pre-Phase-11 worker BRPOPped from the TAIL —
/// FIFO, and apps/api/src/queue.rs still documents exactly that contract.
///
/// Historical note (this test failed on the Phase 11 review tree, fixed
/// before the phase commit): the first Phase-11 BLMOVE claim used
/// `Direction::Left` (the head — first claim was C), inverting the queue to
/// LIFO: under sustained load the oldest submissions are processed last —
/// potentially never (starvation) — a silent fairness regression. The claim
/// direction is `Direction::Right` (pop the tail) — keeping the documented
/// FIFO behavior with the unchanged LPUSH producer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reviewer_queue_claims_jobs_in_arrival_order() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping reviewer_queue_claims_jobs_in_arrival_order (no DATABASE_URL)");
        return;
    };
    let Some(mut redis_conn) = common::test_redis().await else {
        eprintln!("skipping reviewer_queue_claims_jobs_in_arrival_order (no reachable REDIS_URL)");
        db.cleanup().await;
        return;
    };

    let storage = storage_tmpdir();
    let mut ids = Vec::new();
    for _ in 0..3 {
        let seeded = seed_submission(
            &db.pool,
            &storage,
            "python",
            "stdin",
            "print('hello')\n",
            &[stdin_spec(1.0, "hello", 5_000, 1_000)],
        )
        .await;
        ids.push(seeded.submission_id);
    }

    let queue = unique_queue_key("revfifo");
    let processing = prepass_worker::queue::processing_key(&queue);
    let shim = slow_failing_docker_shim();
    let mut config = base_config(std::env::var("REDIS_URL").unwrap(), queue.clone(), &storage);
    config.docker_bin = shim.to_string_lossy().to_string();
    // Every job fails its first (and only) attempt terminally — no requeue
    // noise muddying the claim order.
    config.judge_max_attempts = 1;
    let config = std::sync::Arc::new(config);

    // Enqueue in arrival order A, B, C — exactly what the API does (LPUSH).
    let payload = |id: Uuid| format!(r#"{{"submission_id":"{id}"}}"#);
    for id in &ids {
        let _: () = redis_conn.lpush(&queue, payload(*id)).await.unwrap();
    }

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let loop_db = db.pool.clone();
    let loop_config = config.clone();
    let handle = tokio::spawn(async move {
        prepass_worker::queue::run_queue_with_shutdown(loop_config, loop_db, shutdown_rx)
            .await
            .expect("queue loop must not fail")
    });

    // Capture the FIRST job the worker claims (the processing list holds
    // exactly the claimed payload; the slow shim keeps it there ≥ 300 ms).
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut first_claim: Option<String> = None;
    while first_claim.is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the worker never claimed a job"
        );
        let entries: Vec<String> = redis_conn.lrange(&processing, 0, -1).await.unwrap();
        if let Some(e) = entries.into_iter().next() {
            first_claim = Some(e);
        }
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }
    shutdown_tx.send(true).unwrap();
    let _ = handle.await;

    assert_eq!(
        first_claim.as_deref(),
        Some(payload(ids[0]).as_str()),
        "the FIRST claimed job must be the FIRST enqueued (FIFO) — got the LIFO head instead"
    );

    let _ = redis_conn.del::<_, ()>(&queue).await;
    let _ = redis_conn.del::<_, ()>(&processing).await;
    db.cleanup().await;
    let _ = std::fs::remove_dir_all(&storage);
    let _ = std::fs::remove_dir_all(shim.parent().unwrap());
}
