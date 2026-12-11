//! Explicit seccomp profile for sandbox containers (Phase 9).
//!
//! The profile lives at `docker/seccomp-sandbox.json` and is embedded at
//! compile time (so a containerized worker never needs the repo file at
//! runtime). It is derived from Docker's default seccomp profile
//! (`moby/profiles`, `seccomp/default.json`) with the dangerous allow rules
//! surgically removed — see the derivation notes in docs/SECURITY.md §"Seccomp".
//!
//! Removed relative to the Docker default (all of which are dead rules under
//! `--cap-drop ALL` or outright dangerous for a judge sandbox):
//! - `ptrace`, `process_vm_readv`, `process_vm_writev` (the only ungated
//!   cross-process tracing rules; CP runtimes never need them)
//! - the whole mount family (`mount`, `umount2`, `fsconfig`, `fsmount`,
//!   `fsopen`, `fspick`, `move_mount`, `open_tree`, `mount_setattr`, …)
//! - kernel-module loading (`init_module`, `finit_module`, `delete_module`)
//! - `bpf`, `perf_event_open`, `open_by_handle_at`, `name_to_handle_at`,
//!   `setns`, `unshare`, `reboot`, `acct`, `syslog`, `quotactl`, `kcmp`,
//!   `iopl`, `ioperm`, `modify_ldt`, clock/time setting (`settimeofday`,
//!   `stime`, `clock_settime*`, `adjtimex`, `clock_adjtime*`), NUMA policy,
//!   and the s390 MMIO passthrough rules.
//!
//! Everything else matches the Docker default byte-for-byte in behaviour:
//! `defaultAction` is `SCMP_ACT_ERRNO` (deny-by-default allowlist), the
//! runtime-essential syscalls (`clone`/`fork`/`execve`/`futex`/`rseq`/…)
//! stay allowed, and `clone3` remains explicitly denied exactly as upstream
//! does it (glibc/musl fall back to `clone`).
//!
//! Graceful daemon fallback: some daemons (OrbStack rejects
//! `seccomp=default`; others may reject profile paths) refuse an explicit
//! profile. When `docker run` fails with a seccomp-related error, the worker
//! logs a warning, remembers the daemon's limitation for the process
//! lifetime, and retries WITHOUT the flag (daemon default profile applies).
//! Unlike the runtime probe, this fallback is intentional — see
//! docs/SECURITY.md §"Seccomp fallback".

use std::path::{Path, PathBuf};

/// File name the profile is staged under (a dotfile: hidden intermediate
/// artifacts never leak into output collection or comparisons).
pub const PROFILE_FILE_NAME: &str = ".seccomp-sandbox.json";

/// The profile JSON, embedded from the repo at compile time.
pub const PROFILE_JSON: &str = include_str!("../../../docker/seccomp-sandbox.json");

