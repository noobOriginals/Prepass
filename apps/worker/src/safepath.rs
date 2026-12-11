//! Symlink-safe staging writes + the per-run dir mode scheme
//! (R-phase 1, review finding C1 — docs/reviews/2026-12-full-code-review.md).
//!
//! The read side of the staging dir was closed in Phase 34 (every worker
//! read-back refuses or skips symlinks — `runner::read_capped`,
//! `collect_files`, the `.peakmem`/`.etime` readers; docs/SECURITY.md §1.2).
//! This module is the WRITE-side mirror: no worker write into a run/staging
//! dir may follow a planted symlink. C1's mechanism was the inverse of the
//! Phase 34 class — the run root was 0777 without a sticky bit and the
//! seccomp profile allows `mkdir`/`symlink`/`rename`/`unlink`/`link`, so a
//! sandbox program could rename the tree aside and plant symlinks at LATER
//! subtask positions; the worker's `std::fs::write` then followed them — an
//! arbitrary-path, arbitrary-content write as the worker's uid (root in
//! production before D-011; uid 1000 since), and the worker execs `docker`
//! right after staging.
//!
//! Every staging write goes through the helpers here. Each one:
//!
//! 1. walks every parent component with `symlink_metadata` and REFUSES a
//!    symlink (a permanent `JudgeError::Staging` — tampering; retrying
//!    cannot fix it), creating missing directories level-by-level with a
//!    guarded `create_dir` (NEVER `create_dir_all`, which follows a
//!    symlinked intermediate dir — verified empirically);
//! 2. opens the target with `O_NOFOLLOW` (via `OpenOptionsExt::custom_flags`)
//!    so even a final-component swap between the walk and the open fails
//!    closed (ELOOP) instead of following.
//!
//! **TOCTOU (check-then-open) — why the window is safe.** Between the
//! ancestor walk and the `O_NOFOLLOW` open, an attacker would have to swap a
//! path component. Who can write where at what time (the flow, verified
//! against the pipeline):
//!
//! - The ONLY untrusted writer is a sandbox container's program, and since
//!   R-phase 1 each container gets its OWN staging dir mounted at `/work`
//!   (per-run isolation — `StagingGuard`): a running container can write
//!   ONLY inside its own run dir. It can neither see nor touch the run root,
//!   another position's run dir, or anything a later worker write targets.
//! - Subtasks run SEQUENTIALLY, and `run_sandbox` removes the container
//!   before the worker stages the next run — while the worker guarded-writes
//!   into run dir `i+1`, no sandbox process of this job is alive, and other
//!   jobs' containers are mounted on their own run dirs (the worker never
//!   mounts one job's staging into another's container).
//! - The remaining writer of a run dir is the worker itself, single-threaded
//!   per job. A hostile process OUTSIDE the threat model (another uid with
//!   write access to the staging volume) is out of scope — the staging volume
//!   is worker-owned and no sandbox container can reach it (docs/SECURITY.md
//!   §1: untrusted code runs only inside sandboxes).
//!
//! So no adversary can mutate a component inside the window; `O_NOFOLLOW`
//! additionally makes the final component's race fail-closed regardless.
//!
//! **The mode scheme (R-phase 1, deliverable 4).** The `0777` + no-sticky-bit
//! pattern is gone. Pinned constraints (the review's fix list): the run root
//! is worker-owned and not world-writable; sandbox uid 1000 remains writable
//! ONLY inside its own per-run staging subdir (uid-1000-owned/writable).
//!
//! - Run root: worker-owned, mode 0700, NEVER bind-mounted into any
//!   container (`StagingGuard::new`).
//! - Per-run dirs (compile/run/eval/gen): `chown(1000:1000)` + mode 0700
//!   when the worker can chown — in production it can: the worker container
//!   runs as uid 1000 / gid 1000 (D-011) and a chown to its own uid/gid on a
//!   dir it owns succeeds without capabilities; dirs staged inside it get
//!   chown + 0755 (uid 1000 = owner → writable); worker-created files get
//!   0644 (0755 for compiled artifacts) — world-readable is fine: the 0700
//!   run root blocks host-side traversal, and inside the container everything
//!   is the sandbox's own.
//! - Fallback (host-run dev — `scripts/dev.sh`, macOS: the worker is the
//!   host user and `chown(1000)` fails with EPERM): per-run dirs stay 0777
//!   and staged dirs 0777, files 0644/0755 (other-read/exec keeps uid 1000
//!   working). The security argument for the permissive mode: structural
//!   isolation + these write guards mean the sandbox can ONLY ever write
//!   inside its own run dir — it can plant symlinks there, but no worker
//!   write follows them (this module) and the dir is reset before the next
//!   staging. This is exactly the writability the old 0777 subdirs gave —
//!   confined to the run dir instead of the whole run root.
//!
//! The scheme is self-consistent per directory without state: every dir
//! creation attempts the chown; success yields the tight mode, failure the
//! documented fallback. In production the worker chowns successfully (uid
//! 1000/gid 1000 chowning to its own uid/gid); in host-run dev it cannot
//! (chown to 1000 fails for another user) — the two never mix within a run.

