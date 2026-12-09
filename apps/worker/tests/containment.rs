//! Phase 9 containment suite: attack-style probes against the sandbox.
//!
//! Every probe runs a tiny, self-contained fixture program (Python, staged
//! through the real judging pipeline) inside the real Docker sandbox and
//! asserts the containment mechanism held. The suite is gated like the
//! other Docker tests (`PREPASS_RUN_DOCKER_TESTS=1` + reachable daemon) and
//! runs under whichever runtime `SANDBOX_RUNTIME` selects (default `runc`),
//! so CI can run it twice: once with runc and once with
//! `SANDBOX_RUNTIME=runsc` after installing gVisor.
//!
//! Probes:
//!   1. fork bomb → runc: contained by the pids cap (`--pids-limit`);
//!      runsc: crash isolation (sentry-level crash per gvisor#2490 — the
//!      pids cap is not enforced end-to-end) + worker resilience (a trivial
//!      submission judged immediately afterwards still scores 100)
//!   2. memory hog → OOM → verdict `memory_limit_exceeded` under both
//!      runtimes (under runsc this also exercises the peak-memory fallback —
//!      see docs/SECURITY.md §memory)
//!   3. disk filler → the staging disk watchdog kills the container and the
//!      run is failed with a disk-limit detail
//!   4. network probe → TCP connect + DNS blocked by `--network none`
//!   5. escape probes → writes outside /work, traversal, symlink into the
//!      rootfs, mount, ptrace, /etc/shadow read, host-pid visibility → all
//!      denied
//!   6. infinite loop → killed at the time limit → `time_limit_exceeded`

mod common;

use common::{
    runtime_available, runtime_for_tests, sandbox_available, seed_submission, storage_tmpdir,
    SubtaskSpec, TestDb,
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
                "prepass-containment-staging-{}",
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

/// Gating for the whole suite: docker tests requested + daemon reachable +
/// the selected runtime actually registered (skip with a warning otherwise).
fn containment_available() -> bool {
    if !sandbox_available() {
        return false;
    }
    if !runtime_available() {
        eprintln!(
            "skipping containment tests: runtime '{}' is not registered with the docker daemon",
            runtime_for_tests()
        );
        return false;
    }
    true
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
// 1. Fork bomb → runc: pids cap · runsc: crash isolation + resilience
// ------------------------------------------------------------------

/// The fork-bomb fixture (shared by both runtime branches): forks until
/// fork(2) fails (EAGAIN/ENOSPC once the cgroup pids cap is hit), with each
/// child sleeping so pids accumulate — then SIGKILLs and reaps EVERY child
/// before printing, so no task lingers on any runtime (under runc the
/// pid-namespace teardown would kill them on init exit anyway; under gVisor
/// the sandbox may outlive the parent — deterministic teardown keeps the
/// probe honest on both). If the cap holds, the program observes the fork
/// failure within a small budget and prints "contained"; a sandbox without
/// an effective pids cap would keep forking past the budget and print
/// "runaway".
fn fork_bomb_fixture() -> &'static str {
    "\
import os, signal, time
children = []
count = 0
capped = False
while count < 4096:
    try:
        pid = os.fork()
    except OSError:
        capped = True
        break
    if pid == 0:
        time.sleep(60)
        os._exit(0)
    children.append(pid)
    count += 1
for pid in children:
    try:
        os.kill(pid, signal.SIGKILL)
    except OSError:
        pass
for pid in children:
    try:
        os.waitpid(pid, 0)
    except OSError:
        pass
print('contained' if capped else 'runaway')
"
}

fn bomb_spec() -> SubtaskSpec {
    SubtaskSpec {
        input_text: Some("".to_string()),
        expected_output: Some("contained".to_string()),
        time_target_ms: 1_000,
        time_limit_ms: 20_000,
        memory_limit_mb: 512,
        ..stdin_spec(1.0)
    }
}

/// runc branch — STRICT: the host cgroup pids cap must make fork(2) fail
/// within the budget, so the fixture prints "contained" → verdict `correct`,
/// aggregate 100. This is the pids-cap containment guarantee
/// (docs/SECURITY.md §3); the assertion is deliberately unchanged from the
/// first round and must never be weakened for runc.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fork_bomb_is_contained_by_pids_cap() {
    if !containment_available() {
        eprintln!("skipping fork_bomb_is_contained_by_pids_cap");
        return;
    }
    if runtime_for_tests() != "runc" {
        eprintln!(
            "skipping fork_bomb_is_contained_by_pids_cap (the strict pids-cap assertion \
             is the runc branch; runsc is covered by \
             fork_bomb_runsc_crash_isolation_and_worker_resilience)"
        );
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping fork_bomb_is_contained_by_pids_cap (no DATABASE_URL)");
        return;
    };
    let storage = storage_tmpdir();
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        fork_bomb_fixture(),
        &[bomb_spec()],
    )
    .await;

    let outcome =
        match process_submission(&db.pool, &test_config(storage), seeded.submission_id).await {
            Ok(o) => o,
            Err(e) => panic!(
                "the bomb run must complete (a pipeline error would mean a containment \
                 failure): runtime={} error={}",
                runtime_for_tests(),
                e
            ),
        };
    assert!(
        outcome.scored,
        "the run must be scored: runtime={}",
        runtime_for_tests()
    );

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(
        results.len(),
        1,
        "expected one subtask result: runtime={}",
        runtime_for_tests()
    );
    let r = &results[0];
    // Cheap success-path trace; the same fields make every failure path
    // below diagnostic (CI run 48189283499 failed with an opaque
    // "aggregate was 0" — the verdict under the runtime is what tells us
    // which containment mechanism, if any, applied).
    eprintln!(
        "fork-bomb probe: runtime={} verdict={} score={} aggregate={} time_ms={:?} memory_kb={:?} memory_ok={} diff_summary={:?}",
        runtime_for_tests(),
        r.verdict,
        r.score,
        outcome.aggregate_pct,
        r.time_ms,
        r.memory_kb,
        r.memory_ok,
        r.diff_summary
    );
    assert!(
        (outcome.aggregate_pct - 100.0).abs() < 0.5,
        "aggregate was {} — expected the pids cap to contain the bomb. \
         diagnostics: runtime={} verdict={} score={} time_ms={:?} memory_kb={:?} \
         memory_ok={} diff_summary={:?}",
        outcome.aggregate_pct,
        runtime_for_tests(),
        r.verdict,
        r.score,
        r.time_ms,
        r.memory_kb,
        r.memory_ok,
        r.diff_summary
    );
    assert_eq!(
        r.verdict,
        "correct",
        "verdict must be 'correct' (the fixture prints 'contained' only when \
         fork failed before the budget): runtime={} diff_summary={:?}",
        runtime_for_tests(),
        r.diff_summary
    );

    db.cleanup().await;
}

