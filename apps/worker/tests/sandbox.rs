//! Phase 4 integration tests: the judging engine end-to-end (real Docker
//! sandbox, throwaway Postgres).
//!
//! Skipped unless PREPASS_RUN_DOCKER_TESTS=1 and the environment is healthy;
//! see tests/common/mod.rs.
//!
//! Coverage:
//!   - Python/C++/Java pipelines each produce 100% on a trivial program
//!   - Phase 12: Rust/C/Go pipelines (100% on a trivial program, Go also in
//!     files mode) and compile failure → `compile_error` for each
//!   - Wrong answer, time limit, memory limit, numeric tolerance,
//!     unordered lines, file-based I/O, custom evaluator (full + partial)
//!   - Example subtask excluded from scoring; weights; aggregate persistence

mod common;

use common::{
    runtime_for_tests, sandbox_available, seed_submission, storage_tmpdir, SubtaskSpec, TestDb,
};
use prepass_worker::config::WorkerConfig;
use prepass_worker::runner::process_submission;
use sqlx::PgPool;
use uuid::Uuid;

fn test_config(storage_dir: std::path::PathBuf) -> WorkerConfig {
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
        kill_grace_ms: 1000,
    }
}

async fn fetch_results(pool: &PgPool, submission_id: Uuid) -> Vec<ResultRow> {
    sqlx::query_as::<_, ResultRow>(
        "SELECT r.verdict::text AS verdict, r.score, r.time_ms, r.memory_kb, r.diff_summary, r.memory_ok \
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

#[derive(sqlx::FromRow)]
struct ResultRow {
    verdict: String,
    score: f64,
    time_ms: Option<i32>,
    memory_kb: Option<i64>,
    diff_summary: Option<String>,
    memory_ok: bool,
}

async fn fetch_aggregate(pool: &PgPool, submission_id: Uuid) -> Option<f64> {
    sqlx::query_scalar::<_, f64>("SELECT aggregate_score FROM judge_runs WHERE submission_id = $1")
        .bind(submission_id)
        .fetch_optional(pool)
        .await
        .expect("fetch aggregate")
}

/// The cached score row (Phase 29 — migration 0016 renamed
/// `aggregate_pct` to `latest_score` and added `best_score`). Returns
/// (latest, best): for a FIRST submission the two are EQUAL (the first
/// score is its own best — the upsert's INSERT path seeds both).
async fn fetch_cached_score(
    pool: &PgPool,
    user_id: Uuid,
    statement_id: Uuid,
) -> Option<(f64, f64)> {
    sqlx::query_as::<_, (f64, f64)>(
        "SELECT latest_score, best_score FROM scores WHERE user_id = $1 AND statement_id = $2",
    )
    .bind(user_id)
    .bind(statement_id)
    .fetch_optional(pool)
    .await
    .expect("fetch cached score")
}

fn stdin_spec(weight: f64) -> SubtaskSpec {
    SubtaskSpec {
        is_example: false,
        weight,
        io_mode: None,
        input_text: None,
        input_files: None,
        expected_output: None,
        expected_files: None,
        time_target_ms: 1_000,
        time_limit_ms: 5_000,
        memory_limit_mb: 512,
        comparison: "exact",
        tolerance: None,
        evaluator_source: None,
    }
}

// ------------------------------------------------------------------
// Tests
// ------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python_hello_world_scores_100() {
    if !sandbox_available() {
        eprintln!("skipping python_hello_world_scores_100");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping python_hello_world_scores_100 (no DATABASE_URL)");
        return;
    };
    let storage = storage_tmpdir();
    let spec = stdin_spec(1.0);
    let spec = SubtaskSpec {
        input_text: Some("anything\n".to_string()),
        expected_output: Some("hello".to_string()),
        ..spec
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('hello')",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();

    assert!(outcome.scored);
    assert!((outcome.aggregate_pct - 100.0).abs() < 0.01);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].verdict, "correct");
    assert!(
        (results[0].score - 100.0).abs() < 0.5,
        "score was {}",
        results[0].score
    );
    assert!(results[0].memory_ok);
    assert!(results[0].time_ms.is_some(), "time_ms should be recorded");
    assert!(
        results[0].memory_kb.is_some(),
        "memory_kb should be recorded"
    );

    let cached = fetch_cached_score(&db.pool, seeded.user_id, seeded.statement_id).await;
    assert!(cached.is_some());
    let (latest, best) = cached.unwrap();
    assert!((latest - 100.0).abs() < 0.5);
    // Phase 29 pin: the first submission is its OWN BEST (best tracking —
    // the upsert's INSERT seeds both columns with the same score).
    assert!((best - 100.0).abs() < 0.5);

    let aggregate = fetch_aggregate(&db.pool, seeded.submission_id).await;
    assert!((aggregate.unwrap() - 100.0).abs() < 0.01);

    let status: prepass_worker::models::SubmissionStatus =
        sqlx::query_scalar("SELECT status FROM submissions WHERE id = $1")
            .bind(seeded.submission_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert!(matches!(
        status,
        prepass_worker::models::SubmissionStatus::Scored
    ));

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python_wrong_answer_scores_0() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: Some("ignored".to_string()),
        expected_output: Some("hello".to_string()),
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('goodbye')",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!(outcome.scored);
    assert!(outcome.aggregate_pct == 0.0);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].verdict, "wrong_answer");
    assert_eq!(results[0].score, 0.0);

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python_time_limit_exceeded_scores_0() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: Some("".to_string()),
        expected_output: Some("done".to_string()),
        time_target_ms: 100,
        time_limit_ms: 400,
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "import time; time.sleep(10); print('done')",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!(outcome.scored);
    assert_eq!(outcome.aggregate_pct, 0.0);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].verdict, "time_limit_exceeded");
    assert_eq!(results[0].score, 0.0);

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python_memory_limit_exceeded_scores_0() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: Some("".to_string()),
        expected_output: Some("survived".to_string()),
        time_target_ms: 500,
        time_limit_ms: 10_000,
        memory_limit_mb: 96,
        ..stdin_spec(1.0)
    };
    // Allocate ~400 MB — must trip the memory gate.
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "x = bytearray(400 * 1024 * 1024)\nprint('survived')",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!(outcome.scored);
    assert_eq!(outcome.aggregate_pct, 0.0);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].verdict, "memory_limit_exceeded");
    assert_eq!(results[0].score, 0.0);
    assert!(!results[0].memory_ok);
    assert!(
        results[0].diff_summary.is_some(),
        "diff_summary should explain the kill"
    );

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python_numeric_tolerance_matches_within_tolerance() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: Some("".to_string()),
        expected_output: Some("3.14".to_string()),
        comparison: "numeric_tolerance",
        tolerance: Some(0.01),
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('3.145')",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!((outcome.aggregate_pct - 100.0).abs() < 0.5);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "correct");

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python_unordered_lines_match_regardless_of_order() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: Some("".to_string()),
        expected_output: Some("a\nb\nc".to_string()),
        comparison: "unordered_lines",
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('c\\nb\\na')",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!((outcome.aggregate_pct - 100.0).abs() < 0.5);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "correct");

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python_file_mode_works() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: None,
        input_files: Some(vec![("in.txt".to_string(), b"hello\n".to_vec())]),
        expected_output: None,
        expected_files: Some(vec![("out.txt".to_string(), b"hello\n".to_vec())]),
        io_mode: Some("files".to_string()),
        comparison: "file_diff",
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "files",
        "import os\nos.makedirs('output', exist_ok=True)\nprint(open('input/in.txt').read(), end='', file=open('output/out.txt','w'))",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!((outcome.aggregate_pct - 100.0).abs() < 0.5);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "correct");

    db.cleanup().await;
}