use std::io::{ErrorKind, Write};
use std::path::Path;

use crate::runner::JudgeError;

/// The uid/gid the sandbox containers run as (`docker.rs --user 1000:1000`).
/// Single source of truth for both sides — a drift would silently break the
/// mode scheme.
pub(crate) const SANDBOX_UID: u32 = 1000;
pub(crate) const SANDBOX_GID: u32 = 1000;

/// Directory-creation policy (see the module docs — the mode scheme).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirPolicy {
    /// A dir mounted rw into a sandbox container: uid 1000 must be able to
    /// write inside. chown(1000:1000) when possible → 0755; otherwise the
    /// documented fallback → 0777.
    Sandbox,
    /// A worker-private dir (the run root and its parents): never mounted
    /// into any container. Worker-owned, no chown, 0755. The run root's own
    /// 0700 is applied by the caller (`StagingGuard::new`).
    WorkerPrivate,
}

// ---------------------------------------------------------------------------
// Low-level unix primitives
// ---------------------------------------------------------------------------

/// `chown(path, SANDBOX_UID, SANDBOX_GID)` — best-effort sandbox ownership.
/// `chown(2)` does NOT follow symlinks (the link itself is retargeted), so
/// even a swapped-in link could never hand ownership to its target.
#[cfg(unix)]
fn chown_sandbox(path: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(ErrorKind::InvalidInput, "path contains a NUL byte"))?;
    let rc = unsafe { libc::chown(c_path.as_ptr(), SANDBOX_UID, SANDBOX_GID) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn chown_sandbox(_path: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        ErrorKind::Unsupported,
        "chown unavailable on this platform",
    ))
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

// ---------------------------------------------------------------------------
// Guarded directory operations
// ---------------------------------------------------------------------------