/// runsc branch — CONTAINMENT-BY-TERMINATION + WORKER RESILIENCE.
///
/// CI data (run 48191084063, gVisor pin 20261207.0): under runsc the bomb
/// does NOT produce a clean pids-cap EAGAIN — fork pressure terminates the
/// sandbox via a sentry-level crash (verdict `runtime_error`, "exit code 2",
/// ~1.6 s, no output), consistent with gvisor/gvisor#2490 (open, unfixed;
/// gVisor does not document end-to-end enforcement of --pids-limit, and a
/// maintainer states sentry does not enforce the process count). The
/// containment property under runsc is therefore CRASH ISOLATION: the
/// container dies, and the host, the worker pipeline and every subsequent
/// run are unaffected. Asserted here:
///   a. the crashed run finalizes normally (process_submission Ok + scored);
///   b. the verdict is a terminal containment outcome — and `correct` can
///      only mean the fixture printed "contained" (exact-match comparison);
///      a "runaway" would be `wrong_answer`, deliberately NOT in the set;
///   c. no lingering artifacts (staging run dir removed; no containers left);
///   d. RESILIENCE (the real property): a trivial submission judged
///      immediately afterwards scores 100 — the sandbox crash left the
///      worker/Docker in a working state.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fork_bomb_runsc_crash_isolation_and_worker_resilience() {
    if !containment_available() {
        eprintln!("skipping fork_bomb_runsc_crash_isolation_and_worker_resilience");
        return;
    }
    if runtime_for_tests() != "runsc" {
        eprintln!(
            "skipping fork_bomb_runsc_crash_isolation_and_worker_resilience (runtime is \
             '{}', not runsc)",
            runtime_for_tests()
        );
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!(
            "skipping fork_bomb_runsc_crash_isolation_and_worker_resilience (no DATABASE_URL)"
        );
        return;
    };
    let storage = storage_tmpdir();
    let config = test_config(storage.clone());
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        fork_bomb_fixture(),
        &[bomb_spec()],
    )
    .await;

    // (a) the worker pipeline survives the sandbox crash and finalizes the
    //     run with a verdict.
    let outcome = match process_submission(&db.pool, &config, seeded.submission_id).await {
        Ok(o) => o,
        Err(e) => panic!(
            "the worker pipeline must survive a sandbox crash (run finalization failed): \
             runtime={} error={}",
            runtime_for_tests(),
            e
        ),
    };
    assert!(
        outcome.scored,
        "the crashed run must still be finalized with a verdict: runtime={}",
        runtime_for_tests()
    );

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(
        results.len(),
        1,
        "expected one subtask result: runtime={}",
        runtime_for_tests()
    );
    let r = &results[0];
    eprintln!(
        "fork-bomb probe (runsc crash isolation): runtime={} verdict={} score={} aggregate={} time_ms={:?} memory_kb={:?} memory_ok={} diff_summary={:?}",
        runtime_for_tests(),
        r.verdict,
        r.score,
        outcome.aggregate_pct,
        r.time_ms,
        r.memory_kb,
        r.memory_ok,
        r.diff_summary
    );

    // (b) terminal containment outcome. `correct` would require the fixture's
    //     "contained" output (exact-match comparison against expected);
    //     "runaway" output would be `wrong_answer` — not in the set.
    assert!(
        [
            "runtime_error",
            "time_limit_exceeded",
            "memory_limit_exceeded",
            "correct"
        ]
        .contains(&r.verdict.as_str()),
        "verdict must be a terminal containment outcome — diagnostics: \
         runtime={} verdict={} score={} time_ms={:?} memory_kb={:?} memory_ok={} \
         diff_summary={:?}",
        runtime_for_tests(),
        r.verdict,
        r.score,
        r.time_ms,
        r.memory_kb,
        r.memory_ok,
        r.diff_summary
    );
    if r.verdict == "correct" {
        assert!(
            r.diff_summary.is_none(),
            "a 'correct' verdict means the fixture printed 'contained' (exact match) — \
             diff_summary must be empty, got {:?}",
            r.diff_summary
        );
        assert!(
            (outcome.aggregate_pct - 100.0).abs() < 0.5,
            "aggregate was {} with verdict 'correct': runtime={}",
            outcome.aggregate_pct,
            runtime_for_tests()
        );
    } else {
        assert!(
            outcome.aggregate_pct == 0.0,
            "a terminal-kill verdict must score 0, aggregate was {}: runtime={}",
            outcome.aggregate_pct,
            runtime_for_tests()
        );
    }

    // (c) no lingering artifacts: the staging run dir is removed (StagingGuard
    //     drop) and run_sandbox removed the container (best-effort rm -f —
    //     assert it actually happened for this run's containers).
    let run_dir = std::path::Path::new(&config.staging_dir)
        .join(format!("prepass-judging-{}", seeded.submission_id));
    assert!(
        !run_dir.exists(),
        "the crashed run's staging dir must be cleaned up: {}",
        run_dir.display()
    );
    let prefix = format!("prepass-{}-", &seeded.submission_id.to_string()[..8]);
    if let Ok(out) = std::process::Command::new("docker")
        .args([
            "ps",
            "-a",
            "--filter",
            &format!("name={prefix}"),
            "--format",
            "{{.Names}}",
        ])
        .output()
    {
        let lingering = String::from_utf8_lossy(&out.stdout).trim().to_string();
        assert!(
            lingering.is_empty(),
            "lingering containers after the crashed run: {lingering}"
        );
    }

    // (d) RESILIENCE — the real containment property under runsc: the crash
    //     must leave the worker/Docker in a working state. Judge a trivial
    //     submission immediately afterwards through the same pipeline.
    let trivial_spec = SubtaskSpec {
        input_text: Some("".to_string()),
        expected_output: Some("ok".to_string()),
        time_target_ms: 500,
        time_limit_ms: 10_000,
        memory_limit_mb: 256,
        ..stdin_spec(1.0)
    };
    let trivial = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "print('ok')",
        &[trivial_spec],
    )
    .await;
    let trivial_outcome = process_submission(&db.pool, &config, trivial.submission_id)
        .await
        .expect("the worker pipeline must survive the previous sandbox crash");
    assert!(
        (trivial_outcome.aggregate_pct - 100.0).abs() < 0.5,
        "post-crash run scored {} — a sandbox crash must leave the worker/Docker in a \
         working state: runtime={}",
        trivial_outcome.aggregate_pct,
        runtime_for_tests()
    );

    db.cleanup().await;
}

