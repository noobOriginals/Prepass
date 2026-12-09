//! Phase 17 integration test: editing a statement SUPERSEDES its subtasks
//! instead of deleting them (real Docker sandbox judging, throwaway Postgres).
//!
//! Proves the edit-preservation contract end to end:
//!   1. submit → judge → scored (results reference the original subtask rows);
//!   2. edit the statement — the exact SQL the PUT handler runs: mark the
//!      current set `is_current = FALSE`, insert a fresh set (positions
//!      restart, `is_current = TRUE`);
//!   3. the OLD submission's results SURVIVE — per-subtask rows, verdicts,
//!      scores, the recorded positions and the aggregate are all unchanged,
//!      still referencing the superseded subtask rows;
//!   4. a NEW submission judges the NEW subtasks at judge time (a submission
//!      queued before an edit judges the post-edit set): the old source now
//!      scores 0, a source matching the new expectation scores 100.
//!
//! Skipped unless PREPASS_RUN_DOCKER_TESTS=1 and the environment is healthy;
//! see tests/common/mod.rs. Run via `make test-judging`.

mod common;

use common::{sandbox_available, seed_submission, storage_tmpdir, SubtaskSpec, TestDb};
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
        sandbox_runtime: common::runtime_for_tests(),
        disk_max_mb: 256,
        worker_concurrency: 1,
        judge_max_attempts: 3,
        kill_grace_ms: 1000,
    }
}

/// One persisted per-subtask result of a submission, with the position of the
/// subtask it was judged against (the row may be superseded by then).
#[derive(sqlx::FromRow)]
struct ResultRow {
    subtask_id: Uuid,
    position: i32,
    verdict: String,
    score: f64,
    is_current: bool,
}

async fn fetch_results(pool: &PgPool, submission_id: Uuid) -> Vec<ResultRow> {
    sqlx::query_as::<_, ResultRow>(
        "SELECT r.subtask_id, st.position, r.verdict::text AS verdict, r.score, st.is_current \
         FROM subtask_results r \
         JOIN judge_runs jr ON jr.id = r.judge_run_id \
         JOIN subtasks st ON st.id = r.subtask_id \
         WHERE jr.submission_id = $1 \
         ORDER BY st.position",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
    .expect("fetch results")
}

async fn fetch_aggregate(pool: &PgPool, submission_id: Uuid) -> Option<f64> {
    sqlx::query_scalar::<_, f64>("SELECT aggregate_score FROM judge_runs WHERE submission_id = $1")
        .bind(submission_id)
        .fetch_optional(pool)
        .await
        .expect("fetch aggregate")
}

async fn fetch_status(pool: &PgPool, submission_id: Uuid) -> String {
    sqlx::query_scalar("SELECT status::text FROM submissions WHERE id = $1")
        .bind(submission_id)
        .fetch_one(pool)
        .await
        .expect("fetch status")
}

/// Insert another submission for the SAME statement (source written to the
/// test storage dir) and return its id — the shape the API upload produces.
async fn seed_additional_submission(
    pool: &PgPool,
    storage_dir: &std::path::Path,
    seeded: &common::SeededStatement,
    source: &str,
) -> Uuid {
    let source_key = format!("submissions/{}.py", uuid::Uuid::new_v4().simple());
    let source_path = storage_dir.join(&source_key);
    if let Some(parent) = source_path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&source_path, source).expect("write source");

    sqlx::query_scalar(
        "INSERT INTO submissions (statement_id, user_id, language, source_file, status) \
         VALUES ($1, $2, 'python', $3, 'queued') RETURNING id",
    )
    .bind(seeded.statement_id)
    .bind(seeded.user_id)
    .bind(&source_key)
    .fetch_one(pool)
    .await
    .expect("insert submission")
}

fn stdin_spec(is_example: bool, input: &str, expected: &str) -> SubtaskSpec {
    SubtaskSpec {
        is_example,
        weight: 1.0,
        io_mode: None,
        input_text: Some(input.to_string()),
        input_files: None,
        expected_output: Some(expected.to_string()),
        expected_files: None,
        time_target_ms: 1_000,
        time_limit_ms: 5_000,
        memory_limit_mb: 512,
        comparison: "exact",
        tolerance: None,
        evaluator_source: None,
    }
}