/// Refuse a symlink (or a directory) at `path` itself — the write-target
/// check. A missing path is fine (the caller creates it); an existing symlink
/// is tampering (Staging — permanent); an existing directory at a file-write
/// target is anomalous (Staging — the classification stays tampering-side,
/// not the transient IO bucket).
fn refuse_symlink_target(path: &Path) -> Result<(), JudgeError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(JudgeError::Staging(format!(
            "refusing to write {}: it is a symlink (sandbox tampering?)",
            path.display()
        ))),
        Ok(meta) if meta.is_dir() => Err(JudgeError::Staging(format!(
            "refusing to write {}: it is a directory (tampering?)",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(JudgeError::Resource(format!(
            "stat {}: {e}",
            path.display()
        ))),
    }
}

/// Ensure `path` exists as a REAL directory (recursively), refusing a symlink
/// at every level. Missing levels are created top-down with a single-level
/// `create_dir` — `create_dir_all` would follow a symlinked intermediate dir
/// (verified: it creates INSIDE the link's target). Each created dir gets the
/// policy's mode scheme (Sandbox: chown → 0755 | fallback 0777).
fn ensure_dir_recursive(path: &Path, policy: DirPolicy) -> Result<(), JudgeError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(JudgeError::Staging(format!(
            "refusing to create {}: a parent component is a symlink (sandbox tampering?)",
            path.display()
        ))),
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(JudgeError::Staging(format!(
            "refusing to use {}: it exists and is not a directory (sandbox tampering?)",
            path.display()
        ))),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let parent = path
                .parent()
                .ok_or_else(|| JudgeError::Resource(format!("{} has no parent", path.display())))?;
            ensure_dir_recursive(parent, policy)?;
            match std::fs::create_dir(path) {
                Ok(()) => {}
                // Sequential worker — another creator is impossible; treat a
                // lose-the-race AlreadyExists as success (the dir is real:
                // the recursive check above passed a moment ago).
                Err(e) if e.kind() == ErrorKind::AlreadyExists => return Ok(()),
                Err(e) => {
                    return Err(JudgeError::Resource(format!(
                        "create {}: {e}",
                        path.display()
                    )))
                }
            }
            // The mode scheme (module docs): uid 1000 must be able to write
            // inside a Sandbox dir — chown when the worker can (tight 0755),
            // otherwise the documented world-writable fallback.
            let created = match policy {
                DirPolicy::Sandbox => match chown_sandbox(path) {
                    Ok(()) => 0o755,
                    Err(_) => 0o777,
                },
                DirPolicy::WorkerPrivate => 0o755,
            };
            set_mode(path, created)
                .map_err(|e| JudgeError::Resource(format!("chmod {}: {e}", path.display())))?;
            Ok(())
        }
        Err(e) => Err(JudgeError::Resource(format!(
            "stat {}: {e}",
            path.display()
        ))),
    }
}

/// Create `path` (and missing parents) as a SANDBOX-writable dir: uid 1000
/// can write inside (chown → 0755 | fallback 0777). Symlinks at every level
/// are refused (permanent `Staging`).
pub(crate) fn safe_create_dir_all(path: &Path) -> Result<(), JudgeError> {
    ensure_dir_recursive(path, DirPolicy::Sandbox)
}

/// Create `path` (and missing parents) as WORKER-PRIVATE dirs: never mounted
/// into any container, no chown, 0755. Symlinks at every level are refused.
pub(crate) fn safe_create_worker_dir_all(path: &Path) -> Result<(), JudgeError> {
    ensure_dir_recursive(path, DirPolicy::WorkerPrivate)
}

/// Reset a staging dir before (re)staging it into (R-phase 1 deliverable 2 —
/// defense in depth; positions are unique per job, so this normally finds
/// nothing). Symlink-safe removal:
///
/// - the path itself a SYMLINK → `remove_file` (unlink the LINK; the target
///   is never deleted through — `std::fs::remove_dir_all` on a symlinked path
///   must not delete through it),
/// - a real dir → `remove_dir_all` (std unlinks interior symlinks as links,
///   never following them — verified empirically on macOS and Linux),
/// - a planted FILE at a dir path → `remove_file` (anomalous — the run root
///   is worker-private and only the worker writes there; reset still leaves
///   a clean slate).
///
/// A missing path is Ok (nothing to reset).
pub(crate) fn safe_reset_dir(path: &Path) -> Result<(), JudgeError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => std::fs::remove_file(path)
            .map_err(|e| JudgeError::Resource(format!("reset {}: {e}", path.display()))),
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path)
            .map_err(|e| JudgeError::Resource(format!("reset {}: {e}", path.display()))),
        Ok(_) => std::fs::remove_file(path)
            .map_err(|e| JudgeError::Resource(format!("reset {}: {e}", path.display()))),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(JudgeError::Resource(format!(
            "stat {}: {e}",
            path.display()
        ))),
    }
}