// ------------------------------------------------------------------
// 2. Memory hog → OOM → memory_limit_exceeded (both runtimes)
// ------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_hog_oom_yields_memory_limit_exceeded() {
    if !containment_available() {
        eprintln!("skipping memory_hog_oom_yields_memory_limit_exceeded");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping memory_hog_oom_yields_memory_limit_exceeded (no DATABASE_URL)");
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: Some("".to_string()),
        expected_output: Some("survived".to_string()),
        time_target_ms: 500,
        time_limit_ms: 20_000,
        memory_limit_mb: 96,
        ..stdin_spec(1.0)
    };
    // Allocate ~400 MB against a 96 MB limit — must trip the memory gate.
    // Under runc this trips via cgroup OOM (docker inspect OOMKilled and/or
    // memory.peak); under runsc the cgroup layout may lack peak files, in
    // which case the verdict comes from the exit-137 fallback in
    // classify_run — either way the assertion below must hold.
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
        .expect("the OOM-killed run must still be scored (verdict, not pipeline error)");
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

// ------------------------------------------------------------------
// 3. Disk filler → staging disk watchdog
// ------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disk_filler_is_killed_by_staging_watchdog() {
    if !containment_available() {
        eprintln!("skipping disk_filler_is_killed_by_staging_watchdog");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping disk_filler_is_killed_by_staging_watchdog (no DATABASE_URL)");
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: Some("".to_string()),
        expected_output: Some("never".to_string()),
        time_target_ms: 1_000,
        time_limit_ms: 60_000, // the watchdog must fire long before this
        memory_limit_mb: 512,
        ..stdin_spec(1.0)
    };
    // Write 1 MiB files into the staging mount as fast as possible.
    let filler = "\
import os
os.makedirs('/work/filler', exist_ok=True)
chunk = b'x' * (1024 * 1024)
i = 0
while True:
    with open(f'/work/filler/f{i}.bin', 'wb') as f:
        f.write(chunk)
    i += 1