/// Files mode, WRONG output: the program writes different bytes than the
/// expected tree → `file_diff` mismatch → `wrong_answer`, aggregate 0 (the
/// Phase 21 acceptance pin: files-mode statements judge correct → 100%,
/// wrong → 0; the 100% side is `python_file_mode_works` above).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python_files_mode_wrong_output_scores_zero() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: None,
        input_files: Some(vec![("in.txt".to_string(), b"hello\n".to_vec())]),
        expected_output: None,
        expected_files: Some(vec![("out.txt".to_string(), b"hello\n".to_vec())]),
        io_mode: Some("files".to_string()),
        comparison: "file_diff",
        ..stdin_spec(1.0)
    };
    // Reads the input correctly but writes the WRONG bytes.
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "files",
        "import os\nos.makedirs('output', exist_ok=True)\nopen('output/out.txt','w').write('goodbye\\n')",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!(outcome.scored);
    assert!(outcome.aggregate_pct == 0.0);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].verdict, "wrong_answer");
    assert_eq!(results[0].score, 0.0);

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python_custom_evaluator_full_credit() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let evaluator = "import sys\nprint('{\"score\": 1.0, \"reason\": \"all good\"}')".to_string();
    let spec = SubtaskSpec {
        input_text: Some("hello".to_string()),
        expected_output: Some("hello".to_string()),
        comparison: "custom_evaluator",
        evaluator_source: Some(evaluator),
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('hello')",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!((outcome.aggregate_pct - 100.0).abs() < 0.5);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "correct");
    assert!((results[0].score - 100.0).abs() < 0.5);

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python_custom_evaluator_partial_credit() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let evaluator = "print('{\"score\": 0.5, \"reason\": \"half\"}')".to_string();
    let spec = SubtaskSpec {
        input_text: Some("".to_string()),
        expected_output: Some("hello".to_string()),
        comparison: "custom_evaluator",
        evaluator_source: Some(evaluator),
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('hello')",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!(
        (outcome.aggregate_pct - 50.0).abs() < 1.0,
        "aggregate was {}",
        outcome.aggregate_pct
    );

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "wrong_answer");
    assert!((results[0].score - 50.0).abs() < 1.0);

    db.cleanup().await;
}

