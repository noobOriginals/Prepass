//! Docker sandbox runner (docs/PLAN.md §5, hardening in docs/SECURITY.md).
//!
//! Design notes and contracts:
//! - One container invocation per run (per subtask), pinned base images.
//! - `--network none`, `--read-only` rootfs, `--cap-drop ALL`,
//!   `--security-opt no-new-privileges`, non-root `1000:1000`, CPU/pid/memory
//!   limits, swap disabled. Untrusted code NEVER runs on the host.
//! - `--runtime=<SANDBOX_RUNTIME>` is passed explicitly on every container:
//!   the runtime is chosen by the operator (`runc` or `runsc`/gVisor) and is
//!   probed at worker startup — never inherited implicitly, never silently
//!   substituted (see `crate::runtime`).
//! - An explicit seccomp profile (`docker/seccomp-sandbox.json`, embedded via
//!   `crate::seccomp`) is passed as `--security-opt seccomp=<host path>`. If
//!   the daemon rejects explicit profiles (some do — e.g. OrbStack rejects
//!   `seccomp=default`), the worker logs a warning and falls back to the
//!   daemon default profile for the rest of the process lifetime. This
//!   seccomp fallback is intentional (unlike the runtime probe, which fails
//!   fast).
//! - `--ulimit fsize=<bytes>` + `--ulimit core=0` bound per-file
//!   writes and disable core dumps at the container level, in addition to the
//!   in-wrapper `ulimit -f` (shell units are 512-byte blocks — 16384 blocks =
//!   8 MiB; the docker `--ulimit` value is raw bytes — see `FILESIZE_LIMIT_BYTES`).
//!   The fsize cap defaults to 8 MiB for every container; a language's
//!   COMPILE phase may raise it via its registry spec (Go's compiler writes
//!   larger intermediate archives — Phase 12). Run containers always keep
//!   the default.
//! - Staging disk watchdog: while the container runs, the worker polls the
//!   per-run staging dir (worker-side view) every `DISK_POLL_INTERVAL_MS`;
//!   on exceed it kills the container and reports `disk_exceeded` so the
//!   caller fails the run with a clear reason. Covers compile, run and
//!   evaluator phases (all go through `run_sandbox`). The cap is best-effort:
//!   a fast writer can overshoot by up to one poll interval of writes.
//! - The per-run staging dir (sources, inputs, outputs) is a host bind
//!   mount at `/work`. OrbStack and Docker Desktop do not reliably serve
//!   `docker cp` from tmpfs mounts inside a container, so a host bind mount
//!   is used instead. R-phase 1 (finding C1): the mounted dir is the run's
//!   OWN staging subdir (per-run isolation — `runner::StagingGuard`), not
//!   the shared run root; the mount root is no longer world-writable (the
//!   run root is worker-private 0700 and never mounted) — see
//!   `runner::safepath` for the mode scheme + the write guards.
//! - The wrapper script probes the cgroup peak-memory files (see
//!   `runner::run_wrapper`) and writes `.peakmem`, then exits with the
//!   program's exit code, so the verdict can distinguish runtime error
//!   (non-zero exit) from kill (our timeout, the disk watchdog, or the
//!   kernel OOM killer — inspect-driven, with an exit-137 fallback for
//!   runtimes whose cgroup layout lacks peak files, e.g. gVisor).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::process::Command;

/// Per-file size cap in BYTES, enforced at the container level via
/// `--ulimit fsize=<bytes>` (the docker ulimit value is raw bytes) and
/// inside the wrapper via `ulimit -f 16384` (shell/POSIX units are 512-byte
/// blocks: 16384 × 512 = 8 MiB — verified empirically on alpine/busybox ash
/// and docker 29: the container reports `ulimit -f` = 16384 for an 8 MiB
/// fsize limit). Matches the read-back cap `MAX_OUTPUT_FILE_BYTES` in the
/// runner so a program cannot write past what the judge will read.
pub const FILESIZE_LIMIT_BYTES: u64 = 8 * 1024 * 1024;

/// Staging-disk watchdog polling interval. Smaller = tighter cap adherence,
/// more filesystem walks; the staging dirs are small, so 200 ms is cheap.
const DISK_POLL_INTERVAL_MS: u64 = 200;