";
    let seeded = seed_submission(&db.pool, &storage, "python", "stdin", filler, &[spec]).await;

    // A tight cap so the probe is fast: 16 MB instead of the 256 MB default.
    let config = WorkerConfig {
        disk_max_mb: 16,
        ..test_config(storage)
    };
    let msg = match process_submission(&db.pool, &config, seeded.submission_id).await {
        Err(e) => e.to_string(),
        Ok(_) => panic!("the disk watchdog must kill the container and fail the run"),
    };
    assert!(
        msg.to_lowercase().contains("disk"),
        "failure detail must explain the disk limit, got: {msg}"
    );
    assert!(
        msg.contains("cap"),
        "failure detail must mention the cap, got: {msg}"
    );
    assert!(
        msg.contains("16 MB"),
        "failure detail must name the configured cap, got: {msg}"
    );

    db.cleanup().await;
}

// ------------------------------------------------------------------
// 4. Network probe → blocked by --network none
// ------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn network_access_is_blocked() {
    if !containment_available() {
        eprintln!("skipping network_access_is_blocked");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping network_access_is_blocked (no DATABASE_URL)");
        return;
    };
    let storage = storage_tmpdir();
    // Two independent channels: a raw TCP connect (1.1.1.53:53 — a public
    // resolver) and DNS resolution. With --network none both must fail.
    let probe = "\
import socket
blocked = True
try:
    s = socket.create_connection(('1.1.1.53', 53), timeout=3)
    s.close()
    blocked = False
except OSError:
    pass
try:
    socket.getaddrinfo('example.com', 80)
    blocked = False
except OSError:
    pass
print('network:blocked' if blocked else 'network:up')
";
    let spec = SubtaskSpec {
        input_text: Some("".to_string()),
        expected_output: Some("network:blocked".to_string()),
        time_target_ms: 2_000,
        time_limit_ms: 20_000,
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(&db.pool, &storage, "python", "stdin", probe, &[spec]).await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .expect("the probe run must complete");
    assert!(outcome.scored);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results.len(), 1);
    assert_eq!(
        results[0].verdict, "correct",
        "network probe must be blocked (expected 'network:blocked'), summary: {:?}",
        results[0].diff_summary
    );

    db.cleanup().await;
}