/// Write the embedded profile into the worker-visible staging root and
/// return the HOST path to pass as `--security-opt seccomp=<path>`.
///
/// The docker daemon reads the profile from the HOST filesystem, so the
/// argument must reference the host-side view of the staging dir
/// (`StagingGuard::host_root`) while the write goes through the
/// worker-visible view (`StagingGuard::root`) — the two differ only for a
/// containerized worker (named-volume staging), where the host path is not
/// otherwise reachable from inside the worker.
///
/// R-phase 1 (finding C1): the write is GUARDED (`crate::safepath`) — the
/// profile used to be re-written into the 0777 run root before EVERY
/// container spawn, where a sandbox program could plant a symlink at it
/// (a fixed-content arbitrary-path write primitive). The run root is
/// worker-private since R-phase 1 (0700, never mounted) so no container can
/// write there at all — the guard keeps the invariant uniform. A symlink
/// violation is a permanent `JudgeError::Staging`; IO failures stay
/// `Resource` (safepath's mapping — the old signature wrapped everything
/// as io::Error, losing the tampering classification).
pub fn ensure_profile(
    container_view_root: &Path,
    host_view_root: &Path,
) -> Result<PathBuf, crate::runner::JudgeError> {
    crate::safepath::safe_write_file(
        &container_view_root.join(PROFILE_FILE_NAME),
        PROFILE_JSON.as_bytes(),
    )?;
    Ok(host_view_root.join(PROFILE_FILE_NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_is_valid_json_with_deny_default() {
        let parsed: serde_json::Value =
            serde_json::from_str(PROFILE_JSON).expect("profile must be valid JSON");
        assert_eq!(parsed["defaultAction"], "SCMP_ACT_ERRNO");
        assert!(parsed["syscalls"].as_array().is_some());
        assert!(!parsed["syscalls"].as_array().unwrap().is_empty());
    }

    #[test]
    fn profile_allows_no_dangerous_syscalls() {
        let danger = [
            "mount",
            "umount2",
            "umount",
            "ptrace",
            "bpf",
            "init_module",
            "finit_module",
            "delete_module",
            "open_by_handle_at",
            "setns",
            "unshare",
            "reboot",
            "acct",
            "quotactl",
            "iopl",
            "ioperm",
            "modify_ldt",
            "perf_event_open",
            "process_vm_readv",
            "process_vm_writev",
            "kcmp",
            "lookup_dcookie",
            "syslog",
            "mount_setattr",
            "fsconfig",
            "fsmount",
            "move_mount",
            "open_tree",
            "settimeofday",
            "clock_settime",
            "adjtimex",
            "clock_adjtime",
            "name_to_handle_at",
            "vhangup",
        ];
        let parsed: serde_json::Value = serde_json::from_str(PROFILE_JSON).unwrap();
        for entry in parsed["syscalls"].as_array().unwrap() {
            if entry["action"] != "SCMP_ACT_ALLOW" {
                continue;
            }
            for name in entry["names"].as_array().unwrap() {
                let name = name.as_str().unwrap();
                assert!(
                    !danger.contains(&name),
                    "dangerous syscall {name} must not be allowed by the profile"
                );
            }
        }
    }

    #[test]
    fn profile_keeps_runtime_essentials() {
        let essentials = [
            "read",
            "write",
            "openat",
            "mmap",
            "munmap",
            "mprotect",
            "brk",
            "clone",
            "fork",
            "vfork",
            "execve",
            "exit",
            "exit_group",
            "futex",
            "rt_sigaction",
            "rt_sigreturn",
            "set_robust_list",
            "get_robust_list",
            "rseq",
            "membarrier",
            "arch_prctl",
            "set_tid_address",
            "getrandom",
            "clock_gettime",
            "clock_nanosleep",
            "prctl",
            "seccomp",
            "socket",
            "connect",
            "close",
            "dup2",
            "fcntl",
            "ioctl",
            "poll",
            "epoll_wait",
            "epoll_ctl",
            "getpid",
            "wait4",
            "sigaltstack",
            "madvise",
        ];
        let parsed: serde_json::Value = serde_json::from_str(PROFILE_JSON).unwrap();
        let mut allowed = std::collections::BTreeSet::new();
        for entry in parsed["syscalls"].as_array().unwrap() {
            if entry["action"] != "SCMP_ACT_ALLOW" {
                continue;
            }
            for name in entry["names"].as_array().unwrap() {
                allowed.insert(name.as_str().unwrap().to_string());
            }
        }
        for need in essentials {
            assert!(allowed.contains(need), "essential syscall {need} missing");
        }
    }

    #[test]
    fn ensure_profile_writes_and_returns_host_path() {
        let dir = tempfile_dir();
        let container_view = dir.join("worker-view");
        let host_view = dir.join("host-view");
        std::fs::create_dir_all(&container_view).unwrap();
        std::fs::create_dir_all(&host_view).unwrap();

        let path = ensure_profile(&container_view, &host_view).unwrap();
        assert_eq!(path, host_view.join(PROFILE_FILE_NAME));
        // Written through the worker-visible view...
        let written = std::fs::read_to_string(container_view.join(PROFILE_FILE_NAME)).unwrap();
        assert_eq!(written, PROFILE_JSON);
        // ...and idempotent (called once per container spawn).
        ensure_profile(&container_view, &host_view).unwrap();
    }

    /// R-phase 1 (finding C1): the profile write is guarded — a symlink
    /// planted at `.seccomp-sandbox.json` in the run root (the pre-fix
    /// 0777 primitive: fixed content to an arbitrary path) is REFUSED with
    /// a permanent Staging error; the link target is untouched.
    #[cfg(unix)]
    #[test]
    fn ensure_profile_refuses_symlinked_profile_file() {
        let dir = tempfile_dir();
        let container_view = dir.join("worker-view");
        let host_view = dir.join("host-view");
        std::fs::create_dir_all(&container_view).unwrap();
        std::fs::create_dir_all(&host_view).unwrap();
        let host_target = host_view.join("victim.txt");
        std::fs::write(&host_target, b"HOST CONTENT").unwrap();
        std::os::unix::fs::symlink(&host_target, container_view.join(PROFILE_FILE_NAME)).unwrap();

        let err = ensure_profile(&container_view, &host_view).unwrap_err();
        assert!(
            matches!(err, crate::runner::JudgeError::Staging(_)),
            "a symlinked profile path must fail as Staging: {err:?}"
        );
        assert!(
            !err.is_transient(),
            "a staging violation must be PERMANENT (retrying cannot fix tampering)"
        );
        assert_eq!(std::fs::read(&host_target).unwrap(), b"HOST CONTENT");
        assert!(
            std::fs::symlink_metadata(container_view.join(PROFILE_FILE_NAME))
                .unwrap()
                .file_type()
                .is_symlink(),
            "the planted link must survive untouched"
        );
    }

    fn tempfile_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "prepass-seccomp-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