// ---- Phase 23: the custom-evaluator FAILURE MODES -------------------------
//
// The documented contract (docs/EVALUATORS.md + the runner's header): the
// evaluator returns JSON {score, reason}; a LEGITIMATE score grades
// normally (>= 1.0 → correct, else wrong_answer — even a legitimate 0),
// while an evaluator INFRASTRUCTURE failure (crash, timeout, invalid JSON,
// missing score) is verdict runtime_error — a judge-side failure, never a
// silent wrong_answer. These tests pin the split in both directions.

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python_custom_evaluator_crash_is_runtime_error() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    // The evaluator crashes (non-zero exit).
    let evaluator = "import sys\nsys.stderr.write('boom')\nsys.exit(2)".to_string();
    let spec = SubtaskSpec {
        input_text: Some("hello".to_string()),
        expected_output: Some("hello".to_string()),
        comparison: "custom_evaluator",
        evaluator_source: Some(evaluator),
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('hello')",
        &[spec],
    )
    .await;

    process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "runtime_error");
    assert_eq!(results[0].score, 0.0);
    assert!(results[0]
        .diff_summary
        .as_deref()
        .unwrap()
        .contains("evaluator failed"));

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python_custom_evaluator_invalid_json_is_runtime_error() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    // The evaluator exits 0 but prints non-JSON.
    let evaluator = "print('this is not json')".to_string();
    let spec = SubtaskSpec {
        input_text: Some("hello".to_string()),
        expected_output: Some("hello".to_string()),
        comparison: "custom_evaluator",
        evaluator_source: Some(evaluator),
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('hello')",
        &[spec],
    )
    .await;

    process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "runtime_error");
    assert_eq!(results[0].score, 0.0);
    assert!(results[0]
        .diff_summary
        .as_deref()
        .unwrap()
        .contains("no JSON score"));

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python_custom_evaluator_missing_score_is_runtime_error() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    // Valid JSON, but no `score` field — no gradeable result.
    let evaluator = "print('{\"reason\": \"oops, forgot the score\"}')".to_string();
    let spec = SubtaskSpec {
        input_text: Some("hello".to_string()),
        expected_output: Some("hello".to_string()),
        comparison: "custom_evaluator",
        evaluator_source: Some(evaluator),
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('hello')",
        &[spec],
    )
    .await;

    process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "runtime_error");
    assert_eq!(results[0].score, 0.0);

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python_custom_evaluator_timeout_is_runtime_error() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    // The evaluator hangs past its budget (a tight budget keeps the test
    // fast — the kill deadline is budget + JUDGE_KILL_GRACE_MS).
    let evaluator = "import time\ntime.sleep(30)".to_string();
    let spec = SubtaskSpec {
        input_text: Some("hello".to_string()),
        expected_output: Some("hello".to_string()),
        comparison: "custom_evaluator",
        evaluator_source: Some(evaluator),
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('hello')",
        &[spec],
    )
    .await;

    let mut config = test_config(storage);
    config.evaluator_time_limit_ms = 1_000;
    process_submission(&db.pool, &config, seeded.submission_id)
        .await
        .unwrap();

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "runtime_error");
    assert_eq!(results[0].score, 0.0);
    assert!(results[0]
        .diff_summary
        .as_deref()
        .unwrap()
        .contains("evaluator timed out"));

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python_custom_evaluator_legitimate_zero_score_is_wrong_answer() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    // The OTHER side of the Phase 23 split: a legitimate score of 0 (the
    // evaluator ran fine and graded the output zero) grades as
    // wrong_answer — NOT runtime_error. The reason renders verbatim.
    let evaluator = "print('{\"score\": 0.0, \"reason\": \"no overlap at all\"}')".to_string();
    let spec = SubtaskSpec {
        input_text: Some("hello".to_string()),
        expected_output: Some("hello".to_string()),
        comparison: "custom_evaluator",
        evaluator_source: Some(evaluator),
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('hello')",
        &[spec],
    )
    .await;

    process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "wrong_answer");
    assert_eq!(results[0].score, 0.0);
    assert_eq!(
        results[0].diff_summary.as_deref().unwrap(),
        "no overlap at all"
    );

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn example_subtask_is_excluded_and_weights_apply() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();

    // One example (excluded) + two hidden subtasks with different weights.
    let example = SubtaskSpec {
        is_example: true,
        weight: 1.0,
        input_text: Some("abc".to_string()),
        expected_output: Some("abc".to_string()),
        ..stdin_spec(1.0)
    };
    let hidden_a = SubtaskSpec {
        weight: 1.0,
        input_text: Some("abc".to_string()),
        expected_output: Some("xyz".to_string()), // wrong → score 0
        ..stdin_spec(1.0)
    };
    let hidden_b = SubtaskSpec {
        weight: 3.0,
        input_text: Some("abc".to_string()),
        expected_output: Some("abc".to_string()), // correct → score 100
        ..stdin_spec(3.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "import sys\nprint(sys.stdin.read().strip())",
        &[example, hidden_a, hidden_b],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!(outcome.scored);
    // weighted mean of hidden-only scores: (1*0 + 3*100) / 4 = 75
    assert!(
        (outcome.aggregate_pct - 75.0).abs() < 1.0,
        "aggregate was {}",
        outcome.aggregate_pct
    );

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    // only the two hidden subtasks are scored (example excluded)
    assert_eq!(results.len(), 2);

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cpp_trivial_program_scores_100() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: Some("ignored".to_string()),
        expected_output: Some("hello".to_string()),
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "cpp",
        "stdin",
        "#include <iostream>\nint main() { std::cout << \"hello\"; return 0; }\n",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!(outcome.scored);
    assert!((outcome.aggregate_pct - 100.0).abs() < 0.5);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "correct");

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn java_trivial_program_scores_100() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: Some("ignored".to_string()),
        expected_output: Some("hello".to_string()),
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "java",
        "stdin",
        "public class Main {\n  public static void main(String[] args) { System.out.print(\"hello\"); }\n}\n",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!(outcome.scored);
    assert!((outcome.aggregate_pct - 100.0).abs() < 0.5);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "correct");

    db.cleanup().await;
}

