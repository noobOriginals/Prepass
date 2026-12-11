//! R-phase 4 acceptance tests — review finding §M2: submitted programs
//! cannot forge the `.etime`/`.peakmem` captures (timing-score fraud /
//! TLE bypass).
//!
//! The attack (report §M2): the run dir is sandbox-writable by uid 1000 and
//! the wrapper also runs as uid 1000. A program pre-creates `./.etime`
//! (value `0`, mode 444) just before exiting; the wrapper's plain redirect
//! fails with EACCES, `set +e` lets the script continue, and the FORGED
//! value survives — `read_program_time_ms` parses it unchecked, so TLE
//! never fires: a program can run to the hard-kill deadline and score as
//! instant (leaderboard fraud). Same for `.peakmem` (reported-memory
//! forgery; the hard gate itself stays cgroup-enforced).
//!
//! The fix (plan phase 4 + review round R4) has TWO halves — `rm -f` alone
//! does NOT achieve "a forged value is never read":
//!   1. wrapper-side: the `rm -f` of each capture is UNCONDITIONAL — for
//!      `.etime` at the front of the timing line, OUTSIDE the `_t0/_t1`
//!      guard (R4-2: it runs even when the measurement failed and the write
//!      is skipped); for `.peakmem` BEFORE the probe loop (R4-1: under
//!      runsc NO cgroup file is readable — SECURITY.md §5 — so an rm inside
//!      the readable branch would never run there and the planted file
//!      would survive). The write then lands a fresh 0644 file (the
//!      wrappers pin `umask 022`) with the REAL measurement — a fast program
//!      is scored with its real time, not forced onto the fallback.
//!   2. reader-side (R4-3): the program runs as uid 1000 AND owns its run
//!      dir in production (chown 1000:1000 — safepath; `--user 1000:1000` —
//!      docker), so it can `chmod . 0555` — unlink needs `w` on the
//!      DIRECTORY, which the owner itself can revoke, and the wrapper's
//!      `rm -f` then fails with EACCES while the planted capture survives.
//!      `read_program_time_ms`/`read_peak_memory_bytes` therefore REJECT a
//!      capture lacking OWNER-WRITE (mode 444) as tampering → None → the
//!      wall-time/OOM fallbacks, which never favor the program. (The
//!      reader-side guard is pinned by the unit test
//!      `peak_and_etime_readers_reject_non_owner_writable_captures`; the
//!      dir-lock attack itself is only reachable where the run dir is
//!      uid-1000-owned, i.e. production — under host-run/CI staging the
//!      chown fails and the dir stays host-owned 0777.)
//!
//! (`set -o noclobber` alone is NOT sufficient — a pre-created read-only
//! file survives the failed redirect and stays readable.)
//!
//! Pins:
//!   1. a program that SLEEPS BEYOND the limit AND forges a read-only
//!      `.etime` = `0` is still classified `time_limit_exceeded` (score 0)
//!      — pre-fix the forged 0 bypassed TLE and the run scored ~100 (the
//!      fraud); post-fix the forged value is never read and the REAL
//!      measured time (> limit) classifies the run;
//!   2. a FAST program that forges `.etime` = `0`: the recorded `time_ms`
//!      is the real run time — never the forged 0 (and the forged file
//!      cannot suppress the capture either: the wrapper rewrites it);
//!   3. a fast program that forges a KB-scale `.peakmem` (read-only, R4-4:
//!      a 1-byte plant would be a vacuous pin — bytes/1024 → Some(0)): the
//!      reported `memory_kb` is never the forged value — the real peak
//!      (MBs) when a cgroup counter is exposed, NULL under a runtime that
//!      exposes none (the documented gVisor fallback).
//!
//! Gated like the other Docker suites (`PREPASS_RUN_DOCKER_TESTS=1`).
//! Driven through the real pipeline (`process_submission_with_attempt`),
//! no queue. Test geometry mirrors `timing.rs` case 2 (sleep limit+1.5 s,
//! generous grace so the program exits on its own on runc; under gVisor the
//! TLE verdict holds whether the measurement or the kill path fires).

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
    time_ms: Option<i32>,
    memory_kb: Option<i64>,
    diff_summary: Option<String>,
}

