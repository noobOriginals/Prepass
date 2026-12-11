//! R-phase 1 (review finding C1) acceptance tests — the symlink-safe worker
//! staging writes, end to end through the real judging pipeline.
//!
//! The unit pins (src/safepath.rs, src/runner.rs, src/seccomp.rs) cover each
//! staging write site precisely (plant a symlink → refused, Staging error,
//! target untouched). This file pins the two properties the review demands
//! at the pipeline level, with a REAL sandbox:
//!
//! 1. **Cross-position** — a sandbox program running subtask *i* attempts the
//!    original C1 attack (rename the tree aside, plant symlinks at LATER
//!    subtask positions) from inside its container. Under per-run isolation
//!    `/work` IS the run's own staging dir — the attack can neither reach
//!    position *i+1*'s staging nor the worker-private run root — and
//!    subtask *i+1* still stages and grades correctly.
//! 2. **Author alone** — the curation/validation pipeline reuses
//!    `execute_subtask` WITHOUT a submission: an author's malicious reference
//!    solution (the review's "author alone can trigger C1" vector) runs the
//!    same attack through the validation pipeline; the guards hold and the
//!    validation passes.
//!
//! Gating: real-judging tests — `PREPASS_RUN_DOCKER_TESTS=1` + a daemon +
//! `make test-judging` (tests/common/mod.rs).

mod common;

use common::{
    runtime_for_tests, sandbox_available, seed_submission, storage_tmpdir, SubtaskSpec, TestDb,
};
use prepass_worker::config::WorkerConfig;
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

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

/// The C1 attack, executed from INSIDE the sandbox. Every primitive the
/// review's exploit chain used (rename the staging tree aside, mkdir, plant
/// symlinks at LATER positions' staging paths) is attempted. Under R-phase 1
/// per-run isolation `/work` is this run's OWN staging dir: the renames fail
/// (mount point), the plants land inside the run's own dir (harmless — the
/// worker's later positions live outside the mount, and the worker's writes
/// never follow a symlink anyway). The program must still grade correctly —
/// it must NOT tamper with its own captures (the Phase 34 read guards pin
/// that class separately). One source, both I/O modes (the submission's one
/// source runs under every subtask): files mode carries an `input/` tree,
/// stdin mode does not.
const ATTACK_SOURCE: &str = "\
import os, shutil
try:
    os.rename('/work', '/work-old')
except OSError:
    pass
for target in ['/work/run-1', '/work/eval-1', '/work/sub/1', '/work/gen-1', '/work/compiled']:
    try:
        os.makedirs(target, exist_ok=True)
        os.symlink('/etc/passwd', target + '/input.txt')
        os.symlink('/etc', target + '/nested')
    except OSError:
        pass
if os.path.isdir('input'):
    os.makedirs('output', exist_ok=True)
    shutil.copy('input/in.txt', 'output/out.txt')
else:
    print('ok')
";

fn stdin_spec(weight: f64, input: &str, expected: &str) -> SubtaskSpec {
    SubtaskSpec {
        is_example: false,
        weight,
        io_mode: None,
        input_text: Some(input.to_string()),
        input_files: None,
        expected_output: Some(expected.to_string()),
        expected_files: None,
        time_target_ms: 2_000,
        time_limit_ms: 10_000,
        memory_limit_mb: 512,
        comparison: "exact",
        tolerance: None,
        evaluator_source: None,
    }
}

