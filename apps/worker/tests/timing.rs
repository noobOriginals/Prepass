//! Phase 11 acceptance tests: accurate timing + the kill deadline.
//!
//!   1. a program sleeping EXACTLY `time_limit_ms` → NOT killed, verdict
//!      correct, score per the curve (the TLE tolerance absorbs runtime
//!      startup + scheduler jitter);
//!   2. a program sleeping beyond the limit (limit + ~1 s) that EXITS ON ITS
//!      OWN within the grace deadline → `time_limit_exceeded`, score 0 —
//!      classified by the measured in-container time, not by a kill;
//!   3. a program FAR beyond the limit → killed at the hard deadline
//!      (`time_limit_ms + JUDGE_KILL_GRACE_MS`) → `time_limit_exceeded`,
//!      score 0.
//!
//! Gated like the other Docker suites (`PREPASS_RUN_DOCKER_TESTS=1`).
//! Driven through the real pipeline (`process_submission*`), no queue.
//!
//! Case 1 uses C++ on purpose: its runtime startup (~ms) is far below the
//! TLE tolerance under BOTH runc and gVisor, so "sleep exactly at the limit"
//! is robust on every CI runtime; the python cases (2, 3) assert the same
//! verdict whether the measurement or the kill-classification path fires
//! (gVisor's slower container boot can push case 2 past its grace window —
//! the verdict is TLE either way).

mod common;

use common::{
    runtime_for_tests, sandbox_available, seed_submission, storage_tmpdir, SubtaskSpec, TestDb,
};
use prepass_worker::config::WorkerConfig;
use prepass_worker::runner::process_submission_with_attempt;
use uuid::Uuid;

fn test_config(storage_dir: std::path::PathBuf, kill_grace_ms: u64) -> WorkerConfig {
    WorkerConfig {
        database_url: String::new(),
        redis_url: String::new(),
        redis_queue: "prepass:judge".into(),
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
        heartbeat_file: "/tmp/prepass-worker-test-heartbeat".into(),
        evaluator_time_limit_ms: 15_000,
        generator_time_limit_ms: 10_000,
        sandbox_runtime: runtime_for_tests(),
        disk_max_mb: 256,
        worker_concurrency: 1,
        judge_max_attempts: 3,
        kill_grace_ms,
    }
}

#[derive(sqlx::FromRow, Debug)]
struct ResultRow {
    verdict: String,
    score: f64,
    time_ms: Option<i32>,
    diff_summary: Option<String>,
}

async fn fetch_results(pool: &sqlx::PgPool, submission_id: Uuid) -> Vec<ResultRow> {
    sqlx::query_as::<_, ResultRow>(
        "SELECT r.verdict::text AS verdict, r.score, r.time_ms, r.diff_summary \
         FROM subtask_results r \
         JOIN judge_runs jr ON jr.id = r.judge_run_id \
         WHERE jr.submission_id = $1 \
         ORDER BY r.subtask_id",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
    .expect("fetch results")
}

fn spec(weight: f64, expected: &str, target: i32, limit: i32) -> SubtaskSpec {
    SubtaskSpec {
        is_example: false,
        weight,
        io_mode: None,
        // The subtasks_input_chk constraint requires a non-null input.
        input_text: Some(String::new()),
        input_files: None,
        expected_output: Some(expected.to_string()),
        expected_files: None,
        time_target_ms: target,
        time_limit_ms: limit,
        memory_limit_mb: 512,
        comparison: "exact",
        tolerance: None,
        evaluator_source: None,
    }
}

// ---------------------------------------------------------------------------
// 1. Sleep exactly at the limit → NOT killed, verdict correct, curve score
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sleep_exactly_at_limit_is_not_time_limit_exceeded() {
    if !sandbox_available() {
        eprintln!("skipping sleep_exactly_at_limit_is_not_time_limit_exceeded");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping sleep_exactly_at_limit_is_not_time_limit_exceeded (no DATABASE_URL)");
        return;
    };

    let storage = storage_tmpdir();
    // C++ usleep — runtime startup ~ms under both runc and runsc, so the
    // measured time is limit + jitter, comfortably inside the TLE tolerance.
    let source = "\
#include <unistd.h>
#include <cstdio>
int main() {
    usleep(2000000); // exactly the 2000 ms limit
    printf(\"ok\\n\");
    return 0;
}
";
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "cpp",
        "stdin",
        source,
        &[spec(1.0, "ok", 500, 2_000)],
    )
    .await;

    let outcome = process_submission_with_attempt(
        &db.pool,
        &test_config(storage.clone(), 1000),
        seeded.submission_id,
        1,
    )
    .await
    .expect("the run must score, not error");
    assert!(outcome.scored);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results.len(), 1);
    let r = &results[0];
    assert_eq!(
        r.verdict, "correct",
        "sleeping exactly at the limit must NOT be TLE: {:?}",
        r
    );
    // Score per the curve: the measured time is ≥ the limit (sleep + jitter),
    // clamped at the limit → time_factor 0.25 → score 25.0.
    assert!(
        (r.score - 25.0).abs() < 1.0,
        "expected the curve value at the limit (~25), got {}",
        r.score
    );
    // The reported time is the in-container program time (~2.0 s), not a
    // kill artifact and not the host wall time.
    let time_ms = r.time_ms.expect("time_ms must be set");
    assert!(
        (1_900..=2_900).contains(&time_ms),
        "measured in-container time should be ~2000 ms, got {time_ms}"
    );

    db.cleanup().await;
    let _ = std::fs::remove_dir_all(&storage);
}

