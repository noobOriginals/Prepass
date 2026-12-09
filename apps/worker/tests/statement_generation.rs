//! Phase 23 acceptance tests: the test-generator pipeline — the worker side
//! of `generate_statement_tests` jobs (generate + stress).
//!
//! Gating (mirrors the existing suites, tests/common/mod.rs):
//!   - the real-judging tests need `PREPASS_RUN_DOCKER_TESTS=1` + a daemon
//!     + `make test-judging`;
//!   - the failure-path + recovery tests need only Postgres (+ Redis for
//!     the recovery ones) — they run in `make test` too (and skip with a
//!     message when either is missing);
//!   - all of them use a throwaway Postgres + unique test queue keys.
//!
//! The jobs themselves are enqueued by the API (covered in
//! apps/api/tests/generation.rs); these tests drive the worker's processing
//! entry point directly — the same pattern the validation tests use.

mod common;

use common::{failing_docker_shim, sandbox_available, storage_tmpdir, unique_queue_key, TestDb};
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

struct GenSeed {
    statement_id: Uuid,
    generation_id: Uuid,
}

/// Insert user, statement (with the generator fields + reference solutions)
/// and a `running` generation row (what the API's POST creates before the
/// enqueue). Generation does NOT need subtasks: the pipeline never reads
/// them — candidates return into the FORM, not the statement.
async fn seed_generation(
    pool: &sqlx::PgPool,
    generator_source: Option<&str>,
    generator_args: Option<serde_json::Value>,
    solutions: serde_json::Value,
    kind: &str,
    seed_count: i32,
    stress_solution_index: Option<i32>,
) -> GenSeed {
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
         author_id, reference_solutions, generator_source, generator_args) \
         VALUES ($1, 'Test', 'test statement', 'python', 'stdin', 'user_uploaded', 'published', \
         $2, $3, $4, $5) RETURNING id",
    )
    .bind(format!(
        "generation-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    ))
    .bind(user_id)
    .bind(solutions)
    .bind(generator_source)
    .bind(generator_args)
    .fetch_one(pool)
    .await
    .expect("insert statement");

    let generation_id: Uuid = sqlx::query_scalar(
        "INSERT INTO statement_generations (statement_id, kind, status, seed_count, \
         stress_solution_index, requested_by) \
         VALUES ($1, $2::statement_generation_kind, 'running', $3, $4, $5) RETURNING id",
    )
    .bind(statement_id)
    .bind(kind)
    .bind(seed_count)
    .bind(stress_solution_index)
    .bind(user_id)
    .fetch_one(pool)
    .await
    .expect("insert generation row");

    GenSeed {
        statement_id,
        generation_id,
    }
}

/// Read the generation row back: (status, detail, result, completed_at).
/// detail/result are NULLABLE (null while running).
async fn generation_row(
    pool: &sqlx::PgPool,
    id: Uuid,
) -> (
    String,
    Option<serde_json::Value>,
    Option<serde_json::Value>,
    Option<chrono::DateTime<chrono::Utc>>,
) {
    sqlx::query_as(
        "SELECT status::text, detail, result, completed_at FROM statement_generations WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .expect("fetch generation row")
}

/// The deterministic test generator: prints (seed + 1) — optionally scaled
/// by the `multiplier` from the args file (argv[2]) when present. Pins BOTH
/// argv contracts (seed + the staged args JSON file).
const GEN_SEED_PLUS_ONE: &str = r#"import json
import sys

seed = int(sys.argv[1])
value = seed + 1
if len(sys.argv) > 2:
    with open(sys.argv[2]) as f:
        args = json.load(f)
    value = value * args.get("multiplier", 1)
print(value)
"#;

/// The matching reference solution: doubles the input.
const SOLVE_DOUBLE: &str = "print(int(input()) * 2)\n";

// ---------------------------------------------------------------------------
// 1. Real judging — generate: per-seed runs + expected outputs via the
//    reference solutions (argv seed + argv[2] args file pinned)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn generation_runs_the_generator_per_seed_and_computes_expected_outputs() {
    if !sandbox_available() {
        eprintln!(
            "skipping generation_runs_the_generator_per_seed_and_computes_expected_outputs (no sandbox)"
        );
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping (no DATABASE_URL)");
        return;
    };

    // 3 seeds, the args file scaling by 2: inputs are (seed+1)*2 = 2, 4, 6;
    // the doubling reference solution yields expected 4, 8, 12.
    let seed = seed_generation(
        &db.pool,
        Some(GEN_SEED_PLUS_ONE),
        Some(serde_json::json!({ "multiplier": 2 })),
        serde_json::json!([{ "language": "python", "source": SOLVE_DOUBLE }]),
        "generate",
        3,
        None,
    )
    .await;

    let config = std::sync::Arc::new(base_config(
        std::env::var("REDIS_URL").unwrap_or_default(),
        unique_queue_key("genpass"),
        &storage_tmpdir(),
    ));
    let outcome = prepass_worker::generation::process_generation(
        &db.pool,
        &config,
        seed.statement_id,
        seed.generation_id,
        1,
    )
    .await
    .expect("generation must run");

    assert_eq!(
        outcome.status,
        prepass_worker::models::GenerationStatus::Completed
    );
    assert_eq!(outcome.candidate_count, 3);

    let (status, detail, result, completed_at) = generation_row(&db.pool, seed.generation_id).await;
    assert_eq!(status, "completed");
    assert!(completed_at.is_some(), "completed_at must be set");
    assert!(detail.expect("detail is set")["reason"].is_null());

    let result = result.expect("result is set on completion");
    assert_eq!(result["candidate_count"], 3);
    let seeds = result["seeds"].as_array().expect("seeds array");
    assert_eq!(seeds.len(), 3);
    for (i, s) in seeds.iter().enumerate() {
        assert_eq!(s["seed"], i as i64);
        assert_eq!(s["status"], "ok", "seed {i}: {s}");
        assert_eq!(s["generator_exit_code"], 0);
        // The input is (seed+1)*multiplier; the expected output is double
        // the input (the reference solution's stdout). stdout is captured
        // FAITHFULLY (the trailing newline print() appends included — the
        // author reviews the candidates), so parse trimmed.
        let input: i64 = s["input"]
            .as_str()
            .unwrap()
            .trim()
            .parse()
            .expect("input parses");
        let expected: i64 = s["expected_output"]
            .as_str()
            .unwrap()
            .trim()
            .parse()
            .expect("expected parses");
        assert_eq!(input, (i as i64 + 1) * 2, "seed {i} input");
        assert_eq!(expected, input * 2, "seed {i} expected output");
        // Per-seed metadata: the solution's run (ok + timing).
        let runs = s["solutions"].as_array().expect("solutions array");
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0]["solution_index"], 0);
        assert_eq!(runs[0]["language"], "python");
        assert_eq!(runs[0]["ok"], true);
        assert!(runs[0]["time_ms"].as_i64().unwrap() >= 0);
    }
    // The generate shape carries no cases/summary.
    assert!(result["cases"].is_null());
    assert!(result["summary"].is_null());

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 2. Real judging — partial results: a crashing seed fails with a reason,
//    the other seeds still produce candidates (the job completes)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn generation_completes_with_partial_results_when_a_seed_fails() {
    if !sandbox_available() {
        eprintln!(
            "skipping generation_completes_with_partial_results_when_a_seed_fails (no sandbox)"
        );
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping (no DATABASE_URL)");
        return;
    };

    // The generator crashes on seed 1 (exit 3); seeds 0 and 2 are fine.
    let crash_on_seed =
        "import sys\nseed = int(sys.argv[1])\nif seed == 1:\n    sys.exit(3)\nprint(seed + 1)\n";
    let seed = seed_generation(
        &db.pool,
        Some(crash_on_seed),
        None,
        serde_json::json!([{ "language": "python", "source": SOLVE_DOUBLE }]),
        "generate",
        3,
        None,
    )
    .await;

    let config = std::sync::Arc::new(base_config(
        std::env::var("REDIS_URL").unwrap_or_default(),
        unique_queue_key("genpartial"),
        &storage_tmpdir(),
    ));
    let outcome = prepass_worker::generation::process_generation(
        &db.pool,
        &config,
        seed.statement_id,
        seed.generation_id,
        1,
    )
    .await
    .expect("the job completes with partial results");

    assert_eq!(
        outcome.status,
        prepass_worker::models::GenerationStatus::Completed
    );
    assert_eq!(outcome.candidate_count, 2);

    let (status, _detail, result, _completed) = generation_row(&db.pool, seed.generation_id).await;
    assert_eq!(status, "completed");
    let result = result.expect("result is set");
    let seeds = result["seeds"].as_array().expect("seeds array");
    assert_eq!(seeds.len(), 3);

    // Seed 1: failed with the crash reason + the exit code; no input.
    let failed = &seeds[1];
    assert_eq!(failed["seed"], 1);
    assert_eq!(failed["status"], "failed");
    assert!(failed["reason"]
        .as_str()
        .expect("failure reason")
        .contains("exited with code 3"));
    assert_eq!(failed["generator_exit_code"], 3);
    assert!(failed["input"].is_null());
    assert!(failed["expected_output"].is_null());
    assert!(failed["solutions"].as_array().unwrap().is_empty());

    // Seeds 0 and 2: ok candidates (stdout captured faithfully — the
    // trailing newline print() appends is part of the input/expected).
    assert_eq!(seeds[0]["status"], "ok");
    assert_eq!(seeds[0]["input"], "1\n");
    assert_eq!(seeds[0]["expected_output"], "2\n");
    assert_eq!(seeds[2]["status"], "ok");
    assert_eq!(seeds[2]["input"], "3\n");
    assert_eq!(seeds[2]["expected_output"], "6\n");

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 3. Real judging — disagreement: reference solutions that disagree fail
//    every seed (the expected output must be unambiguous) → the job FAILS
// ---------------------------------------------------------------------------