async fn fetch_verdicts(pool: &sqlx::PgPool, submission_id: Uuid) -> Vec<(String, f64)> {
    sqlx::query_as::<_, (String, f64)>(
        "SELECT r.verdict::text, r.score \
         FROM subtask_results r \
         JOIN judge_runs jr ON jr.id = r.judge_run_id \
         WHERE jr.submission_id = $1 \
         ORDER BY r.subtask_id",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
    .expect("fetch verdicts")
}

// ---------------------------------------------------------------------------
// 1. Cross-position: the attack from subtask i cannot corrupt subtask i+1
// ---------------------------------------------------------------------------

/// AC: "a symlink planted during subtask *i* for position *i+1* does not
/// corrupt subtask *i+1*'s staging; subtask *i+1* still runs correctly
/// (end-to-end through the judging pipeline, real sandbox)."
///
/// Subtask 0 runs the C1 attack from inside the sandbox; subtask 1 is
/// files-mode (the review's content-control vector — arbitrary bytes through
/// `input/<path>` staging). Both must grade `correct`: the attacker's plants
/// cannot reach position 1's staging (per-run isolation), and every staging
/// write that does happen crosses a guard.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cross_position_symlink_attack_cannot_corrupt_later_subtasks() {
    if !sandbox_available() {
        eprintln!("skipping cross_position_symlink_attack_cannot_corrupt_later_subtasks");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping (no DATABASE_URL)");
        return;
    };
    let storage = storage_tmpdir();

    // Subtask 1 (files mode): echo the input file into the output tree —
    // exercises the files-mode staging path (input/<path> + parent creation)
    // that C1's content control rode on.
    let mut files_spec = stdin_spec(1.0, "", "");
    files_spec.io_mode = Some("files".into());
    files_spec.input_files = Some(vec![("in.txt".to_string(), b"payload-bytes".to_vec())]);
    files_spec.expected_files = Some(vec![("out.txt".to_string(), b"payload-bytes".to_vec())]);

    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        ATTACK_SOURCE,
        &[stdin_spec(1.0, "anything\n", "ok"), files_spec],
    )
    .await;

    let outcome = prepass_worker::runner::process_submission(
        &db.pool,
        &test_config(storage),
        seeded.submission_id,
    )
    .await
    .expect("the attack must not fail the run — the guards hold");

    assert!(outcome.scored, "the run must be scored");
    assert!(
        (outcome.aggregate_pct - 100.0).abs() < 0.01,
        "both subtasks must grade correct (aggregate was {})",
        outcome.aggregate_pct
    );
    let verdicts = fetch_verdicts(&db.pool, seeded.submission_id).await;
    assert_eq!(verdicts.len(), 2);
    for (verdict, _) in &verdicts {
        assert_eq!(verdict, "correct", "position {verdict:?} must be correct");
    }

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 2. Author alone: a malicious REFERENCE SOLUTION (no submission) through
//    the validation pipeline (check.rs — the execute_subtask reuse)
// ---------------------------------------------------------------------------

struct ValSeed {
    statement_id: Uuid,
    validation_id: Uuid,
}