async fn fetch_results(pool: &sqlx::PgPool, submission_id: Uuid) -> Vec<ResultRow> {
    sqlx::query_as::<_, ResultRow>(
        "SELECT r.verdict::text AS verdict, r.score, r.time_ms, r.memory_kb, r.diff_summary \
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
// 1. Sleep beyond the limit + forge a read-only `.etime` = 0 → still TLE
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forged_readonly_etime_cannot_bypass_tle() {
    if !sandbox_available() {
        eprintln!("skipping forged_readonly_etime_cannot_bypass_tle");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping forged_readonly_etime_cannot_bypass_tle (no DATABASE_URL)");
        return;
    };

    let storage = storage_tmpdir();
    // The §M2 forgery, verbatim: pre-create `./.etime` with value `0` and
    // mode 444 (the wrapper's uid-1000 redirect cannot overwrite it), again
    // just before exiting, then sleep BEYOND the limit and print the CORRECT
    // output. Pre-fix: the forged 0 survives → measured 0 → no TLE → score
    // ~100 (the fraud). Post-fix: the wrapper `rm -f`s the capture before
    // writing, so the forged value is never read and the REAL measured time
    // (> limit + tolerance) classifies the run as TLE, score 0.
    let source = "\
import os, time

def forge():
    if os.path.lexists('.etime'):
        os.unlink('.etime')
    with open('.etime', 'w') as f:
        f.write('0')
    os.chmod('.etime', 0o444)

forge()
time.sleep(3.5)
forge()
print('ok')
";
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
        "a forged .etime must NOT bypass the TLE of a program that really \
         ran beyond the limit (pre-fix this verdict was 'correct'): {r:?}"
    );
    assert_eq!(
        r.score, 0.0,
        "TLE scores 0 — the forged 'instant' score is dead"
    );
    let detail = r.diff_summary.clone().unwrap_or_default();
    assert!(
        detail.contains("limit"),
        "the detail must explain the limit: {detail:?}"
    );

    db.cleanup().await;
    let _ = std::fs::remove_dir_all(&storage);
}

// ---------------------------------------------------------------------------
// 2. Fast program forging `.etime` = 0 → the recorded time is REAL, not 0
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forged_readonly_etime_is_never_read_for_a_fast_program() {
    if !sandbox_available() {
        eprintln!("skipping forged_readonly_etime_is_never_read_for_a_fast_program");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!(
            "skipping forged_readonly_etime_is_never_read_for_a_fast_program (no DATABASE_URL)"
        );
        return;
    };

    let storage = storage_tmpdir();
    // A fast, correct program that forges the read-only `.etime` = `0`.
    // Pre-fix the recorded `time_ms` would be exactly the forged 0 (and the
    // time_factor pegged at 1.0 off a measurement that never happened).
    // Post-fix the wrapper rewrites the capture with the REAL measured
    // time, so `time_ms` reflects the actual run (> 0 — the python runtime's
    // own startup guarantees it). Generous target/limit so slow-runtime
    // startup can never turn this into a TLE.
    let source = "\
import os

with open('.etime', 'w') as f:
    f.write('0')
os.chmod('.etime', 0o444)
print('ok')
";
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        source,
        &[spec(1.0, "ok", 2_000, 8_000)],
    )
    .await;

    let outcome = process_submission_with_attempt(
        &db.pool,
        &test_config(storage.clone(), 1_000),
        seeded.submission_id,
        1,
    )
    .await
    .expect("the run must score, not error");
    assert!(outcome.scored);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results.len(), 1);
    let r = &results[0];
    assert_eq!(r.verdict, "correct", "the run itself is correct: {r:?}");
    let time_ms = r.time_ms.expect("time_ms must be set");
    assert!(
        time_ms > 0,
        "the recorded time must be the REAL run time, never the forged 0: {time_ms}"
    );

    db.cleanup().await;
    let _ = std::fs::remove_dir_all(&storage);
}

// ---------------------------------------------------------------------------
// 3. Fast program forging a KB-scale `.peakmem` → reported memory is never
//    forged (R4-4: KB-scale so the assertion itself pins the forgery)
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forged_readonly_peakmem_is_never_read() {
    if !sandbox_available() {
        eprintln!("skipping forged_readonly_peakmem_is_never_read");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping forged_readonly_peakmem_is_never_read (no DATABASE_URL)");
        return;
    };

    let storage = storage_tmpdir();
    // Forge the read-only `.peakmem` at KB scale — R4-4: a 1-BYTE plant
    // (`1`) would make the pin VACUOUS (the reader divides bytes by 1024 →
    // Some(0), so `assert_ne!(memory_kb, Some(1))` could never fire even
    // with a successful forgery). `2048` bytes → Some(2) if ever read: the
    // inequality itself pins the forgery. (The hard gate stays
    // cgroup-enforced, so this only ever affects the REPORTED
    // `memory_kb`.) Pre-fix the forged value survives the failed probe
    // redirect and is read → memory_kb = Some(2). Post-fix the probe
    // `rm -f`s unconditionally BEFORE the loop (R4-1): either the REAL peak
    // is recorded (python's peak is MBs → memory_kb >> 100) or no cgroup
    // counter exists at all (the documented gVisor fallback → None). Never
    // 2.
    let source = "\
import os

with open('.peakmem', 'w') as f:
    f.write('2048')
os.chmod('.peakmem', 0o444)
print('ok')
";
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        source,
        &[spec(1.0, "ok", 2_000, 8_000)],
    )
    .await;

    let outcome = process_submission_with_attempt(
        &db.pool,
        &test_config(storage.clone(), 1_000),
        seeded.submission_id,
        1,
    )
    .await
    .expect("the run must score, not error");
    assert!(outcome.scored);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results.len(), 1);
    let r = &results[0];
    assert_eq!(r.verdict, "correct", "the run itself is correct: {r:?}");
    // R4-4: the plant is KB-scale (2048 bytes → Some(2) if ever read), so
    // THIS inequality itself pins the forgery — the vacuous 1-byte version
    // could never fire (bytes/1024 → Some(0) ≠ Some(1)).
    assert_ne!(
        r.memory_kb,
        Some(2),
        "the reported memory must never be the forged capture: {r:?}"
    );
    if let Some(kb) = r.memory_kb {
        // When a cgroup counter IS exposed, the real peak is recorded —
        // python's resident set is far above a 100 KB floor. (NULL under a
        // runtime exposing no counter is the documented fallback, not a
        // forgery.)
        assert!(
            kb > 100,
            "a recorded peak must be the real one (KB), not the forged 2: {kb}"
        );
    }

    db.cleanup().await;
    let _ = std::fs::remove_dir_all(&storage);
}