#[tokio::test]
async fn generation_fails_seeds_where_reference_solutions_disagree() {
    if !sandbox_available() {
        eprintln!(
            "skipping generation_fails_seeds_where_reference_solutions_disagree (no sandbox)"
        );
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping (no DATABASE_URL)");
        return;
    };

    // Solution A doubles, solution B triples — they disagree on every
    // input. Every seed fails → the job fails (no usable case).
    let seed = seed_generation(
        &db.pool,
        Some(GEN_SEED_PLUS_ONE),
        None,
        serde_json::json!([
            { "language": "python", "source": SOLVE_DOUBLE },
            { "language": "python", "source": "print(int(input()) * 3)\n" }
        ]),
        "generate",
        2,
        None,
    )
    .await;

    let config = std::sync::Arc::new(base_config(
        std::env::var("REDIS_URL").unwrap_or_default(),
        unique_queue_key("gendisagree"),
        &storage_tmpdir(),
    ));
    let outcome = prepass_worker::generation::process_generation(
        &db.pool,
        &config,
        seed.statement_id,
        seed.generation_id,
        1,
    )
    .await
    .expect("the job runs (and fails every seed)");

    assert_eq!(
        outcome.status,
        prepass_worker::models::GenerationStatus::Failed
    );
    assert_eq!(outcome.candidate_count, 0);

    let (status, detail, result, _completed) = generation_row(&db.pool, seed.generation_id).await;
    assert_eq!(status, "failed");
    let detail = detail.expect("detail is set");
    assert!(detail["reason"]
        .as_str()
        .expect("failure reason")
        .contains("no seed produced a usable case"));
    let result = result.expect("result is set");
    let seeds = result["seeds"].as_array().expect("seeds array");
    assert_eq!(seeds.len(), 2);
    for s in seeds {
        assert_eq!(s["status"], "failed");
        assert!(s["reason"]
            .as_str()
            .expect("seed reason")
            .contains("disagree"));
        // The per-solution runs are recorded (both ran cleanly — they just
        // disagree).
        assert_eq!(s["solutions"].as_array().unwrap().len(), 2);
    }

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 4. Real judging — all seeds fail (a crashing generator) → the job FAILS
//    with the per-seed reasons
// ---------------------------------------------------------------------------

#[tokio::test]
async fn generation_fails_the_job_when_every_seed_fails() {
    if !sandbox_available() {
        eprintln!("skipping generation_fails_the_job_when_every_seed_fails (no sandbox)");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping (no DATABASE_URL)");
        return;
    };

    // A generator that always crashes.
    let seed = seed_generation(
        &db.pool,
        Some("import sys\nsys.exit(7)\n"),
        None,
        serde_json::json!([{ "language": "python", "source": SOLVE_DOUBLE }]),
        "generate",
        2,
        None,
    )
    .await;

    let config = std::sync::Arc::new(base_config(
        std::env::var("REDIS_URL").unwrap_or_default(),
        unique_queue_key("genallfail"),
        &storage_tmpdir(),
    ));
    let outcome = prepass_worker::generation::process_generation(
        &db.pool,
        &config,
        seed.statement_id,
        seed.generation_id,
        1,
    )
    .await
    .expect("the job runs (and fails every seed)");

    assert_eq!(
        outcome.status,
        prepass_worker::models::GenerationStatus::Failed
    );
    assert_eq!(outcome.candidate_count, 0);

    let (status, _detail, result, _completed) = generation_row(&db.pool, seed.generation_id).await;
    assert_eq!(status, "failed");
    let result = result.expect("result is set");
    let seeds = result["seeds"].as_array().expect("seeds array");
    assert_eq!(seeds.len(), 2);
    for s in seeds {
        assert_eq!(s["status"], "failed");
        assert!(s["reason"].as_str().unwrap().contains("exited with code 7"));
    }

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 5. Real judging — a generator TIMEOUT fails the seed (the budget backstop)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn generation_fails_a_seed_whose_generator_times_out() {
    if !sandbox_available() {
        eprintln!("skipping generation_fails_a_seed_whose_generator_times_out (no sandbox)");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping (no DATABASE_URL)");
        return;
    };

    let seed = seed_generation(
        &db.pool,
        Some("import time\nimport sys\nseed = int(sys.argv[1])\nif seed == 0:\n    time.sleep(30)\nprint(seed + 1)\n"),
        None,
        serde_json::json!([{ "language": "python", "source": SOLVE_DOUBLE }]),
        "generate",
        2,
        None,
    )
    .await;

    // A tight generator budget so the test stays fast (the timeout is the
    // kill-deadline backstop: budget + JUDGE_KILL_GRACE_MS).
    let mut config = base_config(
        std::env::var("REDIS_URL").unwrap_or_default(),
        unique_queue_key("gentimeout"),
        &storage_tmpdir(),
    );
    config.generator_time_limit_ms = 1_000;
    let config = std::sync::Arc::new(config);

    let outcome = prepass_worker::generation::process_generation(
        &db.pool,
        &config,
        seed.statement_id,
        seed.generation_id,
        1,
    )
    .await
    .expect("the job completes with the timed-out seed failed");

    // Seed 0 timed out, seed 1 produced a candidate → completed with
    // partial results.
    assert_eq!(
        outcome.status,
        prepass_worker::models::GenerationStatus::Completed
    );
    assert_eq!(outcome.candidate_count, 1);

    let (_status, _detail, result, _completed) = generation_row(&db.pool, seed.generation_id).await;
    let result = result.expect("result is set");
    let seeds = result["seeds"].as_array().expect("seeds array");
    assert_eq!(seeds[0]["status"], "failed");
    assert!(seeds[0]["reason"].as_str().unwrap().contains("timed out"));
    assert_eq!(seeds[1]["status"], "ok");

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 6. Real judging — stress: the selected solution judged against every
//    generated case (per-case pass/fail + summary). A deterministic correct
//    solution passes every case.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn stress_test_passes_every_case_for_a_correct_solution() {
    if !sandbox_available() {
        eprintln!("skipping stress_test_passes_every_case_for_a_correct_solution (no sandbox)");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping (no DATABASE_URL)");
        return;
    };

    let seed = seed_generation(
        &db.pool,
        Some(GEN_SEED_PLUS_ONE),
        None,
        serde_json::json!([{ "language": "python", "source": SOLVE_DOUBLE }]),
        "stress",
        3,
        Some(0),
    )
    .await;

    let config = std::sync::Arc::new(base_config(
        std::env::var("REDIS_URL").unwrap_or_default(),
        unique_queue_key("stresspass"),
        &storage_tmpdir(),
    ));
    let outcome = prepass_worker::generation::process_generation(
        &db.pool,
        &config,
        seed.statement_id,
        seed.generation_id,
        1,
    )
    .await
    .expect("the stress run must run");

    assert_eq!(
        outcome.status,
        prepass_worker::models::GenerationStatus::Completed
    );
    assert_eq!(outcome.candidate_count, 3);

    let (status, _detail, result, _completed) = generation_row(&db.pool, seed.generation_id).await;
    assert_eq!(status, "completed");
    let result = result.expect("result is set");

    let cases = result["cases"].as_array().expect("cases array");
    assert_eq!(cases.len(), 3);
    for (i, c) in cases.iter().enumerate() {
        assert_eq!(c["seed"], i as i64);
        assert_eq!(c["status"], "pass", "case {i}: {c}");
        assert!(c["time_ms"].as_i64().unwrap() >= 0);
    }
    let summary = &result["summary"];
    assert_eq!(summary["total"], 3);
    assert_eq!(summary["passed"], 3);
    assert_eq!(summary["failed"], 0);

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 7. Real judging — stress catches NONDETERMINISM: a solution whose fresh
//    re-judge run differs from the expected-computing run fails the cases
//    (the report's whole point — "reliably" solves).
// ---------------------------------------------------------------------------

#[tokio::test]
async fn stress_test_fails_cases_for_a_nondeterministic_solution() {
    if !sandbox_available() {
        eprintln!("skipping stress_test_fails_cases_for_a_nondeterministic_solution (no sandbox)");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping (no DATABASE_URL)");
        return;
    };

    // The single reference solution prints a fresh random number on every
    // run: generation computes the expected output from run 1; the stress
    // re-judge (run 2) almost surely differs → every case fails with an
    // output mismatch. (A collision has probability ~1e-9 per case.)
    let nondeterministic = "import random\nprint(random.randint(1, 1_000_000_000))\n";
    let seed = seed_generation(
        &db.pool,
        Some(GEN_SEED_PLUS_ONE),
        None,
        serde_json::json!([{ "language": "python", "source": nondeterministic }]),
        "stress",
        3,
        Some(0),
    )
    .await;

    let config = std::sync::Arc::new(base_config(
        std::env::var("REDIS_URL").unwrap_or_default(),
        unique_queue_key("stressflaky"),
        &storage_tmpdir(),
    ));
    let outcome = prepass_worker::generation::process_generation(
        &db.pool,
        &config,
        seed.statement_id,
        seed.generation_id,
        1,
    )
    .await
    .expect("the stress run must run");

    // The pipeline ran (candidates exist — the generation succeeded); the
    // REPORT is the outcome: failed cases.
    assert_eq!(
        outcome.status,
        prepass_worker::models::GenerationStatus::Completed
    );

    let (_status, _detail, result, _completed) = generation_row(&db.pool, seed.generation_id).await;
    let result = result.expect("result is set");
    let cases = result["cases"].as_array().expect("cases array");
    assert_eq!(cases.len(), 3);
    let failed = cases.iter().filter(|c| c["status"] == "fail").count();
    assert!(
        failed >= 2,
        "the nondeterministic solution must fail (nearly) every case: {cases:?}"
    );
    let summary = &result["summary"];
    assert_eq!(summary["total"], 3);
    assert_eq!(summary["passed"].as_i64().unwrap(), 3 - failed as i64);

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 8. The failure paths — a lost/failed generation job fails the row with a
//    reason (queue terminal-failure + the Phase 8 reaper), never a crash
// ---------------------------------------------------------------------------

#[tokio::test]
async fn lost_generation_job_fails_the_row_with_a_reason() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping lost_generation_job_fails_the_row_with_a_reason (no DATABASE_URL)");
        return;
    };

    let seed = seed_generation(
        &db.pool,
        Some(GEN_SEED_PLUS_ONE),
        None,
        serde_json::json!([{ "language": "python", "source": SOLVE_DOUBLE }]),
        "generate",
        2,
        None,
    )
    .await;

    // The queue's terminal-failure path (exhausted attempts / permanent
    // error): the row fails with the reason.
    let affected = prepass_worker::db::fail_generation_row(
        &db.pool,
        seed.generation_id,
        "generation could not complete: exhausted 3 attempts — docker daemon unreachable",
    )
    .await
    .expect("fail_generation_row");
    assert_eq!(affected, 1);

    let (status, detail, _result, completed) = generation_row(&db.pool, seed.generation_id).await;
    assert_eq!(status, "error");
    let detail = detail.expect("detail is set on error");
    assert!(detail["reason"]
        .as_str()
        .expect("error reason")
        .contains("exhausted 3 attempts"));
    assert!(completed.is_some());

    // The status guard: a terminal row is NOT clobbered by a duplicate
    // failure path (the documented double-processing overlap window).
    let affected_again =
        prepass_worker::db::fail_generation_row(&db.pool, seed.generation_id, "duplicate failure")
            .await
            .expect("fail_generation_row (guarded)");
    assert_eq!(affected_again, 0);

    // The Phase 8 reaper covers the queue-unaccounted class: a row stuck
    // in 'running' whose job was lost outside the processing list's reach.
    let seed2 = seed_generation(
        &db.pool,
        Some(GEN_SEED_PLUS_ONE),
        None,
        serde_json::json!([{ "language": "python", "source": SOLVE_DOUBLE }]),
        "generate",
        2,
        None,
    )
    .await;
    prepass_worker::queue::fail_stale_in_flight(&db.pool)
        .await
        .expect("reaper");
    let (status2, detail2, _ps2, _completed2) = generation_row(&db.pool, seed2.generation_id).await;
    assert_eq!(status2, "error");
    let detail2 = detail2.expect("detail is set on error");
    assert!(detail2["reason"]
        .as_str()
        .expect("reaper reason")
        .contains("worker restarted"));

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 9. Queue recovery — the generation job type survives a worker restart:
//    requeued with the type + BOTH ids preserved; exhausted → the row fails
// ---------------------------------------------------------------------------

#[tokio::test]
async fn generation_job_recovery_preserves_the_type_and_fails_when_exhausted() {
    let Some(db) = TestDb::new().await else {
        eprintln!(
            "skipping generation_job_recovery_preserves_the_type_and_fails_when_exhausted (no DATABASE_URL)"
        );
        return;
    };
    let Some(redis_url) = std::env::var("REDIS_URL").ok().filter(|s| !s.is_empty()) else {
        eprintln!("skipping (no reachable REDIS_URL)");
        return;
    };
    let Some(mut conn) = common::test_redis().await else {
        eprintln!("skipping (no reachable REDIS_URL)");
        return;
    };

    // --- requeue path: a claimed-but-never-acked generation job (the
    // worker died mid-job) comes back with the TYPE preserved, BOTH ids
    // preserved, and the attempt bumped. The row stays 'running' — the
    // requeued job finalizes ITS OWN row when it runs.
    let seed = seed_generation(
        &db.pool,
        Some(GEN_SEED_PLUS_ONE),
        None,
        serde_json::json!([{ "language": "python", "source": SOLVE_DOUBLE }]),
        "generate",
        2,
        None,
    )
    .await;

    let queue = unique_queue_key("genrec");
    let processing = prepass_worker::queue::processing_key(&queue);
    let raw = serde_json::json!({
        "job_type": "generate_statement_tests",
        "generate_statement_id": seed.statement_id.to_string(),
        "generate_row_id": seed.generation_id.to_string(),
    })
    .to_string();
    let _: () = conn.lpush(&processing, raw.clone()).await.unwrap();

    let config = base_config(redis_url.clone(), queue.clone(), &storage_tmpdir());
    prepass_worker::queue::recover_processing_queue(&config, &mut conn, &db.pool)
        .await
        .expect("recovery");

    let requeued: Vec<String> = conn.lrange(&queue, 0, -1).await.unwrap();
    assert_eq!(requeued.len(), 1, "the job must be requeued: {requeued:?}");
    // Canonical serialization: the type + BOTH ids preserved + attempt
    // bumped to 2.
    let expected = format!(
        r#"{{"job_type":"generate_statement_tests","generate_statement_id":"{}","generate_row_id":"{}","attempt":2}}"#,
        seed.statement_id, seed.generation_id
    );
    assert_eq!(requeued[0], expected);
    // The row is untouched (still running — the requeued job owns it).
    let (status, _, _, _) = generation_row(&db.pool, seed.generation_id).await;
    assert_eq!(status, "running");

    // --- exhausted path: attempt == JUDGE_MAX_ATTEMPTS → the row fails
    // with a reason naming the attempts (a lost generation job never
    // crashes the worker, never stays 'running' forever).
    let seed2 = seed_generation(
        &db.pool,
        Some(GEN_SEED_PLUS_ONE),
        None,
        serde_json::json!([{ "language": "python", "source": SOLVE_DOUBLE }]),
        "generate",
        2,
        None,
    )
    .await;
    let raw2 = serde_json::json!({
        "job_type": "generate_statement_tests",
        "generate_statement_id": seed2.statement_id.to_string(),
        "generate_row_id": seed2.generation_id.to_string(),
        "attempt": 3,
    })
    .to_string();
    let _: () = conn.lpush(&processing, raw2).await.unwrap();

    prepass_worker::queue::recover_processing_queue(&config, &mut conn, &db.pool)
        .await
        .expect("recovery");

    let (status2, detail2, _result2, completed2) =
        generation_row(&db.pool, seed2.generation_id).await;
    assert_eq!(status2, "error");
    let detail2 = detail2.expect("detail is set on error");
    assert!(detail2["reason"]
        .as_str()
        .expect("exhausted reason")
        .contains("exhausted 3 attempts"));
    assert!(completed2.is_some());

    // Clean the test keys.
    let _: () = conn.del(&queue).await.unwrap();
    let _: () = conn.del(&processing).await.unwrap();

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 10. The transient-requeue rule — EVERY seed failing on a TRANSIENT infra
//     fault returns a transient error (the queue requeues; the row stays
//     'running' for the retry), NOT a terminal failure. Pinned with the
//     failing-docker-shim (no real daemon needed — like the queue_recovery
//     retry tests, this runs under `make test` too): a Python reference
//     solution skips the compile container, so the shim's failing `run`
//     lands on the per-seed GENERATOR runs — the seed loop's requeue
//     decision (generation.rs: all-failed + a transient seen → Err) is the
//     code under test.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn generation_requeues_when_every_seed_fails_transiently() {
    let Some(db) = TestDb::new().await else {
        eprintln!(
            "skipping generation_requeues_when_every_seed_fails_transiently (no DATABASE_URL)"
        );
        return;
    };

    // A generate run (2 seeds) with a Python statement + a Python reference
    // solution (no compile container — the shim's failure hits the generator
    // runs). The shim fails EVERY `docker run` (exit 125 → SandboxError::
    // Spawn → JudgeError::Sandbox → transient), so every seed fails on a
    // transient infrastructure fault.
    let seed = seed_generation(
        &db.pool,
        Some(GEN_SEED_PLUS_ONE),
        None,
        serde_json::json!([{ "language": "python", "source": SOLVE_DOUBLE }]),
        "generate",
        2,
        None,
    )
    .await;

    let storage = storage_tmpdir();
    let mut config = base_config(
        std::env::var("REDIS_URL").unwrap_or_default(),
        unique_queue_key("genrequeue"),
        &storage,
    );
    config.docker_bin = failing_docker_shim().to_string_lossy().into_owned();
    let config = std::sync::Arc::new(config);

    let outcome = prepass_worker::generation::process_generation(
        &db.pool,
        &config,
        seed.statement_id,
        seed.generation_id,
        1,
    )
    .await;

    // The job must return a TRANSIENT error (the queue requeues it) — never
    // a terminal success/failure finalize.
    let err = outcome.expect_err("every seed failed transiently — the job must requeue");
    assert!(
        err.is_transient(),
        "the all-seeds-failed + transient combination must be transient (requeue): {err:?}"
    );

    // The row stays 'running' — the requeued job (or the exhaustion/reaper
    // paths) finalizes it, not this attempt.
    let (status, detail, result, completed) = generation_row(&db.pool, seed.generation_id).await;
    assert_eq!(
        status, "running",
        "a transient requeue must NOT finalize the row (detail: {detail:?})"
    );
    assert!(detail.is_none(), "detail stays NULL while running");
    assert!(result.is_none(), "result stays NULL while running");
    assert!(completed.is_none(), "completed_at stays NULL while running");

    db.cleanup().await;
}