/// Set once a daemon has been observed rejecting the explicit seccomp
/// profile; subsequent containers skip the flag for the process lifetime
/// (daemon capability does not change mid-flight). Reset only by tests.
static SECCOMP_PROFILE_UNSUPPORTED: AtomicBool = AtomicBool::new(false);

/// Test hook: clear the "daemon rejects seccomp profiles" memory.
#[doc(hidden)]
pub fn reset_seccomp_fallback_state() {
    SECCOMP_PROFILE_UNSUPPORTED.store(false, Ordering::Relaxed);
}

/// True when the daemon has been observed rejecting explicit seccomp
/// profiles (the graceful-fallback path was taken).
pub fn seccomp_profile_unsupported() -> bool {
    SECCOMP_PROFILE_UNSUPPORTED.load(Ordering::Relaxed)
}

#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    #[error("docker spawn failed: {0}")]
    Spawn(String),
    #[error("docker wait failed: {0}")]
    Wait(String),
    #[error("docker inspect failed: {0}")]
    Inspect(String),
    #[error("docker rm failed: {0}")]
    Cleanup(String),
}

/// Everything the runner produced for one container invocation.
#[derive(Debug)]
pub struct SandboxOutcome {
    /// True when the worker killed the container because the hard kill
    /// deadline (`time_limit_ms + JUDGE_KILL_GRACE_MS`) was reached —
    /// verdict: time_limit_exceeded.
    pub timed_out: bool,
    /// True when the kernel OOM-killed the container.
    pub oom_killed: bool,
    /// Container lifetime in milliseconds: FinishedAt minus StartedAt (exact
    /// timestamps from docker inspect, so the host's docker-spawn overhead is
    /// never counted). Still includes container init + wrapper startup — it
    /// is the FALLBACK timing basis only.
    pub wall_time_ms: u64,
    /// In-container PROGRAM time in milliseconds (Phase 11): the run wrapper
    /// timestamps around the program exec (via `/proc/uptime`) and writes the
    /// delta to `.etime` — the same mechanism as `.peakmem`. This excludes
    /// container boot + shell startup, so the overhead never eats the scoring
    /// budget. None when the container was killed before the wrapper could
    /// write it (timeout/OOM/watchdog kills) or the runtime exposes no
    /// `/proc/uptime`.
    pub program_time_ms: Option<u64>,
    /// Program exit code as reported by docker inspect (-1 if unknown).
    pub exit_code: i32,
    /// Peak memory in bytes (from the cgroup peak file the wrapper probed,
    /// or None when the run was killed before the wrapper could write it or
    /// the runtime exposes no peak file — e.g. some gVisor configurations).
    pub memory_peak_bytes: Option<u64>,
    /// Some(bytes) when the staging disk watchdog killed the container
    /// because the per-run staging dir exceeded the cap. The caller must
    /// fail the run (verdict/detail: disk limit exceeded) — never score it.
    pub disk_exceeded: Option<u64>,
}