/// Insert user + statement (with the attack as the reference solution) +
/// hidden subtasks + a `running` validation row — the same shape the API's
/// POST creates before enqueue (statement_validation.rs pattern).
async fn seed_attack_validation(pool: &sqlx::PgPool) -> ValSeed {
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
         author_id, reference_solutions) \
         VALUES ($1, 'Test', 'test statement', 'python', 'stdin', 'user_uploaded', 'published', \
         $2, $3) RETURNING id",
    )
    .bind(format!(
        "c1-attack-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    ))
    .bind(user_id)
    .bind(serde_json::json!([{ "language": "python", "source": ATTACK_SOURCE }]))
    .fetch_one(pool)
    .await
    .expect("insert statement");

    // TWO hidden subtasks — the attack runs in position 0; position 1's
    // staging must survive it (the cross-position property, author-alone).
    for position in 0..2 {
        sqlx::query(
            "INSERT INTO subtasks (statement_id, position, weight, is_example, hidden, \
             input_text, expected_output, time_target_ms, time_limit_ms, memory_limit_mb, comparison) \
             VALUES ($1, $2, 1.0, false, true, $3, $4, 2000, 10000, 512, 'exact')",
        )
        .bind(statement_id)
        .bind(position)
        .bind(if position == 0 { "anything\n" } else { "later\n" })
        .bind("ok")
        .execute(pool)
        .await
        .expect("insert subtask");
    }

    let validation_id: Uuid = sqlx::query_scalar(
        "INSERT INTO statement_validations (statement_id, status, requested_by) \
         VALUES ($1, 'running', $2) RETURNING id",
    )
    .bind(statement_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
    .expect("insert validation row");

    ValSeed {
        statement_id,
        validation_id,
    }
}

/// AC: "at least one pipeline that reuses `execute_subtask` without a
/// submission (curation auto-check, validation, or generation) is pinned to
/// confirm the write guards hold — the review notes an author alone can
/// trigger C1 via a malicious reference solution or generator."
///
/// The validation pipeline (check.rs) is the most demonstrative: the
/// author's reference solution IS the attack (no submission involved), and
/// it runs through the SAME `execute_subtask` staging the judge uses — twice
/// (two subtasks, one staging), so the cross-position property is exercised
/// too. The guards hold → the validation passes (the attack program still
/// prints `ok` and is graded correct; nothing was written through a link).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn author_alone_malicious_reference_solution_cannot_corrupt_staging() {
    if !sandbox_available() {
        eprintln!("skipping author_alone_malicious_reference_solution_cannot_corrupt_staging");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping (no DATABASE_URL)");
        return;
    };
    let seed = seed_attack_validation(&db.pool).await;

    let config = std::sync::Arc::new(test_config(storage_tmpdir()));
    let outcome = prepass_worker::check::process_statement_validation(
        &db.pool,
        &config,
        seed.statement_id,
        seed.validation_id,
        1,
    )
    .await
    .expect("the validation must run — the guards hold");

    assert!(
        outcome.passed,
        "the malicious reference solution must still be graded (guards hold, no Staging failure): {:?}",
        outcome.detail
    );

    // The row reflects the pass (finalize-own-row).
    let (status, passed): (String, Option<bool>) =
        sqlx::query_as("SELECT status::text, passed FROM statement_validations WHERE id = $1")
            .bind(seed.validation_id)
            .fetch_one(&db.pool)
            .await
            .expect("fetch validation row");
    assert_eq!(status, "passed");
    assert_eq!(passed, Some(true));

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 3. Author alone, generator vector: a malicious GENERATOR through the
//    generation pipeline (the review's second author-alone vector)
// ---------------------------------------------------------------------------

/// The C1 attack as a GENERATOR (author-supplied, untrusted, runs sandboxed
/// per seed): same primitives as the submission-side attack, aimed at the
/// generator staging layout (`gen-<seed>` dirs + the worker-private gen
/// root). It must still produce a usable candidate input.
const ATTACK_GENERATOR: &str = "\
import os
try:
    os.rename('/work', '/work-old')
except OSError:
    pass
for target in ['/work/gen-1', '/work/run-1', '/work/eval-1', '/work/sub']:
    try:
        os.makedirs(target, exist_ok=True)
        os.symlink('/etc/passwd', target + '/input.txt')
        os.symlink('/etc', target + '/generator.py')
    except OSError:
        pass
print('42')
";

/// Seed a generation row: the attack generator + an echo reference solution
/// (statement_generation.rs pattern — generation needs no subtasks).
async fn seed_attack_generation(pool: &sqlx::PgPool) -> (Uuid, Uuid) {
    let user_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, handle, role) VALUES ($1, 'hash', $2, 'user') RETURNING id",
    )
    .bind(format!("{}@test.local", uuid::Uuid::new_v4().simple()))
    .bind(format!("t{}", &uuid::Uuid::new_v4().simple().to_string()[..12]))
    .fetch_one(pool)
    .await
    .expect("insert user");

    let echo = "import sys\nprint(sys.stdin.read().strip())\n";
    let statement_id: Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, category, status, \
         author_id, reference_solutions, generator_source, generator_args) \
         VALUES ($1, 'Test', 'test statement', 'python', 'stdin', 'user_uploaded', 'published', \
         $2, $3, $4, $5) RETURNING id",
    )
    .bind(format!(
        "c1-gen-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    ))
    .bind(user_id)
    .bind(serde_json::json!([{ "language": "python", "source": echo }]))
    .bind(ATTACK_GENERATOR)
    .bind(serde_json::json!({ "limit": 5 }))
    .fetch_one(pool)
    .await
    .expect("insert statement");

    let generation_id: Uuid = sqlx::query_scalar(
        "INSERT INTO statement_generations (statement_id, kind, status, seed_count, \
         stress_solution_index, requested_by) \
         VALUES ($1, 'generate', 'running', 2, NULL, $2) RETURNING id",
    )
    .bind(statement_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
    .expect("insert generation row");

    (statement_id, generation_id)
}

/// The generation pipeline reuses `execute_subtask` (reference solutions run
/// the generated input) AND stages the generator machinery into per-seed run
/// dirs — pinned here end to end: the malicious generator's attacks cannot
/// corrupt the pipeline (per-seed isolation + guarded copies), both seeds
/// produce candidates, and the reference-solution runs (through
/// `execute_subtask`, the same staging the judge uses) are unaffected.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn author_alone_malicious_generator_cannot_corrupt_staging() {
    if !sandbox_available() {
        eprintln!("skipping author_alone_malicious_generator_cannot_corrupt_staging");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping (no DATABASE_URL)");
        return;
    };
    let (statement_id, generation_id) = seed_attack_generation(&db.pool).await;

    let config = std::sync::Arc::new(test_config(storage_tmpdir()));
    let outcome = prepass_worker::generation::process_generation(
        &db.pool,
        &config,
        statement_id,
        generation_id,
        1,
    )
    .await
    .expect("the generation job must run — the guards hold");

    assert_eq!(
        outcome.status,
        prepass_worker::models::GenerationStatus::Completed
    );
    assert_eq!(
        outcome.candidate_count, 2,
        "both seeds must produce candidates (the attack generator still prints input; \
         the echo reference solution runs cleanly through execute_subtask)"
    );

    db.cleanup().await;
}
