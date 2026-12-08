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
pub fn ensure_profile(
    container_view_root: &Path,
    host_view_root: &Path,
) -> std::io::Result<PathBuf> {
    std::fs::write(container_view_root.join(PROFILE_FILE_NAME), PROFILE_JSON)?;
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

    fn tempfile_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "prepass-seccomp-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