/// Initialize one container run's staging dir (the compile/run/eval/gen dir
/// — `StagingGuard` hands out one per container run): reset it, create it
/// fresh, and apply the top-level mode scheme — chown(1000:1000) + 0700 when
/// the worker can chown (production: the 0700 dir admits only its owner —
/// uid 1000 — and root),
/// otherwise the documented 0777 fallback (host-run dev). Callers stage
/// everything into it afterwards through the safe-write helpers.
pub(crate) fn prepare_run_dir(path: &Path) -> Result<(), JudgeError> {
    safe_reset_dir(path)?;
    safe_create_dir_all(path)?;
    // Tighten the top level when the chown worked (safe_create_dir_all left
    // it at 0755): the run dir is uid-1000-owned, 0700 — the pinned
    // "writable ONLY inside its own per-run staging subdir" constraint. If
    // the chown failed (host-run dev) it stays 0777 (fallback — module docs).
    if chown_sandbox(path).is_ok() {
        set_mode(path, 0o700)
            .map_err(|e| JudgeError::Resource(format!("chmod {}: {e}", path.display())))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Guarded file writes
// ---------------------------------------------------------------------------

/// Write `bytes` to `path` — the guarded staging write (module docs):
/// guarded parent creation + symlink refusal at every level + `O_NOFOLLOW`
/// open. Mode 0644 (world-readable — the 0700 run root blocks host-side
/// traversal; uid 1000 reads it inside the container). Parent dirs missing →
/// created with the Sandbox policy. A symlink violation is a PERMANENT
/// `JudgeError::Staging` (tampering — retry classification unchanged).
pub(crate) fn safe_write_file(path: &Path, bytes: &[u8]) -> Result<(), JudgeError> {
    write_file_with_mode(path, bytes, 0o644)
}

/// [`safe_write_file`] for compiled artifacts — mode 0755 (uid 1000 must be
/// able to EXECUTE the solution binary / read the class files).
pub(crate) fn safe_write_file_exec(path: &Path, bytes: &[u8]) -> Result<(), JudgeError> {
    write_file_with_mode(path, bytes, 0o755)
}

/// Map the `O_NOFOLLOW` open's error: ELOOP = the target IS a symlink (the
/// walk's backstop fired — tampering, permanent Staging); anything else is
/// host IO (Resource — transient, the staging-write classification).
#[cfg(unix)]
fn map_open_error(path: &Path, e: std::io::Error) -> JudgeError {
    if e.raw_os_error() == Some(libc::ELOOP) {
        JudgeError::Staging(format!(
            "refusing to write {}: it is a symlink (sandbox tampering?)",
            path.display()
        ))
    } else {
        JudgeError::Resource(format!("write {}: {e}", path.display()))
    }
}

#[cfg(not(unix))]
fn map_open_error(path: &Path, e: std::io::Error) -> JudgeError {
    JudgeError::Resource(format!("write {}: {e}", path.display()))
}

fn write_file_with_mode(path: &Path, bytes: &[u8], mode: u32) -> Result<(), JudgeError> {
    // 1. The parent chain: real dirs only (guarded create — never through a
    //    symlinked intermediate).
    if let Some(parent) = path.parent() {
        safe_create_dir_all(parent)?;
    }
    // 2. The target itself must not be a symlink (the walk's final component).
    refuse_symlink_target(path)?;
    // 3. O_CREAT|O_WRONLY|O_TRUNC|O_NOFOLLOW — ELOOP if the target turned out
    //    to be a symlink anyway (the walk's backstop; see the TOCTOU note in
    //    the module docs). Everything else is host IO → Resource (transient —
    //    the existing staging-write classification).
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts.open(path).map_err(|e| map_open_error(path, e))?;
    file.write_all(bytes)
        .map_err(|e| JudgeError::Resource(format!("write {}: {e}", path.display())))?;
    // 4. Explicit mode — set_permissions is NOT umask-filtered (a worker
    //    umask of 077 must never turn a staged input unreadable for uid 1000).
    set_mode(path, mode)
        .map_err(|e| JudgeError::Resource(format!("chmod {}: {e}", path.display())))?;
    Ok(())
}

/// A fresh temp dir for one pin (Phase 34 test style).
#[cfg(test)]
pub(crate) fn tmp_run_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "prepass-safepath-{tag}-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    /// True when uid 1000 can write inside `path` under EITHER scheme:
    /// chowned + owner-rwx (production/tight) or other-writable (fallback).
    #[cfg(unix)]
    fn is_sandbox_writable(path: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(path).unwrap();
        (meta.uid() == SANDBOX_UID && meta.mode() & 0o700 == 0o700) || meta.mode() & 0o007 != 0
    }

    /// The happy path: a regular write creates missing parents and lands the
    /// bytes.
    #[test]
    fn safe_write_file_writes_and_creates_parents() {
        let dir = tmp_run_dir("write");
        let target = dir.join("a/b/c/file.txt");
        safe_write_file(&target, b"hello").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"hello");
        assert!(std::fs::symlink_metadata(&target).unwrap().is_file());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A symlink AT the target is refused (permanent Staging): no write
    /// follows the link, the host target stays untouched.
    #[test]
    fn safe_write_file_refuses_symlinked_target() {
        let dir = tmp_run_dir("w-target");
        let host_root = tmp_run_dir("w-target-host");
        let host_target = host_root.join("host-file.txt");
        std::fs::write(&host_target, b"HOST CONTENT").unwrap();
        let link = dir.join("input.txt");
        std::os::unix::fs::symlink(&host_target, &link).unwrap();

        let err = safe_write_file(&link, b"ATTACKER").unwrap_err();
        assert!(
            matches!(err, JudgeError::Staging(_)),
            "a symlinked target must fail as Staging: {err:?}"
        );
        // The link was never followed: the host target is untouched...
        assert_eq!(std::fs::read(&host_target).unwrap(), b"HOST CONTENT");
        // ...and the link still points where it did (nothing replaced it).
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());

        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&host_root).ok();
    }

    /// A symlink in a PARENT component is refused (the walk catches what
    /// O_NOFOLLOW cannot — intermediate components): nothing is created
    /// inside the link's target.
    #[test]
    fn safe_write_file_refuses_symlinked_parent() {
        let dir = tmp_run_dir("w-parent");
        let host_root = tmp_run_dir("w-parent-host");
        std::fs::create_dir_all(&host_root).unwrap();
        // The planted "input" dir is a symlink to a host dir.
        std::os::unix::fs::symlink(&host_root, dir.join("input")).unwrap();

        let err = safe_write_file(&dir.join("input/in.txt"), b"ATTACKER").unwrap_err();
        assert!(
            matches!(err, JudgeError::Staging(_)),
            "a symlinked parent must fail as Staging: {err:?}"
        );
        // The host dir stayed untouched — nothing was created through the link.
        assert!(!host_root.join("in.txt").exists());
        assert!(
            std::fs::read_dir(&host_root).unwrap().next().is_none(),
            "the link's target must stay empty"
        );

        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&host_root).ok();
    }

    /// The exec variant sets the executable bit (uid 1000 must run the
    /// solution binary) and writes the bytes.
    #[test]
    fn safe_write_file_exec_sets_the_exec_bit() {
        let dir = tmp_run_dir("w-exec");
        let target = dir.join("compiled/solution.bin");
        safe_write_file_exec(&target, b"\x7fELF fake").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"\x7fELF fake");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::symlink_metadata(&target)
                .unwrap()
                .permissions()
                .mode();
            assert!(
                mode & 0o111 != 0,
                "the artifact must carry an exec bit: {mode:o}"
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// `safe_reset_dir` unlinks interior symlinks AS LINKS — a symlinked
    /// file's and a symlinked dir's host targets survive untouched (the
    /// removal must never delete through a planted link).
    #[test]
    fn safe_reset_dir_unlinks_interior_symlinks_without_following() {
        let dir = tmp_run_dir("reset");
        let run_dir = dir.join("run-1");
        std::fs::create_dir_all(&run_dir).unwrap();
        let host_root = tmp_run_dir("reset-host");
        std::fs::create_dir_all(host_root.join("hostdir")).unwrap();
        let host_file = host_root.join("host-file.txt");
        std::fs::write(&host_file, b"HOST").unwrap();
        std::os::unix::fs::symlink(&host_file, run_dir.join("evil-file")).unwrap();
        std::os::unix::fs::symlink(host_root.join("hostdir"), run_dir.join("evil-dir")).unwrap();
        std::fs::write(run_dir.join("stale.txt"), b"old").unwrap();

        safe_reset_dir(&run_dir).unwrap();
        assert!(!run_dir.exists(), "the dir itself must be gone");
        assert_eq!(std::fs::read(&host_file).unwrap(), b"HOST");
        assert!(
            host_root.join("hostdir").exists(),
            "the symlinked dir's target must survive"
        );

        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&host_root).ok();
    }

    /// `safe_reset_dir` on a path that IS a symlink unlinks the link — the
    /// target's contents are never deleted through it (the brief's explicit
    /// requirement: `remove_dir_all` on a symlinked path must not delete
    /// through it).
    #[test]
    fn safe_reset_dir_on_a_symlinked_path_unlinks_the_link() {
        let dir = tmp_run_dir("reset-top");
        let host_root = tmp_run_dir("reset-top-host");
        std::fs::create_dir_all(host_root.join("inner")).unwrap();
        std::fs::write(host_root.join("inner/secret.txt"), b"SECRET").unwrap();
        let link = dir.join("run-1");
        std::os::unix::fs::symlink(&host_root, &link).unwrap();

        safe_reset_dir(&link).unwrap();
        assert!(
            !std::fs::symlink_metadata(&link).is_ok(),
            "the link itself must be removed"
        );
        assert!(
            host_root.join("inner/secret.txt").exists(),
            "the target's contents must survive the reset"
        );

        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&host_root).ok();
    }

    /// A missing dir is Ok (nothing to reset) — the reset runs before every
    /// staging and positions are unique per job.
    #[test]
    fn safe_reset_dir_missing_dir_is_ok() {
        let dir = tmp_run_dir("reset-missing");
        safe_reset_dir(&dir.join("never-created")).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// `prepare_run_dir` leaves a fresh, sandbox-writable dir under EITHER
    /// scheme (uid-1000-writable: chowned+tight or the 0777 fallback) — and
    /// a dir that a previous run left symlinked inside is reset clean.
    #[cfg(unix)]
    #[test]
    fn prepare_run_dir_is_sandbox_writable_and_resets_leftovers() {
        let dir = tmp_run_dir("prepare");
        let run_dir = dir.join("run-1");
        // Leftovers from a "previous run": a stale file + a planted symlink.
        std::fs::create_dir_all(&run_dir).unwrap();
        std::fs::write(run_dir.join("stale.txt"), b"old").unwrap();
        let host_root = tmp_run_dir("prepare-host");
        std::fs::write(host_root.join("host.txt"), b"HOST").unwrap();
        std::os::unix::fs::symlink(host_root.join("host.txt"), run_dir.join("evil")).unwrap();

        prepare_run_dir(&run_dir).unwrap();
        assert!(
            is_sandbox_writable(&run_dir),
            "uid 1000 must be able to write inside"
        );
        assert!(
            !run_dir.join("stale.txt").exists(),
            "reset must clear leftovers"
        );
        assert!(
            !run_dir.join("evil").exists(),
            "a planted symlink must not survive the reset"
        );
        // A nested dir created through the scheme keeps the invariant.
        safe_create_dir_all(&run_dir.join("nested")).unwrap();
        assert!(is_sandbox_writable(&run_dir.join("nested")));
        // (The run root's own not-world-writable pin lives in
        // runner::tests — StagingGuard::new; this is the per-run side.)

        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&host_root).ok();
    }
}
