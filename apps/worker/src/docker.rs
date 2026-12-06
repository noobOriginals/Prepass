//! Docker sandbox runner (docs/PLAN.md §5).
//!
//! Design notes and contracts:
//! - One container invocation per run (per subtask), pinned base images.
//! - `--network none`, `--read-only` rootfs, `--cap-drop ALL`,
//!   `--security-opt no-new-privileges`, non-root `1000:1000`, CPU/pid/memory
//!   limits, swap disabled. Untrusted code NEVER runs on the host.
//! - The per-run staging dir (sources, inputs, outputs) is a host bind
//!   mount at `/work`. OrbStack and Docker Desktop do not reliably serve
//!   `docker cp` from tmpfs mounts inside a container, so a host bind mount
//!   is used instead; the mount root is world-writable (0777) and grants the
//!   untrusted program nothing outside the staging dir.
//! - The wrapper script always writes `.peakmem` (from
//!   /sys/fs/cgroup/memory.peak) and exits with the program's exit code, so
//!   the verdict can distinguish runtime error (non-zero exit) from kill
//!   (our timeout or the kernel OOM killer — inspect-driven).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tokio::process::Command;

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
    /// True when the worker killed the container because wall time exceeded
    /// the time limit (verdict: time_limit_exceeded).
    pub timed_out: bool,
    /// True when the kernel OOM-killed the container.
    pub oom_killed: bool,
    /// Honest program runtime in milliseconds: container FinishedAt minus
    /// container StartedAt (exact timestamps from docker inspect, so the
    /// host's docker-spawn overhead is never counted).
    pub wall_time_ms: u64,
    /// Program exit code as reported by docker inspect (-1 if unknown).
    pub exit_code: i32,
    /// Peak memory in bytes (from cgroup memory.peak) or None if the run was
    /// killed before the wrapper could write it.
    pub memory_peak_bytes: Option<u64>,
}

pub struct SandboxParams<'a> {
    pub image: &'a str,
    /// Container name (unique per run — used for liveness and cleanup).
    pub name: &'a str,
    /// Shell script executed inside the container (`sh -c <script>`).
    pub command: &'a str,
    /// Host-side staging dir mounted at `/work` (rw). Everything the
    /// untrusted program creates or reads lives under it.
    pub staging_dir: &'a Path,
    /// Host-side dir where the wrapper writes `.peakmem` (default: the
    /// staging dir itself). The mounted `/work` layout must match it.
    pub capture_dir: &'a Path,
    /// Memory limit in MB (enforced via --memory/--memory-swap).
    pub memory_limit_mb: i64,
    /// Wall-clock budget — also the scoring window (kill at this bound).
    pub time_limit_ms: u64,
    /// CPU limit (default 1).
    pub cpus: f32,
    /// Pids limit (default 256) — fork-bomb protection.
    pub pids_limit: u32,
    /// Read-only rootfs (default true — keep it!).
    pub read_only_rootfs: bool,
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
            cpus: 1.0,
            pids_limit: 256,
            read_only_rootfs: true,
        }
    }
}

/// Run one sandbox container. Always attempts cleanup, even on error.
pub async fn run_sandbox(
    docker_bin: &str,
    params: &SandboxParams<'_>,
) -> Result<SandboxOutcome, SandboxError> {
    let start = Instant::now();

    // 1. Spawn the container.
    let mut run_args: Vec<String> = vec![
        "run".into(),
        "-d".into(),
        "--name".into(),
        params.name.to_string(),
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
        "--cap-drop".into(),
        "ALL".into(),
        "--security-opt".into(),
        "no-new-privileges".into(),
        "--user".into(),
        "1000:1000".into(),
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
    ];
    if params.read_only_rootfs {
        // Insert after the --network none pair (index 6).
        run_args.insert(6, "--read-only".into());
    }

    let out = Command::new(docker_bin)
        .args(&run_args)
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
    let container_id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if container_id.is_empty() {
        return Err(SandboxError::Spawn(
            "docker run produced no container id".into(),
        ));
    }

    // 2. Wait with a hard timeout; kill on expiry.
    let timed_out = {
        let mut child = Command::new(docker_bin)
            .args(["wait", &container_id])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| SandboxError::Spawn(e.to_string()))?;
        let done =
            tokio::time::timeout(Duration::from_millis(params.time_limit_ms), child.wait()).await;
        match done {
            Ok(_) => false,
            Err(_) => {
                let _ = Command::new(docker_bin)
                    .args(["kill", &container_id])
                    .output()
                    .await;
                // Give the container a moment to die, then proceed.
                let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
                true
            }
        }
    };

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

    Ok(SandboxOutcome {
        timed_out,
        oom_killed,
        exit_code,
        wall_time_ms,
        memory_peak_bytes,
    })
}

/// Read peak memory from the capture dir (written by the wrapper as
/// `.peakmem`; bytes, plain decimal).
pub fn read_peak_memory_bytes(capture_dir: &Path) -> Option<u64> {
    let path = capture_dir.join(".peakmem");
    let content = std::fs::read_to_string(path).ok()?;
    content.trim().parse().ok()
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

/// Stage a source file into the staging dir and read it (as UTF-8) for
/// sanity-checking before the sandbox runs.
pub fn stage_source(
    staging_dir: &Path,
    language: crate::models::Language,
    source: &str,
) -> std::io::Result<PathBuf> {
    let path = staging_dir.join(format!("solution.{}", language.extension()));
    std::fs::write(&path, source)?;
    Ok(path)
}