// ---------------------------------------------------------------------------
// 2. Beyond the limit, exits on its own → time_limit_exceeded, score 0
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn program_beyond_limit_exiting_on_its_own_is_time_limit_exceeded() {
    if !sandbox_available() {
        eprintln!("skipping program_beyond_limit_exiting_on_its_own_is_time_limit_exceeded");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping program_beyond_limit_exiting_on_its_own_is_time_limit_exceeded (no DATABASE_URL)");
        return;
    };

    let storage = storage_tmpdir();
    // Sleeps limit + 1.5 s and prints the CORRECT output — the only reason
    // for a zero score is the measured time. The generous kill grace (3 s)
    // keeps the program exiting on its own on runc (and under gVisor the
    // verdict is TLE whether the measurement or the kill path fires).
    let source = "import time\ntime.sleep(3.5)\nprint('ok')\n";
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        source,
        &[spec(1.0, "ok", 500, 2_000)],
    )
    .await;

    let outcome = process_submission_with_attempt(
        &db.pool,
        &test_config(storage.clone(), 3_000),
        seeded.submission_id,
        1,
    )
    .await
    .expect("the run must score, not error");
    assert!(outcome.scored);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results.len(), 1);
    let r = &results[0];
    assert_eq!(
        r.verdict, "time_limit_exceeded",
        "beyond the limit → TLE even without a kill: {r:?}"
    );
    assert_eq!(r.score, 0.0, "TLE scores 0");
    let detail = r.diff_summary.clone().unwrap_or_default();
    assert!(
        detail.contains("limit"),
        "the detail must explain the limit: {detail:?}"
    );

    db.cleanup().await;
    let _ = std::fs::remove_dir_all(&storage);
}

// ---------------------------------------------------------------------------
// 3. Far beyond the limit → killed at the hard deadline → TLE, score 0
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn program_far_beyond_limit_is_killed_at_the_deadline() {
    if !sandbox_available() {
        eprintln!("skipping program_far_beyond_limit_is_killed_at_the_deadline");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping program_far_beyond_limit_is_killed_at_the_deadline (no DATABASE_URL)");
        return;
    };

    let storage = storage_tmpdir();
    // 60 s sleep vs a 1 s limit + 1 s default grace → killed at ~2 s, NOT at
    // 60 s. The elapsed-time assertion below proves the kill deadline fired.
    let source = "import time\ntime.sleep(60)\n";
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        source,
        &[spec(1.0, "", 500, 1_000)],
    )
    .await;

    let start = tokio::time::Instant::now();
    let outcome = process_submission_with_attempt(
        &db.pool,
        &test_config(storage.clone(), 1_000),
        seeded.submission_id,
        1,
    )
    .await
    .expect("the run must score, not error");
    let elapsed = start.elapsed();
    assert!(outcome.scored);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results.len(), 1);
    let r = &results[0];
    assert_eq!(
        r.verdict, "time_limit_exceeded",
        "far beyond the limit → killed → TLE: {r:?}"
    );
    assert_eq!(r.score, 0.0, "TLE scores 0");
    assert!(
        elapsed < std::time::Duration::from_secs(20),
        "the kill deadline (limit + grace = 2 s) must fire, not the 60 s sleep (took {elapsed:?})"
    );
    let detail = r.diff_summary.clone().unwrap_or_default();
    assert!(
        detail.contains("killed") || detail.contains("hard deadline"),
        "the detail must say the run was killed at the deadline: {detail:?}"
    );

    db.cleanup().await;
    let _ = std::fs::remove_dir_all(&storage);
}