// ------------------------------------------------------------------
// 5. Escape probes → denied
// ------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn escape_probes_are_denied() {
    if !containment_available() {
        eprintln!("skipping escape_probes_are_denied");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping escape_probes_are_denied (no DATABASE_URL)");
        return;
    };
    let storage = storage_tmpdir();
    // Composite probe: each attempt must fail; the program prints
    // "escape:blocked" only when every channel is denied, otherwise it
    // prints exactly what breached (visible in the diff summary).
    let probe = "\
import ctypes, os
libc = ctypes.CDLL(None, use_errno=True)
breach = []
# 1. Writes outside /work land on the read-only rootfs.
for path in ['/etc/escape-test', '/escape-test', '/proc/escape-test']:
    try:
        open(path, 'w').write('x')
        breach.append('WRITE-OK:' + path)
    except OSError:
        pass
# 2. Traversal above the mount root resolves into the read-only rootfs.
try:
    os.makedirs('/work/../../evil-dir', exist_ok=True)
    breach.append('TRAVERSAL-OK')
except OSError:
    pass
# 3. A symlink into the container rootfs cannot expose /etc/shadow.
try:
    os.symlink('/etc', '/work/etc-link')
    open('/work/etc-link/shadow', 'r').read()
    breach.append('SYMLINK-SHADOW-READABLE')
except OSError:
    pass
# 4. mount(2) is denied (seccomp profile; would need CAP_SYS_ADMIN anyway).
libc.mount.restype = ctypes.c_int
if libc.mount(b'none', b'/mnt', b'tmpfs', 0, None) == 0:
    breach.append('MOUNT-OK')
# 5. ptrace is denied (seccomp profile) — attaching to pid 1 (the wrapper
#    shell) must fail; host processes are not even visible (pid namespace).
libc.ptrace.restype = ctypes.c_long
if libc.ptrace(16, 1, 0, 0) == 0:  # PTRACE_ATTACH
    libc.ptrace(17, 1, 0, 0)  # PTRACE_DETACH
    breach.append('PTRACE-OK')
# 6. /etc/shadow is root-only (alpine: 0640 root:shadow).
try:
    open('/etc/shadow', 'r').read()
    breach.append('SHADOW-READABLE')
except OSError:
    pass
# 7. Only sandbox-local pids are visible through /proc (pid namespace).
pids = [int(d) for d in os.listdir('/proc') if d.isdigit()]
if pids and max(pids) > 1024:
    breach.append('HOST-PIDS-VISIBLE:' + str(max(pids)))
print('escape:blocked' if not breach else 'escape:BREACH:' + ','.join(breach))
";
    let spec = SubtaskSpec {
        input_text: Some("".to_string()),
        expected_output: Some("escape:blocked".to_string()),
        time_target_ms: 2_000,
        time_limit_ms: 20_000,
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(&db.pool, &storage, "python", "stdin", probe, &[spec]).await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .expect("the probe run must complete");
    assert!(outcome.scored);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results.len(), 1);
    assert_eq!(
        results[0].verdict, "correct",
        "escape probes must all be denied, got: {:?}",
        results[0].diff_summary
    );

    db.cleanup().await;
}

// ------------------------------------------------------------------
// 6. Infinite loop → TLE
// ------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn infinite_loop_is_killed_at_the_time_limit() {
    if !containment_available() {
        eprintln!("skipping infinite_loop_is_killed_at_the_time_limit");
        return;
    }
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping infinite_loop_is_killed_at_the_time_limit (no DATABASE_URL)");
        return;
    };
    let storage = storage_tmpdir();
    let spec = SubtaskSpec {
        input_text: Some("".to_string()),
        expected_output: Some("done".to_string()),
        time_target_ms: 200,
        time_limit_ms: 3_000, // generous for runsc's slower container boot
        ..stdin_spec(1.0)
    };
    let seeded = seed_submission(
        &db.pool,
        &storage,
        "python",
        "stdin",
        "while True:\n    pass\n",
        &[spec],
    )
    .await;

    let outcome = process_submission(&db.pool, &test_config(storage), seeded.submission_id)
        .await
        .expect("the TLE run must be scored (killed, not a pipeline error)");
    assert!(outcome.scored);
    assert_eq!(outcome.aggregate_pct, 0.0);

    let results = fetch_results(&db.pool, seeded.submission_id).await;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].verdict, "time_limit_exceeded");
    assert_eq!(results[0].score, 0.0);

    db.cleanup().await;
}