// ------------------------------------------------------------------
// Phase 12 — Rust / C / Go pipelines
// ------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rust_trivial_program_scores_100() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: Some("ignored".to_string()),
        expected_output: Some("hello".to_string()),
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "rust",
        "stdin",
        "fn main() { println!(\"hello\"); }\n",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!(outcome.scored);
    assert!((outcome.aggregate_pct - 100.0).abs() < 0.5);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "correct");
    assert!(results[0].memory_ok);

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c_trivial_program_scores_100() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: Some("ignored".to_string()),
        expected_output: Some("hello".to_string()),
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "c",
        "stdin",
        "#include <stdio.h>\nint main(void) { printf(\"hello\"); return 0; }\n",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!(outcome.scored);
    assert!((outcome.aggregate_pct - 100.0).abs() < 0.5);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "correct");
    assert!(results[0].memory_ok);

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn go_trivial_program_scores_100() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: Some("ignored".to_string()),
        expected_output: Some("hello".to_string()),
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "go",
        "stdin",
        "package main\n\nimport \"fmt\"\n\nfunc main() { fmt.Print(\"hello\") }\n",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!(outcome.scored);
    assert!((outcome.aggregate_pct - 100.0).abs() < 0.5);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "correct");
    assert!(results[0].memory_ok);

    db.cleanup().await;
}

