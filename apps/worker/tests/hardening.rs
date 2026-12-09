//! Phase 9 hardening review tests (added during the phase-9 review).
//!
//! Complements the unit tests in `src/runtime.rs` / `src/docker.rs` with
//! integration-level coverage of the two mechanisms that decide whether
//! untrusted code runs at the configured isolation tier and under a disk
//! cap:
//!
//! 1. **Runtime probe / fail-fast** (`prepass_worker::runtime`) — against a
//!    fake `docker` CLI that reports arbitrary `docker info` runtimes:
//!    acceptance of registered runtimes, the fail-fast error (with install
//!    guidance) when the configured runtime is missing, and the error paths
//!    (daemon unreachable, malformed output, daemon reports no runtimes).
//! 2. **Staging disk watchdog** (`run_sandbox` + `dir_size_bytes`) — against
//!    a fake `docker` CLI whose `wait` honours the kill: the cap is
//!    enforced with strict-greater semantics (a dir exactly at the cap is
//!    NOT killed), the kill is issued and reported via `disk_exceeded`,
//!    and `SANDBOX_DISK_MAX_MB=0` (cap 0) disables the watchdog entirely.
//!    Also pins the hardening flags that must ride on EVERY `docker run`:
//!    `--runtime <configured>`, `--ulimit fsize=8388608` (8 MiB in bytes),
//!    `--ulimit core=0`.
//!
//! None of these need a real Docker daemon or Postgres — they run in every
//! `make test` / `make test-judging` invocation.