pub struct SandboxParams<'a> {
    pub image: &'a str,
    /// Container name (unique per run — used for liveness and cleanup).
    pub name: &'a str,
    /// Shell script executed inside the container (`sh -c <script>`).
    pub command: &'a str,
    /// Host-side staging dir mounted at `/work` (rw). Everything the
    /// untrusted program creates or reads lives under it. R-phase 1: this
    /// is the run's OWN staging subdir (per-run isolation) — never the
    /// shared run root.
    pub staging_dir: &'a Path,
    /// WORKER-side dir where the wrapper's captures (`.peakmem`, `.etime`,
    /// `stdout.txt`, …) are read back from (default: the staging dir
    /// itself). R-phase 1: the per-run staging dir — the container-side
    /// `/work` IS this dir (the two views of the same directory), so the
    /// mounted `/work` layout must match it.
    pub capture_dir: &'a Path,
    /// Memory limit in MB (enforced via --memory/--memory-swap).
    pub memory_limit_mb: i64,
    /// Scoring window — the subtask's `time_limit_ms`. NOT the kill bound
    /// anymore (Phase 11): TLE classification is based on the measured
    /// in-container program time; this value is the scoring basis.
    pub time_limit_ms: u64,
    /// Hard kill deadline in milliseconds (Phase 11): the worker kills the
    /// container when this bound is reached. The runner sets it to
    /// `time_limit_ms + JUDGE_KILL_GRACE_MS` so a program that slightly
    /// overshoots the scoring limit can still exit on its own (and be
    /// classified by its measured time). Defaults to `time_limit_ms` —
    /// killing exactly at the limit, the pre-Phase-11 behavior.
    pub kill_deadline_ms: u64,
    /// CPU limit (default 1).
    pub cpus: f32,
    /// Pids limit (default 256) — fork-bomb protection.
    pub pids_limit: u32,
    /// Read-only rootfs (default true — keep it!).
    pub read_only_rootfs: bool,
    /// OCI runtime to spawn the container with (always passed explicitly —
    /// see `crate::runtime`). Default `runc`; the runner sets it from
    /// `WorkerConfig::sandbox_runtime`.
    pub runtime: &'a str,
    /// HOST path of the seccomp profile file for
    /// `--security-opt seccomp=<path>` (None → daemon default). The runner
    /// stages the file via `crate::seccomp::ensure_profile`.
    pub seccomp_profile_host_path: Option<&'a Path>,
    /// WORKER-side staging dir the disk watchdog polls. This is the
    /// worker-visible view of the run dir (identical to `staging_dir` for a
    /// host-run worker; for a containerized worker it is the in-container
    /// path, which IS visible from the worker, unlike the host path).
    pub watch_dir: Option<&'a Path>,
    /// Staging disk cap in BYTES for the watchdog (0 disables it). The
    /// runner sets it from `WorkerConfig::disk_max_mb`.
    pub disk_max_bytes: u64,
    /// Per-file size cap in BYTES for this container (`--ulimit fsize`, raw
    /// bytes — the docker value; the in-wrapper `ulimit -f` uses 512-byte
    /// blocks). Defaults to [`FILESIZE_LIMIT_BYTES`] (8 MiB) for every run
    /// container; the COMPILE phase of a language may raise it via its
    /// registry spec (Go's compiler writes >8 MiB intermediate archives —
    /// Phase 12). Run containers always keep the default: a submission's own
    /// output stays capped at what the worker reads back.
    pub fsize_limit_bytes: u64,
}

impl<'a> SandboxParams<'a> {
    pub fn new(
        image: &'a str,
        name: &'a str,
        command: &'a str,
        staging_dir: &'a Path,
        memory_limit_mb: i64,
        time_limit_ms: u64,
    ) -> Self {
        Self {
            image,
            name,
            command,
            staging_dir,
            capture_dir: staging_dir,
            memory_limit_mb,
            time_limit_ms,
            kill_deadline_ms: time_limit_ms,
            cpus: 1.0,
            pids_limit: 256,
            read_only_rootfs: true,
            runtime: crate::runtime::RUNTIME_RUNC,
            seccomp_profile_host_path: None,
            watch_dir: None,
            disk_max_bytes: 0,
            fsize_limit_bytes: FILESIZE_LIMIT_BYTES,
        }
    }
}

/// Run one sandbox container. Always attempts cleanup, even on error.
pub async fn run_sandbox(
    docker_bin: &str,
    params: &SandboxParams<'_>,
) -> Result<SandboxOutcome, SandboxError> {
    let start = Instant::now();

    // 1. Spawn the container (with one graceful retry when the daemon
    //    rejects the explicit seccomp profile).
    let container_id = spawn_container(docker_bin, params).await?;

    // 2. Wait with a hard timeout; poll the staging dir for the disk
    //    watchdog; kill on expiry/exceed. The kill bound is the Phase 11
    //    hard deadline (`time_limit_ms + grace`), never the scoring limit
    //    itself — a program slightly past its limit may still exit on its
    //    own and be classified by its measured in-container time.
    let kill_deadline_ms = params.kill_deadline_ms.max(params.time_limit_ms);
    let mut timed_out = false;
    let mut disk_exceeded: Option<u64> = None;
    {
        let mut child = Command::new(docker_bin)
            .args(["wait", &container_id])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| SandboxError::Spawn(e.to_string()))?;
        let deadline = Instant::now() + Duration::from_millis(kill_deadline_ms);
        let mut ticker = tokio::time::interval(Duration::from_millis(DISK_POLL_INTERVAL_MS));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            match child.try_wait() {
                Ok(Some(_)) => break, // container finished on its own
                Ok(None) => {}
                Err(e) => return Err(SandboxError::Wait(e.to_string())),
            }
            if Instant::now() >= deadline {
                // Hard time limit — kill and classify as timed out.
                kill_container(docker_bin, &container_id).await;
                let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
                timed_out = true;
                break;
            }
            if params.disk_max_bytes > 0 {
                if let Some(watch_dir) = params.watch_dir {
                    let dir = watch_dir.to_path_buf();
                    let size = tokio::task::spawn_blocking(move || dir_size_bytes(&dir))
                        .await
                        .unwrap_or(0);
                    if size > params.disk_max_bytes {
                        // Staging disk watchdog — kill and report.
                        kill_container(docker_bin, &container_id).await;
                        let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
                        disk_exceeded = Some(size);
                        break;
                    }
                }
            }
        }
    }

    // 3. Inspect for OOM + exit code + exact container timestamps.
    let (oom_killed, exit_code, started_at, finished_at) =
        inspect_state(docker_bin, &container_id).await?;

    // 4. Remove the container (best effort — failure is logged, not fatal).
    let _ = Command::new(docker_bin)
        .args(["rm", "-f", &container_id])
        .output()
        .await;

    let wall_time_ms = match (started_at, finished_at) {
        (Some(s), Some(f)) if f >= s => (f - s).num_milliseconds().max(0) as u64,
        _ => start.elapsed().as_millis() as u64, // fallback: host wall clock
    };

    let memory_peak_bytes = read_peak_memory_bytes(params.capture_dir);
    let program_time_ms = read_program_time_ms(params.capture_dir);

    Ok(SandboxOutcome {
        timed_out,
        oom_killed,
        exit_code,
        wall_time_ms,
        program_time_ms,
        memory_peak_bytes,
        disk_exceeded,
    })
}

