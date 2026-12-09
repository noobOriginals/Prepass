//! Phase 20 acceptance tests: the on-demand statement validation — the
//! worker side of `validate_statement_id` jobs.
//!
//! Gating (mirrors the existing suites, tests/common/mod.rs):
//!   - the real-judging tests (1-3) need `PREPASS_RUN_DOCKER_TESTS=1` + a
//!     daemon + `make test-judging`;
//!   - the failure-path + recovery tests (4-6) need only Postgres (+ Redis
//!     for the recovery ones) — they run in `make test` too (and skip with
//!     a message when either is missing);
//!   - all of them use a throwaway Postgres + unique test queue keys.
//!
//! The jobs themselves are enqueued by the API (covered in
//! apps/api/tests/validation.rs); these tests drive the worker's processing
//! entry points directly — the same pattern the curation auto-check tests
//! use.

mod common;

use common::{sandbox_available, storage_tmpdir, unique_queue_key, TestDb};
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

/// A validation subtask spec: (is_example, input, expected, target, limit).
struct VSubtask {
    is_example: bool,
    input: &'static str,
    expected: &'static str,
    target: i32,
    limit: i32,
}

struct Seed {
    statement_id: Uuid,
    validation_id: Uuid,
}

/// Insert user + statement (with reference solutions) + subtasks + a
/// `running` validation row (what the API's POST creates before the
/// enqueue). Returns the ids.
async fn seed_validation(
    pool: &sqlx::PgPool,
    solutions: serde_json::Value,
    subtasks: &[VSubtask],
) -> Seed {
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
        "validation-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    ))
    .bind(user_id)
    .bind(solutions)
    .fetch_one(pool)
    .await
    .expect("insert statement");

    for (i, st) in subtasks.iter().enumerate() {
        sqlx::query(
            "INSERT INTO subtasks (statement_id, position, weight, is_example, hidden, \
             input_text, expected_output, time_target_ms, time_limit_ms, memory_limit_mb, comparison) \
             VALUES ($1, $2, 1.0, $3, $4, $5, $6, $7, $8, 512, 'exact')",
        )
        .bind(statement_id)
        .bind(i as i32)
        .bind(st.is_example)
        .bind(!st.is_example)
        .bind(st.input)
        .bind(st.expected)
        .bind(st.target)
        .bind(st.limit)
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

    Seed {
        statement_id,
        validation_id,
    }
}

/// Read the validation row back: (status, passed, detail, per_subtask,
/// completed_at). detail/per_subtask are NULLABLE (null while running).
async fn validation_row(
    pool: &sqlx::PgPool,
    id: Uuid,
) -> (
    String,
    Option<bool>,
    Option<serde_json::Value>,
    Option<serde_json::Value>,
    Option<chrono::DateTime<chrono::Utc>>,
) {
    sqlx::query_as(
        "SELECT status::text, passed, detail, per_subtask, completed_at FROM statement_validations WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .expect("fetch validation row")
}

const ECHO: &str = "import sys\nprint(sys.stdin.read().strip())\n";

// ---------------------------------------------------------------------------
// 1. Real judging — passed + per-subtask reference timings (ALL subtasks,
//    the example included; ALL reference solutions — the auto-check parity)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn validation_runs_all_solutions_and_persists_per_subtask_timings() {
    if !sandbox_available() {
        eprintln!(
            "skipping validation_runs_all_solutions_and_persists_per_subtask_timings (no sandbox)"
        );
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping (no DATABASE_URL)");
        return;
    };

    // TWO identical reference solutions — the auto-check parity: every
    // solution runs (the curation auto-check has run all solutions since
    // Phase 6; validation consumes the same list the same way).
    let seed = seed_validation(
        &db.pool,
        serde_json::json!([
            { "language": "python", "source": ECHO },
            { "language": "python", "source": ECHO }
        ]),
        &[
            // Generous targets — the timing assertions below are about the
            // RECORD SHAPE, not the warning (test 3 covers that).
            VSubtask {
                is_example: true,
                input: "1\n",
                expected: "1\n",
                target: 2000,
                limit: 5000,
            },
            VSubtask {
                is_example: false,
                input: "2\n",
                expected: "2\n",
                target: 2000,
                limit: 5000,
            },
        ],
    )
    .await;

    let config = std::sync::Arc::new(base_config(
        std::env::var("REDIS_URL").unwrap_or_default(),
        unique_queue_key("valpass"),
        &storage_tmpdir(),
    ));
    let outcome = prepass_worker::check::process_statement_validation(
        &db.pool,
        &config,
        seed.statement_id,
        seed.validation_id,
        1,
    )
    .await
    .expect("validation must run");

    assert!(
        outcome.passed,
        "the echo solution must pass: {:?}",
        outcome.detail
    );

    let (status, passed, detail, per_subtask, completed_at) =
        validation_row(&db.pool, seed.validation_id).await;
    assert_eq!(status, "passed");
    assert_eq!(passed, Some(true));
    assert!(completed_at.is_some(), "completed_at must be set");
    let detail = detail.expect("detail is set on completion");
    let per_subtask = per_subtask.expect("per_subtask is set on completion");
    assert!(detail["failures"]
        .as_array()
        .expect("failures array")
        .is_empty());
    assert!(detail["reason"].is_null());

    // Per-subtask timings: BOTH subtasks (the example included — the spec
    // is explicit: ALL), each with BOTH solutions' runs.
    let entries = per_subtask.as_array().expect("per_subtask array");
    assert_eq!(entries.len(), 2, "every subtask gets an entry");
    assert_eq!(entries[0]["position"], 0);
    assert_eq!(entries[0]["is_example"], true);
    assert_eq!(entries[1]["is_example"], false);
    for entry in entries {
        let results = entry["results"].as_array().expect("results array");
        assert_eq!(results.len(), 2, "every solution runs (auto-check parity)");
        for r in results {
            assert_eq!(r["verdict"], "correct");
            assert!(
                r["time_ms"].as_i64().is_some(),
                "the reference timing is recorded"
            );
            assert_eq!(r["exceeds_time_target"], false);
            assert!(r["memory_kb"].as_i64().is_some());
        }
        // The target is recorded at validation time (the comparison basis).
        assert_eq!(entry["time_target_ms"], 2000);
    }

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 2. Real judging — failed + the structured failure detail
// ---------------------------------------------------------------------------

#[tokio::test]
async fn validation_fails_with_structured_detail_for_a_wrong_reference() {
    if !sandbox_available() {
        eprintln!(
            "skipping validation_fails_with_structured_detail_for_a_wrong_reference (no sandbox)"
        );
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping (no DATABASE_URL)");
        return;
    };

    let seed = seed_validation(
        &db.pool,
        serde_json::json!([{ "language": "python", "source": "print('nope')\n" }]),
        &[
            VSubtask {
                is_example: true,
                input: "1\n",
                expected: "1\n",
                target: 2000,
                limit: 5000,
            },
            VSubtask {
                is_example: false,
                input: "2\n",
                expected: "2\n",
                target: 2000,
                limit: 5000,
            },
        ],
    )
    .await;

    let config = std::sync::Arc::new(base_config(
        std::env::var("REDIS_URL").unwrap_or_default(),
        unique_queue_key("valfail"),
        &storage_tmpdir(),
    ));
    let outcome = prepass_worker::check::process_statement_validation(
        &db.pool,
        &config,
        seed.statement_id,
        seed.validation_id,
        1,
    )
    .await
    .expect("validation must run");

    assert!(!outcome.passed);

    let (status, passed, detail, _per_subtask, _completed) =
        validation_row(&db.pool, seed.validation_id).await;
    assert_eq!(status, "failed");
    assert_eq!(passed, Some(false));

    // The failure detail names WHICH subtask, WHICH solution, WHY.
    let detail = detail.expect("detail is set on completion");
    let failures = detail["failures"].as_array().expect("failures array");
    assert_eq!(failures.len(), 2, "one failure per subtask");
    for (i, f) in failures.iter().enumerate() {
        assert_eq!(f["solution_index"], 0);
        assert_eq!(f["language"], "python");
        assert_eq!(f["position"], i as i64);
        assert_eq!(f["verdict"], "wrong_answer");
        assert!(f["reason"]
            .as_str()
            .expect("failure reason")
            .contains("output mismatch"));
    }

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 3. Real judging — the WARNING: a reference that exceeds a subtask's time
//    target (the check still passes — the time curve is a score curve)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn validation_warns_when_a_reference_exceeds_a_time_target() {
    if !sandbox_available() {
        eprintln!("skipping validation_warns_when_a_reference_exceeds_a_time_target (no sandbox)");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping (no DATABASE_URL)");
        return;
    };

    // The reference sleeps 400 ms: beyond the example's 100 ms target,
    // far within the 5000 ms limit (verdict stays `correct`). The hidden
    // subtask keeps a generous 2000 ms target so ONLY the example warns —
    // the margins (300 ms over / 1.6 s under) absorb runtime startup +
    // scheduler jitter on both runc and runsc.
    let slow_solution = "import sys, time\ntime.sleep(0.4)\nprint(sys.stdin.read().strip())\n";
    let seed = seed_validation(
        &db.pool,
        serde_json::json!([{ "language": "python", "source": slow_solution }]),
        &[
            VSubtask {
                is_example: true,
                input: "1\n",
                expected: "1\n",
                target: 100,
                limit: 5000,
            },
            VSubtask {
                is_example: false,
                input: "2\n",
                expected: "2\n",
                target: 2000,
                limit: 5000,
            },
        ],
    )
    .await;

    let config = std::sync::Arc::new(base_config(
        std::env::var("REDIS_URL").unwrap_or_default(),
        unique_queue_key("valwarn"),
        &storage_tmpdir(),
    ));
    let outcome = prepass_worker::check::process_statement_validation(
        &db.pool,
        &config,
        seed.statement_id,
        seed.validation_id,
        1,
    )
    .await
    .expect("validation must run");

    // The check PASSES (the reference is within every limit) — the
    // over-target run is a WARNING recorded alongside.
    assert!(
        outcome.passed,
        "a slow-but-correct reference must not fail the check: {:?}",
        outcome.detail
    );

    let (status, _passed, _detail, per_subtask, _completed) =
        validation_row(&db.pool, seed.validation_id).await;
    assert_eq!(status, "passed");

    let per_subtask = per_subtask.expect("per_subtask is set on completion");
    let entries = per_subtask.as_array().expect("per_subtask array");
    let example = &entries[0];
    let hidden = &entries[1];
    assert_eq!(example["position"], 0);
    assert_eq!(hidden["position"], 1);
    assert_eq!(
        example["results"][0]["exceeds_time_target"], true,
        "the 400 ms reference exceeds the 100 ms target — the warning flag"
    );
    assert_eq!(
        hidden["results"][0]["exceeds_time_target"], false,
        "the hidden subtask's generous target is not exceeded"
    );
    // The measured time is recorded (the table's timing column).
    assert!(example["results"][0]["time_ms"].as_i64().unwrap() >= 100);

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 4. The failure paths — a lost/failed validation job fails the row with a
//    reason (queue terminal-failure + the Phase 8 reaper), never a crash
// ---------------------------------------------------------------------------

#[tokio::test]
async fn lost_validation_job_fails_the_row_with_a_reason() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping lost_validation_job_fails_the_row_with_a_reason (no DATABASE_URL)");
        return;
    };

    let seed = seed_validation(
        &db.pool,
        serde_json::json!([{ "language": "python", "source": ECHO }]),
        &[VSubtask {
            is_example: true,
            input: "1\n",
            expected: "1\n",
            target: 100,
            limit: 5000,
        }],
    )
    .await;

    // The queue's terminal-failure path (exhausted attempts / permanent
    // error): the row fails with the reason.
    let affected = prepass_worker::db::fail_validation_row(
        &db.pool,
        seed.validation_id,
        "validation could not complete: exhausted 3 attempts — docker daemon unreachable",
    )
    .await
    .expect("fail_validation_row");
    assert_eq!(affected, 1);

    let (status, passed, detail, _per_subtask, completed) =
        validation_row(&db.pool, seed.validation_id).await;
    assert_eq!(status, "error");
    assert_eq!(passed, Some(false), "error is terminal and negative");
    let detail = detail.expect("detail is set on error");
    assert!(detail["reason"]
        .as_str()
        .expect("error reason")
        .contains("exhausted 3 attempts"));
    assert!(detail["failures"].as_array().unwrap().is_empty());
    assert!(completed.is_some());

    // The Phase 8 reaper covers the queue-unaccounted class: a row stuck
    // in 'running' whose job was lost outside the processing list's reach.
    let seed2 = seed_validation(
        &db.pool,
        serde_json::json!([{ "language": "python", "source": ECHO }]),
        &[VSubtask {
            is_example: true,
            input: "1\n",
            expected: "1\n",
            target: 100,
            limit: 5000,
        }],
    )
    .await;
    prepass_worker::queue::fail_stale_in_flight(&db.pool)
        .await
        .expect("reaper");
    let (status2, _passed2, detail2, _ps2, _completed2) =
        validation_row(&db.pool, seed2.validation_id).await;
    assert_eq!(status2, "error");
    let detail2 = detail2.expect("detail is set on error");
    assert!(detail2["reason"]
        .as_str()
        .expect("reaper reason")
        .contains("worker restarted"));

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 5. Queue recovery — the validation job type survives a worker restart:
//    requeued with the type preserved; exhausted → the row fails
// ---------------------------------------------------------------------------

#[tokio::test]
async fn validation_job_recovery_preserves_the_type_and_fails_when_exhausted() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping validation_job_recovery_preserves_the_type_and_fails_when_exhausted (no DATABASE_URL)");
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

    // --- requeue path: a claimed-but-never-acked validation job (the
    // worker died mid-job) comes back with the TYPE preserved, BOTH ids
    // preserved, and the attempt bumped. The row stays 'running' — the
    // requeued job finalizes ITS OWN row when it runs.
    let seed = seed_validation(
        &db.pool,
        serde_json::json!([{ "language": "python", "source": ECHO }]),
        &[VSubtask {
            is_example: true,
            input: "1\n",
            expected: "1\n",
            target: 100,
            limit: 5000,
        }],
    )
    .await;

    let queue = unique_queue_key("valrec");
    let processing = prepass_worker::queue::processing_key(&queue);
    let raw = serde_json::json!({
        "job_type": "validate_statement",
        "validate_statement_id": seed.statement_id.to_string(),
        "validate_row_id": seed.validation_id.to_string(),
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
        r#"{{"job_type":"validate_statement","validate_statement_id":"{}","validate_row_id":"{}","attempt":2}}"#,
        seed.statement_id, seed.validation_id
    );
    assert_eq!(requeued[0], expected);
    // The row is untouched (still running — the requeued job owns it).
    let (status, _, _, _, _) = validation_row(&db.pool, seed.validation_id).await;
    assert_eq!(status, "running");

    // --- exhausted path: attempt == JUDGE_MAX_ATTEMPTS → the row fails
    // with a reason naming the attempts (a lost validation job never
    // crashes the worker, never stays 'running' forever).
    let seed2 = seed_validation(
        &db.pool,
        serde_json::json!([{ "language": "python", "source": ECHO }]),
        &[VSubtask {
            is_example: true,
            input: "1\n",
            expected: "1\n",
            target: 100,
            limit: 5000,
        }],
    )
    .await;
    let raw2 = serde_json::json!({
        "job_type": "validate_statement",
        "validate_statement_id": seed2.statement_id.to_string(),
        "validate_row_id": seed2.validation_id.to_string(),
        "attempt": 3,
    })
    .to_string();
    let _: () = conn.lpush(&processing, raw2).await.unwrap();

    prepass_worker::queue::recover_processing_queue(&config, &mut conn, &db.pool)
        .await
        .expect("recovery");

    let (status2, passed2, detail2, _, completed2) =
        validation_row(&db.pool, seed2.validation_id).await;
    assert_eq!(status2, "error");
    assert_eq!(passed2, Some(false));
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
// 6. Finalize-own-row (Phase 20 review fix): a worker crash mid-validation
//    no longer loses the run — the startup recovery requeues the job (BOTH
//    ids preserved), the startup reaper may error the row first, and the
//    requeued job OVERWRITES the error with the real results on its own row.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn requeued_validation_overwrites_a_reaper_error_on_its_own_row() {
    if !sandbox_available() {
        eprintln!(
            "skipping requeued_validation_overwrites_a_reaper_error_on_its_own_row (no sandbox)"
        );
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping (no DATABASE_URL)");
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

    let seed = seed_validation(
        &db.pool,
        serde_json::json!([{ "language": "python", "source": ECHO }]),
        &[VSubtask {
            is_example: true,
            input: "1\n",
            expected: "1\n",
            target: 2000,
            limit: 5000,
        }],
    )
    .await;

    // The worker died mid-validation: the job sits in the processing list.
    let queue = unique_queue_key("valown");
    let processing = prepass_worker::queue::processing_key(&queue);
    let raw = serde_json::json!({
        "job_type": "validate_statement",
        "validate_statement_id": seed.statement_id.to_string(),
        "validate_row_id": seed.validation_id.to_string(),
    })
    .to_string();
    let _: () = conn.lpush(&processing, raw).await.unwrap();

    let config = base_config(redis_url.clone(), queue.clone(), &storage_tmpdir());

    // Startup sequence 1 — recovery requeues the job (BOTH ids + attempt 2).
    prepass_worker::queue::recover_processing_queue(&config, &mut conn, &db.pool)
        .await
        .expect("recovery");

    // Startup sequence 2 — the reaper runs right after recovery and errors
    // the row (it cannot see the requeued job on the main queue).
    prepass_worker::queue::fail_stale_in_flight(&db.pool)
        .await
        .expect("reaper");
    let (status_mid, _, _, _, _) = validation_row(&db.pool, seed.validation_id).await;
    assert_eq!(
        status_mid, "error",
        "the reaper errors the row the reaper cannot see a job for"
    );

    // The requeued job runs (the new worker claims it) — it finalizes its
    // OWN row and OVERWRITES the reaper error with the real results.
    let config = std::sync::Arc::new(config);
    let outcome = prepass_worker::check::process_statement_validation(
        &db.pool,
        &config,
        seed.statement_id,
        seed.validation_id,
        2,
    )
    .await
    .expect("validation must run");
    assert!(outcome.passed);

    let (status, passed, _detail, per_subtask, completed) =
        validation_row(&db.pool, seed.validation_id).await;
    assert_eq!(
        status, "passed",
        "the requeued job overwrites the reaper error with the real result"
    );
    assert_eq!(passed, Some(true));
    assert!(per_subtask.is_some());
    assert!(completed.is_some());

    // Clean the test keys.
    let _: () = conn.del(&queue).await.unwrap();
    let _: () = conn.del(&processing).await.unwrap();

    db.cleanup().await;
}