use prepass_worker::docker::{
    dir_size_bytes, run_sandbox, SandboxError, SandboxOutcome, SandboxParams,
};
use prepass_worker::runtime::{
    is_available, probe, registered_runtimes, RUNTIME_RUNC, RUNTIME_RUNSC,
};
use std::path::{Path, PathBuf};
use std::time::Instant;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn tmpdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "prepass-hardening-{tag}-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Write an executable script ATOMICALLY: to a temp name in the same dir,
/// chmod 755, then rename to the final path. On overlayfs (GitHub runners)
/// a freshly written file can transiently return ETXTBSY ("Text file busy")
/// when exec'd; a file that is never written under its final name removes
/// that race entirely (CI run 48193156710 flaked this way).
fn write_executable_script(dir: &Path, name: &str, content: &str) {
    let tmp = dir.join(format!("{name}.tmp.{}", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, content).unwrap();
    make_executable(&tmp);
    std::fs::rename(&tmp, dir.join(name)).unwrap();
}

/// True for the transient exec failures seen on overlayfs right after a
/// file is created: ETXTBSY (os error 26, "Text file busy") and EACCES
/// (os error 13, "Permission denied").
fn is_transient_exec_err(msg: &str) -> bool {
    msg.contains("Text file busy")
        || msg.contains("os error 26")
        || msg.contains("Permission denied")
        || msg.contains("os error 13")
}

/// Belt-and-suspenders retry around a read-only fake-docker call (the
/// primary fix is the write-then-rename in `write_executable_script`):
/// exec of a freshly created script can transiently fail with
/// ETXTBSY/EACCES on overlayfs. Bounded — 5 attempts, 20 ms apart.
fn retry_transient_exec<T>(op: impl Fn() -> Result<T, String>) -> Result<T, String> {
    let mut attempt = 0;
    loop {
        match op() {
            Ok(v) => return Ok(v),
            Err(e) if attempt < 5 && is_transient_exec_err(&e) => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => return Err(e),
        }
    }
}

/// `run_sandbox` with the same bounded transient-exec retry for the
/// async spawn sites. ONLY spawn-phase errors carrying the ETXTBSY/EACCES
/// markers are retried (no container exists after such a failure, so the
/// retry is safe); anything else propagates immediately.
async fn run_sandbox_de_flaked(
    docker_bin: &str,
    params: &SandboxParams<'_>,
) -> Result<SandboxOutcome, SandboxError> {
    let mut attempt = 0;
    loop {
        match run_sandbox(docker_bin, params).await {
            Err(e @ SandboxError::Spawn(_))
                if attempt < 5 && is_transient_exec_err(&e.to_string()) =>
            {
                attempt += 1;
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            other => return other,
        }
    }
}

/// A fake docker CLI whose `info --format {{json .Runtimes}}` prints
/// `runtimes_json` and exits with `info_rc` (stderr = `info_stderr`).
struct FakeInfoDocker {
    dir: PathBuf,
}

impl FakeInfoDocker {
    fn new(runtimes_json: &str, info_rc: i32, info_stderr: &str) -> FakeInfoDocker {
        let dir = tmpdir("info");
        write_executable_script(
            &dir,
            "docker",
            &format!(
                r#"#!/bin/sh
if [ "$1" = "info" ]; then
  printf '%s' '{runtimes}'
  if [ {rc} -ne 0 ]; then
    printf '%s\n' '{stderr}' >&2
  fi
  exit {rc}
fi
exit 0
"#,
                runtimes = runtimes_json,
                rc = info_rc,
                stderr = info_stderr,
            ),
        );
        FakeInfoDocker { dir }
    }

    fn bin(&self) -> String {
        self.dir.join("docker").to_string_lossy().to_string()
    }

    // The retry-wrapped call sites (see `retry_transient_exec`): identical
    // semantics, bounded retry on the overlayfs ETXTBSY/EACCES exec race.

    fn registered(&self) -> Result<Vec<String>, String> {
        retry_transient_exec(|| registered_runtimes(&self.bin()))
    }

    fn probe(&self, runtime: &str) -> Result<(), String> {
        retry_transient_exec(|| probe(&self.bin(), runtime))
    }

    fn is_available(&self, runtime: &str) -> Result<bool, String> {
        retry_transient_exec(|| is_available(&self.bin(), runtime))
    }
}

impl Drop for FakeInfoDocker {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A fake docker CLI for `run_sandbox`: records every invocation, answers
/// `run`/`inspect`/`rm` like a daemon, and makes `wait` exit as soon as the
/// container was killed (a kill-marker file appears) — exactly the
/// observable behaviour of a real `docker wait` under `docker kill`.
struct FakeRunDocker {
    dir: PathBuf,
    log: PathBuf,
    kill_marker: PathBuf,
}

impl FakeRunDocker {
    fn new(wait_max_ticks: u32) -> FakeRunDocker {
        let dir = tmpdir("run");
        let log = dir.join("calls.log");
        let kill_marker = dir.join("killed.flag");
        write_executable_script(
            &dir,
            "docker",
            &format!(
                r#"#!/bin/sh
printf '%s\n' "$@" >> {log}
printf '===CALL===\n' >> {log}
cmd="$1"
shift
case "$cmd" in
  run)
    echo fakecontainerid
    ;;
  wait)
    i=0
    while [ $i -lt {ticks} ]; do
      if [ -f {marker} ]; then exit 0; fi
      sleep 0.1
      i=$((i+1))
    done
    exit 0
    ;;
  inspect)
    echo "false|0|2026-01-01T00:00:00Z|2026-01-01T00:00:01Z"
    ;;
  kill)
    touch {marker}
    exit 0
    ;;
  rm)
    exit 0
    ;;
  *)
    exit 0
    ;;
esac
"#,
                log = log.display(),
                ticks = wait_max_ticks,
                marker = kill_marker.display(),
            ),
        );
        FakeRunDocker {
            dir,
            log,
            kill_marker,
        }
    }

    fn bin(&self) -> String {
        self.dir.join("docker").to_string_lossy().to_string()
    }

    fn was_killed(&self) -> bool {
        self.kill_marker.exists()
    }

    /// Recorded `docker run` invocations, each as its arg list.
    fn run_calls(&self) -> Vec<Vec<String>> {
        let raw = std::fs::read_to_string(&self.log).unwrap_or_default();
        raw.split("===CALL===\n")
            .map(|chunk| {
                chunk
                    .lines()
                    .filter(|l| !l.is_empty())
                    .map(|l| l.to_string())
                    .collect::<Vec<_>>()
            })
            .filter(|args| args.first().map(|s| s == "run").unwrap_or(false))
            .collect()
    }
}