/// Files mode for a Phase 12 language (Go): the program reads the staged
/// `input/` tree and writes the `output/` tree — the same staging contract as
/// the Python files-mode test.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn go_files_mode_works() {
    if !sandbox_available() {
        return;
    }
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: None,
        input_files: Some(vec![("in.txt".to_string(), b"hello\n".to_vec())]),
        expected_output: None,
        expected_files: Some(vec![("out.txt".to_string(), b"hello\n".to_vec())]),
        io_mode: Some("files".to_string()),
        comparison: "file_diff",
        ..stdin_spec(1.0)
    };
    let source = "package main\n\nimport \"os\"\n\nfunc main() {\n\tdata, err := os.ReadFile(\"input/in.txt\")\n\tif err != nil {\n\t\tpanic(err)\n\t}\n\tif err := os.MkdirAll(\"output\", 0o777); err != nil {\n\t\tpanic(err)\n\t}\n\tif err := os.WriteFile(\"output/out.txt\", data, 0o644); err != nil {\n\t\tpanic(err)\n\t}\n}\n";
    let seeded = seed_submission(&db.pool, &storage, "go", "files", source, &[spec]).await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!((outcome.aggregate_pct - 100.0).abs() < 0.5);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results[0].verdict, "correct");

    db.cleanup().await;
}

/// Compile failure → every graded subtask gets `compile_error`, the run
/// finalizes unscored, the submission ends `failed` (Phase 4 contract — now
/// proven for each Phase 12 language).
async fn assert_compile_error(language: &'static str, source: &'static str) {
    let Some(db) = TestDb::new().await else {
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: Some("ignored".to_string()),
        expected_output: Some("hello".to_string()),
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(&db.pool, &storage, language, "stdin", source, &[spec]).await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .unwrap();
    assert!(
        !outcome.scored,
        "{language}: a broken source must not score"
    );
    assert_eq!(outcome.aggregate_pct, 0.0);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results.len(), 1);
    assert_eq!(
        results[0].verdict, "compile_error",
        "{language}: broken source must produce compile_error"
    );
    assert!(
        results[0].diff_summary.is_some(),
        "{language}: the failure detail must be carried"
    );

    let status: String = sqlx::query_scalar("SELECT status::text FROM submissions WHERE id = $1")
        .bind(seeded.submission_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(status, "failed");

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rust_broken_source_fails_with_compile_error() {
    if !sandbox_available() {
        return;
    }
    assert_compile_error(
        "rust",
        "fn main() { let x: u32 = \"not a number\"; println!(\"{x}\"); }\n",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c_broken_source_fails_with_compile_error() {
    if !sandbox_available() {
        return;
    }
    assert_compile_error("c", "int main(void) { this is @@@ not valid C }\n").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn go_broken_source_fails_with_compile_error() {
    if !sandbox_available() {
        return;
    }
    assert_compile_error(
        "go",
        "package main\n\nfunc main() { this is @@@ not valid Go }\n",
    )
    .await;
}

/// Phase 12 (reviewer-added): the documented Go failure mode — a stray
/// third-party import must fail FAST with `compile_error` (`GOPROXY=off` +
/// `--network none` make module fetching impossible; DEPLOY.md §5.1), never
/// hang and never silently score.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn go_third_party_import_fails_fast_with_compile_error() {
    if !sandbox_available() {
        return;
    }
    assert_compile_error(
        "go",
        "package main\n\nimport _ \"github.com/example/does-not-exist\"\n\nfunc main() {}\n",
    )
    .await;
}