/// Spawn the sandbox container. On a daemon that rejects the explicit
/// seccomp profile (seccomp-related stderr), logs a clear warning,
/// remembers the limitation for the process lifetime, best-effort removes
/// any half-created container, and retries once WITHOUT the profile (the
/// daemon default applies). Any other failure propagates.
async fn spawn_container(
    docker_bin: &str,
    params: &SandboxParams<'_>,
) -> Result<String, SandboxError> {
    let use_seccomp = params.seccomp_profile_host_path.is_some()
        && !SECCOMP_PROFILE_UNSUPPORTED.load(Ordering::Relaxed);

    // Clear any leftover container with this name first (Phase 11): a
    // previous attempt of the SAME job — e.g. after a crash recovery or a
    // transient-failure retry — may have left one running or exited, and
    // `docker run` would fail with "name already in use". Best effort: a
    // genuine spawn failure still propagates below.
    let _ = Command::new(docker_bin)
        .args(["rm", "-f", params.name])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .await;

    let out = Command::new(docker_bin)
        .args(build_run_args(params, use_seccomp))
        .output()
        .await
        .map_err(|e| SandboxError::Spawn(e.to_string()))?;
    if out.status.success() {
        return container_id_from(&out);
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();

    if use_seccomp && stderr.to_lowercase().contains("seccomp") {
        tracing::warn!(
            error = %stderr,
            "docker daemon rejected the explicit seccomp profile — falling back to \
             the daemon default profile for subsequent containers (intentional \
             fallback; see docs/SECURITY.md §seccomp). Use a daemon that supports \
             seccomp profiles for the hardened configuration."
        );
        SECCOMP_PROFILE_UNSUPPORTED.store(true, Ordering::Relaxed);
        // A failed `docker run` can leave a half-created container behind;
        // clear the name before retrying (best effort).
        let _ = Command::new(docker_bin)
            .args(["rm", "-f", params.name])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .await;
        let out = Command::new(docker_bin)
            .args(build_run_args(params, false))
            .output()
            .await
            .map_err(|e| SandboxError::Spawn(e.to_string()))?;
        if !out.status.success() {
            return Err(SandboxError::Spawn(format!(
                "docker run failed ({}): {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        return container_id_from(&out);
    }

    Err(SandboxError::Spawn(format!(
        "docker run failed ({}): {}",
        out.status, stderr
    )))
}

fn container_id_from(out: &std::process::Output) -> Result<String, SandboxError> {
    let container_id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if container_id.is_empty() {
        return Err(SandboxError::Spawn(
            "docker run produced no container id".into(),
        ));
    }
    Ok(container_id)
}

async fn kill_container(docker_bin: &str, container_id: &str) {
    let _ = Command::new(docker_bin)
        .args(["kill", container_id])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .await;
}

/// Build the `docker run` argument list. `use_seccomp` controls whether the
/// explicit profile flag is included (graceful daemon fallback).
fn build_run_args(params: &SandboxParams<'_>, use_seccomp: bool) -> Vec<String> {
    let mut run_args: Vec<String> = vec![
        "run".into(),
        "-d".into(),
        "--name".into(),
        params.name.to_string(),
        // Explicit runtime — never inherited from a daemon default that
        // could change underneath the worker (crate::runtime).
        "--runtime".into(),
        params.runtime.to_string(),
    ];
    if params.read_only_rootfs {
        run_args.push("--read-only".into());
    }
    run_args.extend([
        "--network".into(),
        "none".into(),
        "--tmpfs".into(),
        "/tmp:rw,size=24m,uid=1000,gid=1000".into(),
        "--memory".into(),
        format!("{}m", params.memory_limit_mb),
        "--memory-swap".into(),
        format!("{}m", params.memory_limit_mb),
        "--cpus".into(),
        params.cpus.to_string(),
        "--pids-limit".into(),
        params.pids_limit.to_string(),
        // Container-level file-size cap (bytes) + no core dumps — bounds
        // disk fill even if the in-wrapper ulimit is bypassed (units:
        // docker --ulimit values are raw bytes; see FILESIZE_LIMIT_BYTES).
        // The cap is per-container: run containers keep the 8 MiB default,
        // the Go compile phase raises it via its registry spec (Phase 12).
        "--ulimit".into(),
        format!("fsize={}", params.fsize_limit_bytes),
        "--ulimit".into(),
        "core=0".into(),
        "--cap-drop".into(),
        "ALL".into(),
        "--security-opt".into(),
        "no-new-privileges".into(),
    ]);
    if use_seccomp {
        if let Some(profile) = params.seccomp_profile_host_path {
            run_args.extend([
                "--security-opt".into(),
                format!("seccomp={}", profile.to_string_lossy()),
            ]);
        }
    }
    run_args.extend([
        "--user".into(),
        // Single source of truth for the sandbox uid/gid — the staging mode
        // scheme (crate::safepath) chowns the per-run dirs to exactly this.
        format!(
            "{}:{}",
            crate::safepath::SANDBOX_UID,
            crate::safepath::SANDBOX_GID
        ),
        "-w".into(),
        "/work".into(),
        "-v".into(),
        format!(
            "{}:/work:rw",
            params.staging_dir.to_string_lossy().replace('\'', "'\\''")
        ),
        params.image.into(),
        "sh".into(),
        "-c".into(),
        params.command.into(),
    ]);
    run_args
}

/// Recursively sum regular-file sizes under `path` (bytes). Symlinks are
/// counted by their own (lstat) size, never followed — a malicious program
/// must not be able to turn the watchdog walk into a symlink-loop hang.
/// Errors (missing dir, races with deletion) count as 0 for that entry —
/// the watchdog is best-effort by design.
pub fn dir_size_bytes(path: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            // symlink_metadata (lstat): never follow links — a malicious
            // program must not be able to turn the walk into a loop.
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// Read peak memory from the capture dir (written by the wrapper as
/// `.peakmem`; bytes, plain decimal).
pub fn read_peak_memory_bytes(capture_dir: &Path) -> Option<u64> {
    let path = capture_dir.join(".peakmem");
    // M2/R4-3 + Phase 34: symlinked OR non-owner-writable captures are
    // tampering — treat them as ABSENT (the documented OOM fallback —
    // OOMKilled/exit-137 — still enforces the gate) instead of reading a
    // planted value. Full rationale: `capture_is_trusted`.
    if !capture_is_trusted(&path) {
        return None;
    }
    let content = std::fs::read_to_string(path).ok()?;
    content.trim().parse().ok()
}

/// Read the in-container program time (Phase 11) from the capture dir —
/// written by the run wrapper as `.etime` (milliseconds, plain decimal).
/// None when the wrapper was killed before it could write the file, the
/// capture is tampered (see `capture_is_trusted`), or the runtime exposes
/// no usable clock (see `runner::uptime_ms_fn`).
pub fn read_program_time_ms(capture_dir: &Path) -> Option<u64> {
    let path = capture_dir.join(".etime");
    // M2/R4-3 + Phase 34: the guard from `read_peak_memory_bytes` — a
    // tampered capture is treated as ABSENT (the wall-time fallback
    // applies, which never favors the program) instead of trusting a
    // planted value.
    if !capture_is_trusted(&path) {
        return None;
    }
    let content = std::fs::read_to_string(path).ok()?;
    content.trim().parse().ok()
}

/// M2/R4-3 capture-read guard: `true` only for a REGULAR, owner-WRITABLE
/// file at `path`. A stat error (missing file, races with deletion) answers
/// false — the callers' absent-file behavior is unchanged.
///
/// Two tampering modes, one lstat:
///
/// - **Symlinks (Phase 34, the Phase 9 deferred finding):** the capture dir
///   is a HOST path and a sandbox program can pre-create `.peakmem`/`.etime`
///   as a symlink whose absolute target resolves against the HOST filesystem
///   at read-back time. A symlinked capture is tampering: treat as ABSENT
///   (the documented wall-time/OOM fallbacks still apply) instead of
///   reading host files.
/// - **Missing owner-write (M2/R4-3):** the wrapper's own capture writes are
///   ALWAYS owner-writable — fresh 0644 under the wrappers' pinned
///   `umask 022` (`runner::run_wrapper` / the evaluator wrapper). A capture
///   WITHOUT the owner-write bit was not written by the wrapper: the program
///   planted it read-only (444) and — because it OWNS its run dir in
///   production (chown 1000:1000 — `safepath::prepare_run_dir`;
///   `--user 1000:1000` — docker) — can lock the dir (`chmod . 0555`; owner
///   chmod always succeeds, chmod is seccomp-allowed). Unlink needs `w` on
///   the DIRECTORY regardless of the file's mode or ownership, so the
///   wrapper's `rm -f` then fails with EACCES and the planted capture
///   SURVIVES — `rm -f` alone therefore cannot achieve "a forged value is
///   never read" (R4-3). Rejecting non-owner-writable captures closes every
///   plant-mode × dir-lock combination:
///   - 444 plant + locked dir → rejected here → None → wall-time/OOM
///     fallback (never favors the program);
///   - 0644/0600 plant + locked dir → the wrapper's O_TRUNC write still
///     succeeds (an existing owner-writable file truncates without dir `w`)
///     → the REAL value;
///   - no plant → fresh 0644 → the real value.
///
/// Honest residuals (documented, plan phase 4): a same-uid background child
/// could rewrite a capture AFTER the wrapper's write and before container
/// exit — out of scope (neither `rm -f` nor a per-run nonce closes that);
/// and under a runtime WITHOUT cgroup counters (runsc), a dir-locked run
/// with an owner-writable plant keeps the planted value for `.peakmem` —
/// it affects only the REPORTED `memory_kb` (memory feeds no score; a huge
/// plant could flip the verdict to memory_limit_exceeded via
/// `peak_over_limit`, self-harm only), and the hard gate stays
/// cgroup-enforced (see `runner::peak_probe`).
///
/// Unix-only project (Linux/Docker): the mode check follows the same
/// `#[cfg(unix)]` gating as the libc primitives in `safepath`.
fn capture_is_trusted(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o200 != 0
    }
    #[cfg(not(unix))]
    {
        // The sandbox exists only on unix (Linux/Docker) — off-platform
        // there are no capture dirs to mode-guard; the Phase 34 symlink
        // rule above still applies.
        let _ = meta;
        true
    }
}

async fn inspect_state(
    docker_bin: &str,
    id: &str,
) -> Result<
    (
        bool,
        i32,
        Option<chrono::DateTime<chrono::Utc>>,
        Option<chrono::DateTime<chrono::Utc>>,
    ),
    SandboxError,
> {
    let out = Command::new(docker_bin)
        .args([
            "inspect",
            "--format",
            "{{.State.OOMKilled}}|{{.State.ExitCode}}|{{.State.StartedAt}}|{{.State.FinishedAt}}",
            id,
        ])
        .output()
        .await
        .map_err(|e| SandboxError::Inspect(e.to_string()))?;
    if !out.status.success() {
        return Err(SandboxError::Inspect(format!(
            "docker inspect failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let mut parts = text.splitn(4, '|');
    let oom = parts.next().map(|s| s == "true").unwrap_or(false);
    let code = parts
        .next()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(-1);
    let parse_ts = |s: Option<&str>| -> Option<chrono::DateTime<chrono::Utc>> {
        let s = s?.trim();
        if s.is_empty() {
            return None;
        }
        chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|dt| dt.with_timezone(&chrono::Utc))
    };
    let started_at = parse_ts(parts.next());
    let finished_at = parse_ts(parts.next());
    Ok((oom, code, started_at, finished_at))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A fake docker CLI that records every invocation's args (one arg per
    /// line, `===CALL===` between invocations) and behaves like a daemon for
    /// the subcommands run_sandbox uses. `reject_seccomp` makes `run` fail
    /// with a seccomp-related error whenever the seccomp flag is present —
    /// the OrbStack-style daemon quirk.
    struct FakeDocker {
        dir: PathBuf,
        log: PathBuf,
    }

    impl FakeDocker {
        fn new(reject_seccomp: bool) -> FakeDocker {
            let dir = std::env::temp_dir().join(format!(
                "prepass-fake-docker-{}",
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let log = dir.join("calls.log");
            let script = dir.join("docker");
            let reject = if reject_seccomp { "1" } else { "0" };
            std::fs::write(
                &script,
                format!(
                    r#"#!/bin/sh
printf '%s\n' "$@" >> {log}
echo '===CALL===' >> {log}
cmd="$1"
shift
case "$cmd" in
  run)
    for a in "$@"; do
      case "$a" in
        seccomp=*)
          if [ "{reject}" = "1" ]; then
            echo "docker: Error response from daemon: seccomp: profile not supported by this daemon" >&2
            exit 125
          fi
          ;;
      esac
    done
    echo fakecontainerid
    ;;
  wait)
    exit 0
    ;;
  inspect)
    echo "false|0|2026-01-01T00:00:00Z|2026-01-01T00:00:01Z"
    ;;
  rm|kill)
    exit 0
    ;;
  *)
    exit 0
    ;;
esac
"#,
                    log = log.display(),
                    reject = reject,
                ),
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            FakeDocker { dir, log }
        }

        fn bin(&self) -> String {
            self.dir.join("docker").to_string_lossy().to_string()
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

    impl Drop for FakeDocker {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn params_with_seccomp<'a>(staging: &'a Path, profile: &'a Path) -> SandboxParams<'a> {
        let mut params = SandboxParams::new(
            "python:3.12-alpine",
            "prepass-test-container",
            "true",
            staging,
            512,
            5_000,
        );
        params.seccomp_profile_host_path = Some(profile);
        params
    }

    /// One sequential test covering the whole seccomp-flag lifecycle: the
    /// flag is passed when the daemon supports profiles; on a daemon that
    /// rejects it the run retries without the flag (graceful fallback) and
    /// later runs skip the flag entirely. Sequential on purpose — the
    /// "daemon rejected profiles" memory is process-global.
    #[tokio::test]
    async fn seccomp_profile_flag_and_daemon_fallback() {
        reset_seccomp_fallback_state();
        let staging = std::env::temp_dir().join(format!(
            "prepass-test-staging-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&staging).unwrap();
        let profile = staging.join(".seccomp-sandbox.json");
        std::fs::write(&profile, "{}").unwrap();

        // --- Phase 1: a daemon that supports the profile gets the flag. ---
        let ok_daemon = FakeDocker::new(false);
        run_sandbox(&ok_daemon.bin(), &params_with_seccomp(&staging, &profile))
            .await
            .expect("run must succeed against a supporting daemon");
        let runs = ok_daemon.run_calls();
        assert_eq!(runs.len(), 1);
        assert!(
            runs[0].iter().any(|a| a.starts_with("seccomp=")),
            "run must carry the profile flag: {:?}",
            runs[0]
        );
        // The runtime + ulimit hardening is always passed explicitly.
        assert!(
            runs[0].windows(2).any(|w| w[0] == "--runtime"),
            "{:?}",
            runs[0]
        );
        assert!(
            runs[0].iter().any(|a| a.starts_with("fsize=")),
            "{:?}",
            runs[0]
        );
        assert!(runs[0].iter().any(|a| a == "core=0"), "{:?}", runs[0]);
        assert!(!seccomp_profile_unsupported());
        drop(ok_daemon);

        // --- Phase 2: a daemon that rejects the profile → warn + retry. ---
        reset_seccomp_fallback_state();
        let rejecting = FakeDocker::new(true);
        let outcome = run_sandbox(&rejecting.bin(), &params_with_seccomp(&staging, &profile))
            .await
            .expect("run must succeed after the seccomp fallback retry");
        assert_eq!(outcome.exit_code, 0);
        let runs = rejecting.run_calls();
        assert_eq!(runs.len(), 2, "expected one retry: {runs:?}");
        assert!(
            runs[0].iter().any(|a| a.starts_with("seccomp=")),
            "first attempt must carry the profile: {:?}",
            runs[0]
        );
        assert!(
            !runs[1].iter().any(|a| a.starts_with("seccomp=")),
            "retry must drop the profile: {:?}",
            runs[1]
        );

        // --- Phase 3: the limitation is remembered for the process
        // lifetime — later runs never attempt the flag again. ---
        run_sandbox(&rejecting.bin(), &params_with_seccomp(&staging, &profile))
            .await
            .expect("second run must succeed");
        let runs = rejecting.run_calls();
        assert_eq!(
            runs.len(),
            3,
            "expected exactly one run for the remembered-fallback call: {runs:?}"
        );
        assert!(
            !runs[2].iter().any(|a| a.starts_with("seccomp=")),
            "later runs must skip the profile entirely: {:?}",
            runs[2]
        );
        assert!(seccomp_profile_unsupported());

        reset_seccomp_fallback_state();
        let _ = std::fs::remove_dir_all(&staging);
    }

    #[test]
    fn dir_size_counts_files_and_ignores_symlink_loops() {
        let dir =
            std::env::temp_dir().join(format!("prepass-dirsize-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("f1"), vec![0u8; 100]).unwrap();
        std::fs::write(dir.join("a/b/f2"), vec![0u8; 250]).unwrap();
        // Symlink loop: a/link -> the dir itself. Must not hang and must
        // never be followed (counted by its own lstat size only).
        std::os::unix::fs::symlink(&dir, dir.join("a/link")).unwrap();
        let link_len = std::fs::symlink_metadata(dir.join("a/link")).unwrap().len();
        assert_eq!(dir_size_bytes(&dir), 350 + link_len);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dir_size_missing_dir_is_zero() {
        assert_eq!(dir_size_bytes(Path::new("/nonexistent/prepass-test")), 0);
    }

    /// Phase 12 (reviewer-added): the container-level per-file cap renders
    /// from `SandboxParams::fsize_limit_bytes` in RAW BYTES (the docker
    /// `--ulimit` unit — NOT the shell's 512-byte blocks). Default = 8 MiB
    /// for every run container; a language's compile spec may raise it (Go:
    /// 64 MiB) without touching any other container.
    #[test]
    fn fsize_limit_renders_raw_bytes_per_container() {
        assert_eq!(FILESIZE_LIMIT_BYTES, 8 * 1024 * 1024);
        let staging = std::env::temp_dir();

        // Default params (what every RUN container uses) → 8 MiB in bytes.
        let default_params = SandboxParams::new("img", "c-default", "true", &staging, 512, 1000);
        let args = build_run_args(&default_params, false);
        assert_eq!(
            ulimit_values(&args).get("fsize").map(String::as_str),
            Some("8388608"),
            "default container cap must be 8 MiB in raw bytes: {args:?}"
        );
        assert_eq!(
            ulimit_values(&args).get("core").map(String::as_str),
            Some("0"),
            "core=0 must survive: {args:?}"
        );

        // The raised cap (Go compile spec) → 64 MiB in bytes, still raw.
        let mut raised = SandboxParams::new("img", "c-raised", "true", &staging, 512, 1000);
        raised.fsize_limit_bytes = crate::languages::GO_COMPILE_FSIZE_LIMIT_BYTES;
        let args = build_run_args(&raised, false);
        assert_eq!(
            ulimit_values(&args).get("fsize").map(String::as_str),
            Some("67108864"),
            "raised cap must render as raw bytes (64 MiB): {args:?}"
        );
        assert_eq!(
            ulimit_values(&args).get("core").map(String::as_str),
            Some("0"),
            "core=0 must survive the raised cap: {args:?}"
        );
    }

    /// Collect `--ulimit name=value` pairs into a name → value map.
    fn ulimit_values(args: &[String]) -> std::collections::HashMap<String, String> {
        let mut map = std::collections::HashMap::new();
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            if arg == "--ulimit" {
                if let Some(value) = iter.next() {
                    if let Some((name, val)) = value.split_once('=') {
                        map.insert(name.to_string(), val.to_string());
                    }
                }
            }
        }
        map
    }
}