impl Drop for FakeRunDocker {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------------------
// 1. Runtime probe / fail-fast (the mechanism that prevents silent downgrade)
// ---------------------------------------------------------------------------

const RUNTIMES_BOTH: &str =
    r#"{"io.containerd.runc.v2":{"path":"runc"},"runc":{"path":"runc"},"runsc":{"path":"runsc"}}"#;
const RUNTIMES_RUNC_ONLY: &str =
    r#"{"io.containerd.runc.v2":{"path":"runc"},"runc":{"path":"runc"}}"#;

#[test]
fn probe_accepts_every_registered_runtime() {
    let docker = FakeInfoDocker::new(RUNTIMES_BOTH, 0, "");
    let registered = docker.registered().expect("info must succeed");
    assert!(registered.iter().any(|r| r == RUNTIME_RUNC));
    assert!(registered.iter().any(|r| r == RUNTIME_RUNSC));
    docker
        .probe(RUNTIME_RUNC)
        .expect("runc is registered — probe must pass");
    docker
        .probe(RUNTIME_RUNSC)
        .expect("runsc is registered — probe must pass");
    assert!(docker.is_available(RUNTIME_RUNSC).unwrap());
}

#[test]
fn probe_runsc_missing_fails_fast_with_install_guidance() {
    // The security-critical path: runsc configured but NOT registered.
    // The worker must refuse to start — never fall back to runc silently.
    let docker = FakeInfoDocker::new(RUNTIMES_RUNC_ONLY, 0, "");
    let err = docker
        .probe(RUNTIME_RUNSC)
        .expect_err("runsc is NOT registered — probe must fail");
    assert!(
        err.contains("no silent fallback"),
        "guidance must state the no-fallback contract: {err}"
    );
    assert!(
        err.contains("runsc install"),
        "guidance must carry the install command: {err}"
    );
    assert!(
        err.contains("https://gvisor.dev/docs/user_guide/install/"),
        "guidance must link the official install docs: {err}"
    );
    assert!(
        err.contains("registered runtimes:"),
        "guidance must name what IS registered: {err}"
    );
    // runc itself is fine; only the configured runtime matters.
    docker
        .probe(RUNTIME_RUNC)
        .expect("runc is registered — probe must pass");
    assert!(!docker.is_available(RUNTIME_RUNSC).unwrap());
}

#[test]
fn probe_daemon_reporting_no_runtimes_says_so() {
    // `docker info` can legitimately report `null` (older/odd daemons);
    // the fail-fast message must not misreport the registry contents.
    for payload in ["null", ""] {
        let docker = FakeInfoDocker::new(payload, 0, "");
        let registered = docker.registered().expect("info must succeed");
        assert!(
            registered.is_empty(),
            "payload {payload:?} must yield no runtimes"
        );
        let err = docker
            .probe(RUNTIME_RUNC)
            .expect_err("no runtimes registered — probe must fail");
        assert!(
            err.contains("(daemon reported none)"),
            "payload {payload:?}: guidance must say none registered: {err}"
        );
    }
}

#[test]
fn probe_daemon_unreachable_is_a_loud_error() {
    let docker = FakeInfoDocker::new(
        "{}",
        1,
        "Cannot connect to the Docker daemon at unix:///var/run/docker.sock.",
    );
    let err = docker
        .probe(RUNTIME_RUNC)
        .expect_err("daemon unreachable — probe must fail");
    assert!(err.contains("cannot probe"), "got: {err}");
    assert!(
        err.contains("Cannot connect to the Docker daemon"),
        "the daemon's own error must be surfaced: {err}"
    );
}

#[test]
fn probe_malformed_runtimes_output_is_an_error() {
    let docker = FakeInfoDocker::new("this-is-not-json", 0, "");
    let err = docker
        .probe(RUNTIME_RUNC)
        .expect_err("malformed output must fail");
    assert!(err.contains("cannot parse"), "got: {err}");
}

// ---------------------------------------------------------------------------
// 2. Staging disk watchdog (cap enforcement, boundary, disable switch)
// ---------------------------------------------------------------------------

fn watchdog_params<'a>(
    staging: &'a Path,
    watch_dir: &'a Path,
    disk_max_bytes: u64,
    time_limit_ms: u64,
) -> SandboxParams<'a> {
    let mut params = SandboxParams::new(
        "python:3.12-alpine",
        "prepass-hardening-test",
        "true",
        staging,
        512,
        time_limit_ms,
    );
    // The configured runtime must ride on the run args (pinned below).
    params.runtime = RUNTIME_RUNSC;
    params.watch_dir = Some(watch_dir);
    params.disk_max_bytes = disk_max_bytes;
    params
}

