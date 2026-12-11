//! R-phase 4 acceptance test — review finding §M7: the worker judges a
//! submission with the language RECORDED ON THE SUBMISSION, not the
//! statement's CURRENT (author-editable) language.
//!
//! The attack (report §M7): `SubmissionRecord.language` was loaded but
//! never used — the submission path staged/compiled/ran against
//! `statement.language`, which the author can EDIT via PUT while
//! submissions sit in the queue (realistic with `WORKER_CONCURRENCY=1` + a
//! backlog). Queued submissions then ran under the NEW language's pipeline
//! (e.g. a `.py` source staged as `solution.cpp` and compiled with g++) →
//! silent result corruption, no version pinning.
//!
//! The fix (plan phase 4): the submission path stages/compiles/runs
//! against `submission.language` — the language the source was actually
//! written in. io_mode stays resolved per-subtask/statement exactly as
//! before (`st.io_mode.unwrap_or(statement.io_mode)`) — the worker's
//! `SubmissionRecord` carries no io_mode and M7 is language-only. The
//! author-alone pipelines (check.rs / generation.rs) keep using
//! `statement.language` — they check the statement's OWN solutions.
//!
//! Pin: seed a PYTHON submission, then edit the statement's language to
//! `cpp` (simulating the author's PUT while the submission is queued), then
//! judge. The judge must use the RECORDED language → the python source
//! stages as `solution.py`, runs under python3, verdict `correct`. Pre-fix
//! the judge would have staged it as `solution.cpp`, compiled with g++ →
//! compile failure → `scored: false` / verdict `compile_error`.

mod common;

use common::{
    runtime_for_tests, sandbox_available, seed_submission, storage_tmpdir, SubtaskSpec, TestDb,
};
use prepass_worker::config::WorkerConfig;
use prepass_worker::runner::process_submission_with_attempt;
use uuid::Uuid;

// Same shape as the config helper in timing.rs (each integration-test file
// is its own crate; the helper is not shareable from there).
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
}

async fn fetch_results(pool: &sqlx::PgPool, submission_id: Uuid) -> Vec<ResultRow> {
    sqlx::query_as::<_, ResultRow>(
        "SELECT r.verdict::text AS verdict, r.score \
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn statement_language_edited_while_queued_is_not_used_for_judging() {
    if !sandbox_available() {
        eprintln!("skipping statement_language_edited_while_queued_is_not_used_for_judging");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!(
            "skipping statement_language_edited_while_queued_is_not_used_for_judging (no DATABASE_URL)"
        );
        return;
    };

    let storage = storage_tmpdir();
    // A python submission against a python statement — both recorded
    // languages match at seed time. Generous target/limit so slow-runtime
    // startup can never turn the run into a TLE.
    let source = "print('ok')\n";
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        source,
        &[spec(1.0, "ok", 2_000, 8_000)],
    )
    .await;

    // The author edits the statement's language WHILE the submission sits
    // queued (PUT /api/statements/:id allows it — report §M7). The
    // submission's OWN recorded language stays `python`.
    sqlx::query("UPDATE statements SET language = 'cpp' WHERE id = $1")
        .bind(seeded.statement_id)
        .execute(&db.pool)
        .await
        .expect("edit statement language");

    let outcome = process_submission_with_attempt(
        &db.pool,
        &test_config(storage.clone(), 1_000),
        seeded.submission_id,
        1,
    )
    .await
    .expect("the run must score, not error");

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results.len(), 1);
    let r = &results[0];
    // Pre-fix: the judge would have staged the python source as
    // `solution.cpp` and compiled it with g++ → compile failure →
    // `scored: false` and a `compile_error` verdict row. Judged under the
    // RECORDED language (python), the source stages as `solution.py`, runs
    // under python3, and scores — the staged filename + toolchain matching
    // the source is implied by the run succeeding at all.
    assert!(
        outcome.scored,
        "the submission must be judged under its RECORDED language, not \
         compile-failed under the statement's edited language: {r:?}"
    );
    assert_eq!(
        r.verdict, "correct",
        "judged under the recorded language (python): {r:?}"
    );
    assert!(r.score > 0.0, "a correct fast run scores: {r:?}");

    db.cleanup().await;
    let _ = std::fs::remove_dir_all(&storage);
}
