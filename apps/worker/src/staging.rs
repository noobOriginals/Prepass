//! Staging layout for sandbox runs.
//!
//! The worker writes staged files (solution sources, inputs, outputs) through
//! its own filesystem — the container-side view of the staging root — while
//! the sandbox bind-mounts it at `/work`. The `docker run -v` argument must
//! reference the HOST path (the docker CLI talks to the host daemon through
//! the mounted socket), so the layout is split in two:
//!
//!   - `container_root` — where the worker reads/writes files
//!   - `host_root`      — the `-v` argument source (host view of the same dir)
//!
//! Resolution order for the host root:
//!   1. `STAGING_HOST_DIR` env var — explicit host path (validated absolute)
//!   2. `STAGING_VOLUME` env var — named volume; host mountpoint is resolved
//!      via `docker volume inspect` (used by the production compose profile)
//!   3. otherwise — the container path itself (host-run worker, dev default)
//!
//! The volume mountpoint is never stat-ed from inside the container (it is not
//! visible there); it is used only for the `-v` argument. Fails loudly —
//! a bad host path must never turn into a silently broken mount.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Split staging layout for one run (the run dir name is shared by both sides).
#[derive(Debug, Clone)]
pub struct StagingLayout {
    /// Worker-side root (container view). Staged files are written under here.
    pub container_root: PathBuf,
    /// Host-side root — the `-v` argument source for the sandbox.
    pub host_root: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum StagingError {
    #[error("staging directory error: {0}")]
    Staging(String),
    #[error("STAGING_HOST_DIR must be an absolute path: {0}")]
    RelativeHostDir(String),
    #[error("docker volume inspect failed for {0}: {1}")]
    VolumeInspect(String, String),
}

/// Resolve the staging layout for the worker. `docker_bin` is used for the
/// volume-inspect fallback (path 2).
pub fn layout(
    staging_dir: &str,
    staging_host_dir: Option<&str>,
    staging_volume: Option<&str>,
    docker_bin: &str,
) -> Result<StagingLayout, StagingError> {
    let container_root = absolute_path(staging_dir)
        .map_err(|e| StagingError::Staging(format!("resolve staging dir: {e}")))?;

    let host_root = if let Some(host) = staging_host_dir {
        let host = PathBuf::from(host);
        if !host.is_absolute() {
            return Err(StagingError::RelativeHostDir(host.display().to_string()));
        }
        host
    } else if let Some(volume) = staging_volume {
        inspect_volume_mountpoint(docker_bin, volume)?
    } else {
        container_root.clone()
    };

    Ok(StagingLayout {
        container_root,
        host_root,
    })
}

/// A run directory created at `container_root/<run_dir>` on the worker side,
/// bind-mounted at `/work` inside the sandbox.
impl StagingLayout {
    pub fn run_dir(&self, run_dir: &str) -> (RunDir, RunDirHost) {
        (
            RunDir {
                path: self.container_root.join(run_dir),
            },
            RunDirHost {
                path: self.host_root.join(run_dir),
            },
        )
    }
}

/// Worker-side (container view) run directory.
#[derive(Debug, Clone)]
pub struct RunDir {
    pub path: PathBuf,
}

/// Host-side run directory — the `-v` argument.
#[derive(Debug, Clone)]
pub struct RunDirHost {
    pub path: PathBuf,
}

/// Resolve `path` to an absolute path — relative components resolve against
/// the worker's working directory.
fn absolute_path(path: &str) -> std::io::Result<PathBuf> {
    let p = Path::new(path);
    if p.is_absolute() {
        Ok(p.to_path_buf())
    } else {
        let cwd = std::env::current_dir()?;
        Ok(cwd.join(p))
    }
}

/// Resolve a named volume's host mountpoint via the docker CLI. The path is
/// used only for the `-v` argument (the worker never reads it — it is not
/// visible inside the container).
fn inspect_volume_mountpoint(docker_bin: &str, volume: &str) -> Result<PathBuf, StagingError> {
    let out = Command::new(docker_bin)
        .args(["volume", "inspect", "--format", "{{.Mountpoint}}", volume])
        .output()
        .map_err(|e| StagingError::VolumeInspect(volume.to_string(), format!("spawn: {e}")))?;
    if !out.status.success() {
        return Err(StagingError::VolumeInspect(
            volume.to_string(),
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    let mountpoint = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if mountpoint.is_empty() {
        return Err(StagingError::VolumeInspect(
            volume.to_string(),
            "empty mountpoint".to_string(),
        ));
    }
    let path = PathBuf::from(&mountpoint);
    if !path.is_absolute() {
        return Err(StagingError::VolumeInspect(
            volume.to_string(),
            format!("mountpoint is not absolute: {mountpoint}"),
        ));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_host_dir_is_rejected() {
        let err = layout("./var/staging", Some("relative/path"), None, "docker").unwrap_err();
        assert!(matches!(err, StagingError::RelativeHostDir(_)));
    }

    #[test]
    fn no_env_falls_back_to_container_path() {
        let layout = layout("./var/staging", None, None, "docker").unwrap();
        assert_eq!(layout.container_root, layout.host_root);
        assert!(layout.container_root.is_absolute());
    }

    #[test]
    fn host_dir_overrides_volume() {
        // When both are set, the host dir wins (it is explicit and validated).
        let layout = layout(
            "./var/staging",
            Some("/var/lib/prepass/staging"),
            Some("prepass-staging"),
            "docker",
        )
        .unwrap();
        assert_eq!(layout.host_root, PathBuf::from("/var/lib/prepass/staging"));
    }
}