#[tokio::test]
async fn watchdog_kills_the_run_when_staging_exceeds_the_cap() {
    let docker = FakeRunDocker::new(300); // wait would allow 30 s if nothing kills
    let staging = tmpdir("wd-staging");
    let watch = tmpdir("wd-watch");
    let cap = 64 * 1024u64;
    // One file past the cap — the first 200 ms poll must catch it.
    let overshoot = 4096u64;
    std::fs::write(
        watch.join("filler.bin"),
        vec![b'x'; (cap + overshoot) as usize],
    )
    .unwrap();
    let expected = dir_size_bytes(&watch);
    assert_eq!(expected, cap + overshoot);

    let start = Instant::now();
    let outcome = run_sandbox_de_flaked(
        &docker.bin(),
        &watchdog_params(&staging, &watch, cap, 20_000),
    )
    .await
    .expect("run must complete (killed by the watchdog, not an error)");
    let elapsed = start.elapsed();

    assert_eq!(
        outcome.disk_exceeded,
        Some(expected),
        "the watchdog must report the observed size"
    );
    assert!(
        docker.was_killed(),
        "the container must have been killed via docker kill"
    );
    assert!(
        elapsed.as_secs() < 10,
        "the watchdog must fire on the first polls, not at the time limit (took {elapsed:?})"
    );

    // The hardening flags must ride on EVERY docker run.
    let runs = docker.run_calls();
    assert_eq!(runs.len(), 1);
    let args = &runs[0];
    assert!(
        args.windows(2)
            .any(|w| w[0] == "--runtime" && w[1] == RUNTIME_RUNSC),
        "the configured runtime must be passed explicitly: {args:?}"
    );
    assert!(
        args.iter().any(|a| a == "fsize=8388608"),
        "fsize ulimit must be 8 MiB in bytes: {args:?}"
    );
    assert!(
        args.iter().any(|a| a == "core=0"),
        "core dumps off: {args:?}"
    );

    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_dir_all(&watch);
}

#[tokio::test]
async fn watchdog_does_not_fire_at_exactly_the_cap() {
    // Boundary semantics: the cap is exceeded only when usage is STRICTLY
    // greater — a dir sitting exactly at the cap must not be killed.
    let docker = FakeRunDocker::new(10); // wait ~1 s, then finish cleanly
    let staging = tmpdir("wd-staging2");
    let watch = tmpdir("wd-watch2");
    let cap = 64 * 1024u64;
    std::fs::write(watch.join("exact.bin"), vec![b'x'; cap as usize]).unwrap();

    let outcome = run_sandbox_de_flaked(
        &docker.bin(),
        &watchdog_params(&staging, &watch, cap, 20_000),
    )
    .await
    .expect("run must complete");

    assert_eq!(
        outcome.disk_exceeded, None,
        "exactly-at-cap must NOT trip the watchdog"
    );
    assert!(!docker.was_killed(), "exactly-at-cap must NOT be killed");

    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_dir_all(&watch);
}

#[tokio::test]
async fn watchdog_is_disabled_when_the_cap_is_zero() {
    // SANDBOX_DISK_MAX_MB=0 → disk_max_bytes 0 → no polling, no kill,
    // even with usage far above any plausible cap.
    let docker = FakeRunDocker::new(5); // wait ~0.5 s, then finish cleanly
    let staging = tmpdir("wd-staging3");
    let watch = tmpdir("wd-watch3");
    std::fs::write(watch.join("big.bin"), vec![b'x'; 1024 * 1024]).unwrap();

    let outcome =
        run_sandbox_de_flaked(&docker.bin(), &watchdog_params(&staging, &watch, 0, 20_000))
            .await
            .expect("run must complete");

    assert_eq!(outcome.disk_exceeded, None, "cap 0 disables the watchdog");
    assert!(!docker.was_killed(), "cap 0 must never kill");

    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_dir_all(&watch);
}

#[test]
fn dir_size_never_follows_symlinks_out_of_the_watch_dir() {
    // A symlink pointing outside the watch dir must be counted by its own
    // (tiny) lstat size only — the watchdog can neither be tricked into
    // counting host files nor hung by a symlink loop.
    let watch = tmpdir("wd-symlink");
    let outside = tmpdir("wd-outside");
    std::fs::write(outside.join("huge.bin"), vec![b'x'; 5 * 1024 * 1024]).unwrap();
    std::os::unix::fs::symlink(outside.join("huge.bin"), watch.join("link-to-huge")).unwrap();
    // A symlink loop back into the watch dir itself.
    std::os::unix::fs::symlink(&watch, watch.join("loop")).unwrap();

    let size = dir_size_bytes(&watch);
    let link1 = std::fs::symlink_metadata(watch.join("link-to-huge"))
        .unwrap()
        .len();
    let link2 = std::fs::symlink_metadata(watch.join("loop")).unwrap().len();
    assert_eq!(
        size,
        link1 + link2,
        "symlinks must count as themselves, never their targets"
    );

    let _ = std::fs::remove_dir_all(&watch);
    let _ = std::fs::remove_dir_all(&outside);
}