/// The edit the PUT handler performs, as SQL: supersede the current set,
/// insert the fresh one. Positions restart at 0 — only legal because the
/// partial unique index covers `is_current` rows alone (migration 0007).
///
/// LOCKSTEP (back-pointer): mirrors `update_my_statement` in
/// apps/api/src/handlers/statements.rs — any change to the handler's
/// supersede/insert shape MUST be mirrored here.
async fn supersede_subtasks(pool: &PgPool, statement_id: Uuid, new_hidden_expected: &str) {
    sqlx::query(
        "UPDATE subtasks SET is_current = FALSE \
         WHERE statement_id = $1 AND is_current = TRUE",
    )
    .bind(statement_id)
    .execute(pool)
    .await
    .expect("supersede current subtasks");

    // The new current set: same example, a hidden subtask with a NEW
    // expectation — same positions as the superseded set.
    let rows = [
        (0, true, "hello\n", "hello\n"),
        (1, false, "hello\n", new_hidden_expected),
    ];
    for (position, is_example, input, expected) in rows {
        sqlx::query(
            "INSERT INTO subtasks (statement_id, position, weight, is_example, hidden, \
             input_text, expected_output, time_target_ms, time_limit_ms, memory_limit_mb, \
             comparison, is_current) \
             VALUES ($1, $2, 1.0, $3, $4, $5, $6, 1000, 5000, 512, 'exact', TRUE)",
        )
        .bind(statement_id)
        .bind(position)
        .bind(is_example)
        .bind(!is_example)
        .bind(input)
        .bind(expected)
        .execute(pool)
        .await
        .expect("insert new current subtask");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn edit_supersedes_subtasks_and_preserves_judged_history() {
    if !sandbox_available() {
        eprintln!("skipping edit_supersedes_subtasks_and_preserves_judged_history");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping (no DATABASE_URL)");
        return;
    };
    let storage = storage_tmpdir();

    // Original statement: example + one hidden subtask. The echo program
    // scores 100 against it (input is echoed back as the expected output).
    let example = stdin_spec(true, "hello\n", "hello\n");
    let hidden = stdin_spec(false, "hello\n", "hello\n");
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "import sys\nprint(sys.stdin.read().strip())",
        &[example, hidden],
    )
    .await;

    // ---- 1. submit → judge → scored ---------------- ----------------------
    let outcome = process_submission(
        &db.pool,
        &test_config(storage.clone()),
        seeded.submission_id,
    )
    .await
    .unwrap();
    assert!(outcome.scored);
    assert!(
        (outcome.aggregate_pct - 100.0).abs() < 0.5,
        "first judge: aggregate was {}",
        outcome.aggregate_pct
    );

    let before = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(before.len(), 1, "only the hidden subtask is graded");
    let old_subtask_id = before[0].subtask_id;
    let old_position = before[0].position;
    assert!(before[0].is_current);
    assert_eq!(before[0].verdict, "correct");
    let aggregate_before = fetch_aggregate(&db.pool, seeded.submission_id)
        .await
        .unwrap();

    // ---- 2. edit: supersede the current set, insert a new one -------------
    // The new hidden subtask expects a DIFFERENT output — the old source can
    // no longer satisfy it.
    supersede_subtasks(&db.pool, seeded.statement_id, "hello-v2\n").await;

    // The superseded rows survive with their ids and positions.
    let superseded: (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*) FILTER (WHERE is_current = FALSE), \
                COUNT(*) FILTER (WHERE is_current = TRUE) \
         FROM subtasks WHERE statement_id = $1",
    )
    .bind(seeded.statement_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        superseded,
        (2, 2),
        "two superseded + two current rows coexist"
    );

    // ---- 3. the OLD submission's results are intact ------------------------
    let after = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(after.len(), 1, "the old result row must survive the edit");
    assert_eq!(after[0].subtask_id, old_subtask_id);
    assert_eq!(after[0].position, old_position, "the position is preserved");
    assert!(!after[0].is_current, "the judged subtask is now superseded");
    assert_eq!(after[0].verdict, "correct");
    assert!(
        (after[0].score - 100.0).abs() < 0.5,
        "the old score is unchanged: {}",
        after[0].score
    );
    let aggregate_after = fetch_aggregate(&db.pool, seeded.submission_id)
        .await
        .unwrap();
    assert_eq!(
        aggregate_before, aggregate_after,
        "the old aggregate is unchanged"
    );
    assert_eq!(
        fetch_status(&db.pool, seeded.submission_id).await,
        "scored",
        "the old submission stays scored"
    );

    // ---- 4. NEW submissions judge the NEW subtasks at judge time -----------
    // Same source as before — it satisfied the OLD subtask, not the new one.
    let second = seed_additional_submission(
        &db.pool,
        &storage,
        &seeded,
        "import sys\nprint(sys.stdin.read().strip())",
    )
    .await;
    let outcome = process_submission(&db.pool, &test_config(storage.clone()), second)
        .await
        .unwrap();
    assert!(outcome.scored);
    assert_eq!(
        outcome.aggregate_pct, 0.0,
        "the pre-edit source must now fail against the new subtask"
    );
    let second_results = fetch_results(&db.pool, second).await;
    assert_eq!(second_results.len(), 1);
    assert_eq!(second_results[0].verdict, "wrong_answer");
    assert!(
        second_results[0].is_current,
        "judged against the CURRENT set"
    );
    assert_ne!(second_results[0].subtask_id, old_subtask_id);

    // A source that satisfies the NEW expectation scores 100.
    let third = seed_additional_submission(&db.pool, &storage, &seeded, "print('hello-v2')").await;
    let outcome = process_submission(&db.pool, &test_config(storage), third)
        .await
        .unwrap();
    assert!(outcome.scored);
    assert!(
        (outcome.aggregate_pct - 100.0).abs() < 0.5,
        "the new source must score 100 against the new subtask, got {}",
        outcome.aggregate_pct
    );
    let third_results = fetch_results(&db.pool, third).await;
    assert_eq!(third_results[0].verdict, "correct");
    assert!(third_results[0].is_current);

    db.cleanup().await;
}
