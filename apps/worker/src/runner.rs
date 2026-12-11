//! Per-submission judging pipeline (docs/PLAN.md §5).
//!
//! Flow: load rows → stage source → (compile once for cpp/java) → per
//! hidden subtask: stage inputs → run sandbox → score → persist results →
//! aggregate → persist (cached score). Example subtasks are never executed:
//! they are a preview, excluded from the aggregate.
//!
//! Staging layout (R-phase 1, finding C1 — `crate::safepath`): the run root
//! is WORKER-PRIVATE (0700, never bind-mounted). Every container run — the
//! compile, each subtask run, each evaluator run — gets its OWN staging dir
//! (`compile/`, `run-<pos>/`, `eval-<pos>/`) mounted at `/work` for that run
//! alone, so one run can never touch another's staging or the run root.
//! Compiled artifacts and sources cross between staging areas ONLY through
//! guarded worker reads+writes (`safepath::safe_write_file*`), and every
//! staging dir is reset before it is staged into.
//!
//! Verdicts:
//!   timed_out              → time_limit_exceeded   (score 0)
//!   OOM / peak > limit     → memory_limit_exceeded  (score 0)
//!   non-zero exit          → runtime_error / crash  (score 0)
//!   built-in comparison    → correct / wrong_answer
//!   custom evaluator       → correct iff score >= 1.0 else wrong_answer;
//!                           evaluator failure     → runtime_error

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use base64::Engine;

use crate::compile;
use crate::config::WorkerConfig;
use crate::db::{self, SubtaskResultRow};
use crate::docker::{read_peak_memory_bytes, run_sandbox, SandboxOutcome, SandboxParams};
use crate::languages;
use crate::models::{
    ComparisonType, IoMode, Language, SubmissionStatus, SubtaskRecord, SubtaskVerdict,
};
use crate::safepath;
use crate::scoring;
use crate::seccomp;
use crate::staging;

#[derive(Debug, thiserror::Error)]
pub enum JudgeError {
    #[error("submission not found")]
    SubmissionNotFound,
    // Badly stored source (missing/traversal path) — treated as submission
    // failure, not a pipeline crash.
    #[error("source file error: {0}")]
    Source(String),
    /// Problems with the JOB'S OWN data or behavior: oversized outputs, the
    /// staging disk watchdog (the program filled the staging dir), undecodable
    /// payloads. Retrying cannot fix these — classify PERMANENT.
    #[error("staging error: {0}")]
    Staging(String),
    /// Host-side resource/IO failures while preparing a run (staging dir
    /// creation, volume layout resolution, staged-file writes). The job itself
    /// is fine — classify TRANSIENT (a retry after a pause may succeed).
    #[error("resource error: {0}")]
    Resource(String),
    #[error("docker sandbox error: {0}")]
    Sandbox(#[from] crate::docker::SandboxError),
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

impl JudgeError {
    /// Phase 11 retry classification (docs/DEPLOY.md §"Horizontal scaling"):
    ///
    /// - TRANSIENT — infrastructure blips (docker daemon unreachable/flaky,
    ///   database hiccups, host IO/resource exhaustion): requeue with
    ///   attempt+1 until `JUDGE_MAX_ATTEMPTS`, then fail with a reason naming
    ///   the attempts.
    /// - PERMANENT — the job's own problem (submission/request not found,
    ///   badly stored source, a program that fills the staging disk or
    ///   exceeds output caps): retrying cannot fix it → fail immediately
    ///   with the reason.
    ///
    /// `Db` errors are transient except `RowNotFound`, which the loader maps
    /// to `SubmissionNotFound` before this point. `Staging` is permanent on
    /// purpose: its variants describe what the PROGRAM did (watchdog kill,
    /// oversized output), and host-side IO failures use `Resource` instead.
    pub fn is_transient(&self) -> bool {
        match self {
            JudgeError::SubmissionNotFound | JudgeError::Source(_) | JudgeError::Staging(_) => {
                false
            }
            JudgeError::Sandbox(_)
            | JudgeError::Db(_)
            | JudgeError::Io(_)
            | JudgeError::Resource(_) => true,
        }
    }
}

/// Outcome of judging one submission.
pub struct JudgeOutcome {
    /// true → results persisted; false → failed (compile error or unsupported).
    pub scored: bool,
    pub aggregate_pct: f64,
    pub duration_ms: u64,
}

/// A per-run staging root (sources, inputs, outputs). Deleted on drop.
///
/// R-phase 1 (finding C1): the run root is WORKER-PRIVATE — mode 0700,
/// worker-owned, and NEVER bind-mounted into any container. Each container
/// run gets its own staging subdir (see [`StagingGuard::compile_dirs`] and
/// friends), mounted at `/work` for that run alone: a sandbox program can
/// never reach another run's staging or the run root itself — the structural
/// half of the C1 fix (the write guards live in [`crate::safepath`]).
pub(crate) struct StagingGuard {
    /// Worker-side run root (container view) — worker-private.
    root: PathBuf,
    /// Host-side run root — the `-v` argument parents for the sandbox.
    host_root: PathBuf,
}

/// One container run's staging dir in BOTH filesystem views: the worker-side
/// (container-view) path is where the worker writes staged files and reads
/// captures back; the host-side path is the `-v` argument source. They differ
/// only for a containerized worker (named-volume staging).
pub(crate) struct RunDirPair {
    /// Worker-side view — staged files, captures, the disk watchdog.
    pub container: PathBuf,
    /// Host-side view — the sandbox `-v` source only.
    pub host: PathBuf,
}

impl StagingGuard {
    pub(crate) fn new(root: PathBuf, host_root: PathBuf) -> Result<Self, JudgeError> {
        // Worker-private run root: guarded creation (no symlinked component
        // ever followed) + 0700. The old `0777` + no-sticky-bit pattern is
        // what enabled C1's rename-the-tree-aside trick — it is gone: the
        // run root is not world-writable, and no container ever mounts it.
        // Error classification stays safepath's: IO failures are Resource
        // (transient — the job itself is fine); a symlinked component would
        // be Staging (permanent — tampering).
        safepath::safe_create_worker_dir_all(&root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| JudgeError::Resource(e.to_string()))?;
        }
        Ok(Self { root, host_root })
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// Host-side run dir — used only for the sandbox `-v` argument parents.
    pub(crate) fn host_root(&self) -> &Path {
        &self.host_root
    }

    fn pair(&self, name: &str) -> RunDirPair {
        RunDirPair {
            container: self.root.join(name),
            host: self.host_root.join(name),
        }
    }

    /// The compile container's staging dir (mounted at `/work` for the
    /// compile alone — R-phase 1 per-run isolation).
    pub(crate) fn compile_dirs(&self) -> RunDirPair {
        self.pair("compile")
    }

    /// Position `pos`'s RUN container staging dir (mounted at `/work` for
    /// that run alone).
    pub(crate) fn run_dirs(&self, pos: i32) -> RunDirPair {
        self.pair(&format!("run-{pos}"))
    }

    /// Position `pos`'s EVALUATOR container staging dir.
    pub(crate) fn eval_dirs(&self, pos: i32) -> RunDirPair {
        self.pair(&format!("eval-{pos}"))
    }

    /// Seed `seed`'s GENERATOR container staging dir (generation pipeline).
    pub(crate) fn gen_dirs(&self, seed: i32) -> RunDirPair {
        self.pair(&format!("gen-{seed}"))
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Create the staging root for one run (container view + host view).
///
/// The container view is where the worker writes staged files; the host view
/// is only used for the sandbox bind mount (`-v <host>:/work:rw`). In
/// host-run mode the two are identical; in a containerized worker, the host
/// view is resolved via `docker volume inspect` or `STAGING_HOST_DIR`.
pub(crate) fn create_run_staging(
    config: &WorkerConfig,
    run_dir: &str,
) -> Result<StagingGuard, JudgeError> {
    let layout = staging::layout(
        &config.staging_dir,
        config.staging_host_dir.as_deref(),
        config.staging_volume.as_deref(),
        &config.docker_bin,
    )
    .map_err(|e| JudgeError::Resource(e.to_string()))?;
    let (container_run, host_run) = layout.run_dir(run_dir);
    StagingGuard::new(container_run.path, host_run.path)
}

/// Shared context for one judging invocation (a submission or a curation
/// auto-check). The name seed keeps containers unique across runs.
pub(crate) struct RunCtx<'a> {
    pub(crate) config: &'a WorkerConfig,
    pub(crate) staging: &'a StagingGuard,
    pub(crate) name_seed: uuid::Uuid,
    /// The prepared solution's payload (R-phase 1): the files EVERY run dir
    /// must carry — staged source + extra files (Go's go.mod) + compiled
    /// artifacts (under `compiled/`). [`execute_subtask`] hands them to each
    /// fresh run dir through guarded worker writes — with per-run isolation
    /// the run container can no longer see the compile dir, so the payload
    /// is copied in (every byte crossing between staging areas crosses a
    /// guard).
    pub(crate) payload: &'a [(String, Vec<u8>)],
}

/// The captured result of one sandbox invocation.
struct Captured {
    outcome: crate::docker::SandboxOutcome,
    peak: Option<u64>,
    /// Container lifetime (docker inspect timestamps) — the FALLBACK timing
    /// basis (includes container init + wrapper startup).
    wall_time_ms: u64,
    /// In-container PROGRAM time from the wrapper's `.etime` (Phase 11) —
    /// the timing basis for TLE classification + the score curve when
    /// present. None for killed runs (the wrapper never got to write it).
    program_time_ms: Option<u64>,
}

/// Unique container name (the short uuid suffix prevents collisions across
/// concurrent runs; the kind+pos suffix distinguishes compile/run/eval).
///
/// Phase 11 note — the name is deliberately deterministic per
/// (submission, kind, pos) with NO attempt component: `spawn_container`
/// `rm -f`s this name before every run, and that is exactly how a recovering
/// worker clears a DEAD worker's orphan container (same submission ⇒ same
/// name ⇒ the kill lands). Folding the attempt into the name would give the
/// retry a fresh name and leave the orphan running behind. The residual
/// collision case is the documented duplicate-processing overlap window (two
/// live workers on the same job, same attempt — docs/DEPLOY.md §"Horizontal
/// scaling"); it self-heals: the loser's container gets killed, its run
/// fails, and the transient-retry path requeues it.
pub(crate) fn container_name(name_seed: uuid::Uuid, kind: &str, pos: i32) -> String {
    format!("prepass-{}-{}-{}", &name_seed.to_string()[..8], kind, pos)
}

/// Phase 9 sandbox hardening settings applied to every `SandboxParams`
/// (compile, run and evaluator containers alike):
/// - the configured OCI runtime (`SANDBOX_RUNTIME`, probed at startup),
/// - the explicit seccomp profile (staged into the run's WORKER-PRIVATE run
///   root — which no container can mount or write since R-phase 1 — through
///   the guarded write path; the returned path is the HOST view the docker
///   daemon can read),
/// - the staging disk cap. The watchdog's WATCH DIR is per-run since R-phase
///   1 (each container writes only its own staging dir): callers pass it to
///   [`apply_hardening`].
pub(crate) struct SandboxHardening {
    pub runtime: String,
    pub seccomp_profile: Option<PathBuf>,
    pub disk_max_bytes: u64,
}

pub(crate) fn build_hardening(
    config: &WorkerConfig,
    staging: &StagingGuard,
) -> Result<SandboxHardening, JudgeError> {
    // The profile write is guarded (safepath) — it lands in the run root,
    // which after R-phase 1 no sandbox can write to at all; the guard keeps
    // the invariant uniform. A symlink violation is a permanent Staging
    // error; IO failures stay Resource (transient) via safepath's mapping.
    let seccomp_profile = seccomp::ensure_profile(staging.root(), staging.host_root())?;
    Ok(SandboxHardening {
        runtime: config.sandbox_runtime.clone(),
        seccomp_profile: Some(seccomp_profile),
        disk_max_bytes: config.disk_max_mb.saturating_mul(1024 * 1024),
    })
}

/// Apply the hardening settings to a freshly built params struct. `watch_dir`
/// is the WORKER-side view of the run dir this container mounts at `/work` —
/// the disk watchdog polls exactly that dir (R-phase 1: per-run isolation
/// makes the per-run dir the precise bound for the cap).
pub(crate) fn apply_hardening<'a>(
    params: &mut SandboxParams<'a>,
    hardening: &'a SandboxHardening,
    watch_dir: &'a Path,
) {
    params.runtime = hardening.runtime.as_str();
    params.seccomp_profile_host_path = hardening.seccomp_profile.as_deref();
    params.watch_dir = Some(watch_dir);
    params.disk_max_bytes = hardening.disk_max_bytes;
}

/// When the staging disk watchdog killed the container, the run is failed
/// with a clear reason (never scored). Phase: "compile" | "run" | "evaluator".
pub(crate) fn check_disk_watchdog(
    outcome: &SandboxOutcome,
    config: &WorkerConfig,
    phase: &str,
) -> Result<(), JudgeError> {
    if let Some(used) = outcome.disk_exceeded {
        return Err(JudgeError::Staging(format!(
            "staging disk usage exceeded the {} MB cap (observed {} bytes during {phase}) — container killed",
            config.disk_max_mb, used
        )));
    }
    Ok(())
}

/// Per-file and total output caps enforced when reading subtask output files
/// back. A program that exceeds them is rejected with a clear staging error
/// (the staging dir is deleted either way — this only bounds the in-memory
/// read). Expected outputs are authored at a much smaller size, so these
/// caps never trip a legitimate run.
pub(crate) const MAX_OUTPUT_FILE_BYTES: u64 = 8 * 1024 * 1024;
pub(crate) const MAX_OUTPUT_TOTAL_BYTES: u64 = 32 * 1024 * 1024;

struct Collection {
    files: BTreeMap<String, Vec<u8>>,
    total: u64,
}

/// Recursively collect files under `dir` as relative-path → bytes (sorted by
/// path). Missing dir ⇒ empty map.
pub(crate) fn collect_files(dir: &Path) -> Result<BTreeMap<String, Vec<u8>>, JudgeError> {
    let mut collection = Collection {
        files: BTreeMap::new(),
        total: 0,
    };
    visit(dir, dir, &mut collection)?;
    Ok(collection.files)
}

fn visit(root: &Path, dir: &Path, collection: &mut Collection) -> Result<(), JudgeError> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir).map_err(|e| JudgeError::Staging(e.to_string()))? {
        let entry = entry.map_err(|e| JudgeError::Staging(e.to_string()))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        // Phase 34 (the Phase 9 deferred finding): the staging dir is a HOST
        // path, and a sandbox program can leave a symlink whose ABSOLUTE
        // target resolves against the HOST filesystem once the worker reads
        // it back (the container is gone — nothing can write between the
        // check and the read, so there is no TOCTOU window). The entry's own
        // file type (from the directory entry — it does NOT follow symlinks,
        // unlike `path.is_dir()`/`path.is_file()`) decides: a symlink is
        // SKIPPED — never recursed into, never read. Symlinked outputs are
        // anomalous (the wrapper's artifacts and legitimate outputs are
        // regular files); skipping them makes the comparison see them as
        // missing (a sane wrong_answer) instead of reading host files.
        let file_type = entry
            .file_type()
            .map_err(|e| JudgeError::Staging(e.to_string()))?;
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            visit(root, &path, collection)?;
        } else if file_type.is_file() {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let rel_str = rel
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            // Hidden intermediate artifacts never leak into comparisons.
            if name.starts_with('.') {
                continue;
            }
            let len = entry
                .metadata()
                .map_err(|e| JudgeError::Staging(e.to_string()))?
                .len();
            if len > MAX_OUTPUT_FILE_BYTES {
                return Err(JudgeError::Staging(format!(
                    "output file {rel_str} exceeds the per-file cap ({} bytes)",
                    MAX_OUTPUT_FILE_BYTES
                )));
            }
            if collection.total + len > MAX_OUTPUT_TOTAL_BYTES {
                return Err(JudgeError::Staging(format!(
                    "output total exceeds {} bytes",
                    MAX_OUTPUT_TOTAL_BYTES
                )));
            }
            let bytes = std::fs::read(&path).map_err(|e| JudgeError::Staging(e.to_string()))?;
            collection.total += bytes.len() as u64;
            collection.files.insert(rel_str, bytes);
        }
    }
    Ok(())
}

/// Read a text capture file, taking at most `cap_bytes` (bounded read — never
/// loads more than the cap into memory; useful for diff summaries and logs,
/// where silent truncation is acceptable).
pub(crate) fn read_text_file(path: &Path, cap_bytes: usize) -> String {
    match read_capped(path, cap_bytes) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => String::new(),
    }
}

/// Read a text capture file for SCORING: errors out when the file exceeds
/// `cap_bytes` rather than silently truncating a comparison (diff/verdicts
/// for a run with oversized output must fail loudly, not score wrongly).
pub(crate) fn read_text_file_checked(path: &Path, cap_bytes: usize) -> Result<String, JudgeError> {
    let bytes = read_capped(path, cap_bytes)?;
    if bytes.len() as u64 > cap_bytes as u64 {
        return Err(JudgeError::Staging(format!(
            "output file {} exceeds {} bytes",
            path.display(),
            cap_bytes
        )));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn read_capped(path: &Path, cap: usize) -> Result<Vec<u8>, JudgeError> {
    use std::io::Read;
    // Phase 34 (the Phase 9 deferred finding): never follow symlinks — the
    // staging dir is a HOST path, and a sandbox program can pre-create a
    // capture file (stdout.txt/stderr.txt) as a symlink whose ABSOLUTE target
    // resolves against the HOST filesystem at read-back time. A symlinked
    // capture is tampering: fail the run (Staging is PERMANENT — retrying
    // cannot fix it) instead of reading host files. The container is gone by
    // read-back, so nothing can write between this check and the open (no
    // TOCTOU window).
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| JudgeError::Staging(format!("stat {}: {e}", path.display())))?;
    if meta.file_type().is_symlink() {
        return Err(JudgeError::Staging(format!(
            "refusing to read {}: it is a symlink (sandbox tampering?)",
            path.display()
        )));
    }
    let file = std::fs::File::open(path)
        .map_err(|e| JudgeError::Staging(format!("read {}: {e}", path.display())))?;
    let mut buf = Vec::new();
    let mut limited = file.take(cap as u64 + 1);
    limited
        .read_to_end(&mut buf)
        .map_err(|e| JudgeError::Staging(format!("read {}: {e}", path.display())))?;
    Ok(buf)
}

pub(crate) fn base64_decode(s: &str) -> Result<Vec<u8>, JudgeError> {
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .map_err(|e| JudgeError::Staging(e.to_string()))
}

// Staging + compilation (shared by submission judging and curation checks) ---

/// The staged source of a solution (the compile step mutates the compile
/// dir in place; the caller never needs the staged file name).
pub(crate) struct PreparedSolution {
    /// Java main class passed to `java -cp compiled <Class>` (None for other
    /// languages or when Java cannot be launched standalone).
    pub java_class: Option<String>,
    /// The solution's payload (R-phase 1): rel path → bytes, carried by
    /// EVERY run dir — the staged source + extra files (Go's go.mod) + the
    /// compiled artifacts (rel paths under `compiled/`, collected through
    /// the symlink-safe walk). [`execute_subtask`] writes each entry into
    /// the fresh run dir through [`safepath::safe_write_file`] (0755 for
    /// `compiled/` entries — the solution binary must be executable for
    /// uid 1000).
    pub payload: Vec<(String, Vec<u8>)>,
}

/// Per-file and total caps for the compiled-artifact payload copy (R-phase
/// 1). The compile container's `--ulimit fsize` already bounds every file it
/// writes (8 MiB default — 64 MiB for Go's compiler, the spec's
/// `GO_COMPILE_FSIZE_LIMIT_BYTES`), and the staging disk watchdog bounds the
/// compile dir while it runs; these caps bound what the WORKER pulls into
/// memory when handing the artifacts to each run dir. Generous beyond any
/// legitimate single-file artifact (a hello-world binary is ~2 MiB) — a
/// violation means tampering, and fails the run (Staging, permanent).
pub(crate) const MAX_ARTIFACT_FILE_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_ARTIFACT_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

/// Collect the compiled artifacts under `dir` (rel path → bytes, sorted).
/// The symlink-safe sibling of [`collect_files`] for the COMPILE dir: the
/// compiler never emits symlinks, but the walk refuses them anyway (the
/// compile container ran untrusted-source compilation as uid 1000 — a
/// defense-in-depth posture, mirroring Phase 34's read guards). Caps per
/// [`MAX_ARTIFACT_FILE_BYTES`] / [`MAX_ARTIFACT_TOTAL_BYTES`]; hidden files
/// are skipped (`.compiler_stderr` stays in the compile dir — the worker
/// reads it there for the failure detail, it never rides into a run dir).
fn collect_artifacts(dir: &Path) -> Result<BTreeMap<String, Vec<u8>>, JudgeError> {
    let mut out = BTreeMap::new();
    let mut total = 0u64;
    collect_artifacts_into(dir, dir, &mut out, &mut total)?;
    Ok(out)
}

fn collect_artifacts_into(
    root: &Path,
    dir: &Path,
    out: &mut BTreeMap<String, Vec<u8>>,
    total: &mut u64,
) -> Result<(), JudgeError> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir).map_err(|e| JudgeError::Resource(e.to_string()))? {
        let entry = entry.map_err(|e| JudgeError::Resource(e.to_string()))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        // The entry's own file type (from the directory entry — it does NOT
        // follow symlinks): a symlinked artifact is skipped, never read
        // through (Phase 34 posture).
        let file_type = entry
            .file_type()
            .map_err(|e| JudgeError::Resource(e.to_string()))?;
        if file_type.is_symlink() {
            continue;
        }
        if name.starts_with('.') {
            continue;
        }
        if file_type.is_dir() {
            collect_artifacts_into(root, &path, out, total)?;
        } else if file_type.is_file() {
            let len = entry
                .metadata()
                .map_err(|e| JudgeError::Resource(e.to_string()))?
                .len();
            if len > MAX_ARTIFACT_FILE_BYTES {
                return Err(JudgeError::Staging(format!(
                    "compiled artifact {name} exceeds the {}-byte copy cap",
                    MAX_ARTIFACT_FILE_BYTES
                )));
            }
            if *total + len > MAX_ARTIFACT_TOTAL_BYTES {
                return Err(JudgeError::Staging(format!(
                    "compiled artifacts exceed the {}-byte copy cap",
                    MAX_ARTIFACT_TOTAL_BYTES
                )));
            }
            let bytes = std::fs::read(&path).map_err(|e| JudgeError::Resource(e.to_string()))?;
            *total += bytes.len() as u64;
            let rel = path.strip_prefix(root).unwrap_or(&path);
            out.insert(rel.to_string_lossy().into_owned(), bytes);
        }
    }
    Ok(())
}

/// Stage a solution's source into the COMPILE dir and compile it (interpreted
/// languages skip the compile step). Returns the prepared artifacts and — on
/// compile failure — the compiler stderr tail; a `None` second element means
/// the source is ready to run.
///
/// Everything language-specific (source naming, extra staged files like
/// Go's `go.mod`, the compile command) comes from the language registry
/// (`crate::languages`) — Phase 12.
///
/// R-phase 1 (C1): the compile runs in its OWN staging dir (`compile/`,
/// mounted at `/work` for the compile container alone — the compile dir is
/// not shared with any run), every staged file goes through the guarded
/// write path, and the compiled artifacts are collected into the solution
/// payload here — [`execute_subtask`] hands them to each run dir later,
/// through guarded reads+writes.
pub(crate) async fn prepare_and_compile(
    config: &WorkerConfig,
    staging: &StagingGuard,
    language: Language,
    source: &str,
    name_seed: uuid::Uuid,
) -> Result<(PreparedSolution, Option<String>), JudgeError> {
    let spec = languages::spec_for(language);
    let dirs = staging.compile_dirs();
    safepath::prepare_run_dir(&dirs.container)?;

    // Stage the source — under the public class name for Java (javac requires
    // the file name to match), otherwise as solution.<ext> — plus any extra
    // files the language needs beside it (Go's minimal go.mod). Guarded
    // writes (C1): fresh reset dir, symlink-refusing, O_NOFOLLOW.
    let source_name = languages::stage_source_name(spec, source);
    safepath::safe_write_file(&dirs.container.join(&source_name), source.as_bytes())?;
    let mut payload = vec![(source_name.clone(), source.as_bytes().to_vec())];
    for (name, content) in spec.extra_staged_files {
        safepath::safe_write_file(&dirs.container.join(name), content.as_bytes())?;
        payload.push(((*name).to_string(), content.as_bytes().to_vec()));
    }
    // compiled/ must pre-exist: the compile command redirects the compiler
    // stderr there (the failure detail the author sees).
    safepath::safe_create_dir_all(&dirs.container.join("compiled"))?;

    let java_class = match spec.source_naming {
        languages::SourceNaming::JavaPublicClass => {
            Some(languages::java_main_class(source, "solution"))
        }
        languages::SourceNaming::FixedExtension => None,
    };
    let mut prepared = PreparedSolution {
        java_class: java_class.clone(),
        payload: Vec::new(),
    };

    if spec.compile.is_none() {
        // Interpreted (Python): no compile step — the payload is the source
        // + extras; every run dir gets them through the guarded write path.
        prepared.payload = payload;
        return Ok((prepared, None));
    }

    let image = config.image_for(language).to_string();
    let compile_name = container_name(name_seed, "compile", -1);
    let compile = compile::compile_source(
        config,
        spec,
        &image,
        staging,
        &compile_name,
        &source_name,
        config.compile_time_limit_ms,
    )
    .await?;
    if !compile.ok {
        return Ok((prepared, Some(compile.compiler_stderr_tail)));
    }
    // The compiled artifacts join the payload (guarded walk — symlinks
    // skipped, caps enforced). They ride into EVERY run dir from here.
    for (rel, bytes) in collect_artifacts(&dirs.container.join("compiled"))? {
        payload.push((format!("compiled/{rel}"), bytes));
    }
    prepared.payload = payload;
    Ok((prepared, None))
}

/// Persist compile-failure verdicts for every graded subtask.
async fn record_compile_failures(
    pool: &sqlx::PgPool,
    run_id: uuid::Uuid,
    subtasks: &[SubtaskRecord],
    compiler_stderr_tail: &str,
) -> Result<(), JudgeError> {
    let trimmed = compiler_stderr_tail.trim();
    let reason = if trimmed.is_empty() {
        "compilation failed".to_string()
    } else {
        let truncated: String = trimmed.chars().take(2000).collect();
        format!("compilation failed: {truncated}")
    };
    for st in subtasks {
        db::insert_subtask_result(
            pool,
            &SubtaskResultRow {
                judge_run_id: run_id,
                subtask_id: st.id,
                verdict: SubtaskVerdict::CompileError,
                time_ms: None,
                memory_kb: None,
                output_score: 0.0,
                time_factor: 0.0,
                memory_ok: true,
                score: 0.0,
                diff_summary: Some(reason.clone()),
            },
        )
        .await?;
    }
    Ok(())
}

/// The main entry point. `submission_id` must exist (else SubmissionNotFound).
/// Processes the submission as attempt 1 (the `--once` mode and direct
/// callers); the queue loop uses [`process_submission_with_attempt`].
pub async fn process_submission(
    pool: &sqlx::PgPool,
    config: &WorkerConfig,
    submission_id: uuid::Uuid,
) -> Result<JudgeOutcome, JudgeError> {
    process_submission_with_attempt(pool, config, submission_id, 1).await
}

/// The main entry point with the Phase 11 attempt number (1-based). The
/// attempt only affects the staging dir name: a SIGKILLed worker skips the
/// `StagingGuard` cleanup, so a retried/recovered job must never inherit the
/// files a crashed attempt left behind (stale `stdout.txt` etc. would be
/// compared against the new attempt's output).
pub async fn process_submission_with_attempt(
    pool: &sqlx::PgPool,
    config: &WorkerConfig,
    submission_id: uuid::Uuid,
    attempt: u32,
) -> Result<JudgeOutcome, JudgeError> {
    let started = Instant::now();

    let (submission, statement, subtasks) = db::load_submission(pool, submission_id)
        .await
        .map_err(|e| match e {
            sqlx::Error::RowNotFound => JudgeError::SubmissionNotFound,
            other => JudgeError::Db(other),
        })?;

    let graded: Vec<SubtaskRecord> = subtasks.iter().filter(|s| s.hidden).cloned().collect();

    // Resolve the stored source.
    let source_path = db::resolve_source_path(&config.storage_dir, &submission.source_file)
        .map_err(JudgeError::Source)?;
    let source = std::fs::read_to_string(&source_path)
        .map_err(|e| JudgeError::Source(format!("read {}: {e}", source_path.display())))?;

    // Staging root (per-submission AND per-attempt; never reused across
    // submissions, and a crashed attempt's leftovers can never leak into a
    // retry — see process_submission_with_attempt).
    let staging = create_run_staging(
        config,
        &format!("prepass-judging-{submission_id}-a{attempt}"),
    )?;

    // Judge run row + status.
    let run_id = db::insert_judge_run(pool, submission_id, SubmissionStatus::Compiling).await?;
    db::mark_status(
        pool,
        submission_id,
        Some(run_id),
        SubmissionStatus::Compiling,
    )
    .await?;
    // ---- stage + compile phase (skip for python) ----
    // M7: stage/compile against the language RECORDED ON THE SUBMISSION, not
    // the statement's CURRENT language. The statement's language is
    // author-editable via PUT while submissions sit in the queue (realistic
    // with a backlog), and judging a queued submission under the NEW
    // language's pipeline (e.g. a `.py` source staged as `solution.cpp` and
    // compiled with g++) silently corrupts the result. `submission.language`
    // is the language the source was actually written in. (The author-alone
    // pipelines — check.rs / generation.rs — validate/generate the
    // statement's OWN solutions, where `statement.language` is correct and
    // stays.)
    let (prepared, compile_failure) = prepare_and_compile(
        config,
        &staging,
        submission.language,
        &source,
        submission_id,
    )
    .await?;
    // R-phase 1: the ctx carries the prepared payload — every per-subtask
    // run dir receives the source + artifacts through guarded writes.
    let ctx = RunCtx {
        config,
        staging: &staging,
        name_seed: submission_id,
        payload: &prepared.payload,
    };
    if let Some(compiler_stderr_tail) = compile_failure {
        record_compile_failures(pool, run_id, &graded, &compiler_stderr_tail).await?;
        let duration_ms = started.elapsed().as_millis() as u64;
        db::finalize_judge_run(
            pool,
            run_id,
            0.0,
            duration_ms as i64,
            SubmissionStatus::Failed,
        )
        .await?;
        db::mark_status(pool, submission_id, None, SubmissionStatus::Failed).await?;
        return Ok(JudgeOutcome {
            scored: false,
            aggregate_pct: 0.0,
            duration_ms,
        });
    }
    let java_class = prepared.java_class;

    // ---- per-subtask scoring phase ----
    db::mark_status(pool, submission_id, Some(run_id), SubmissionStatus::Running).await?;

    let mut parts: Vec<(f64, f64)> = Vec::new(); // (weight, score 0..100)
    for st in &graded {
        // io_mode stays resolved per-subtask/statement EXACTLY as before —
        // the worker's SubmissionRecord carries no io_mode and the M7 fix
        // is language-only (do not invent an io_mode field on submissions).
        let effective_io = st.io_mode.unwrap_or(statement.io_mode);
        let score_pct = run_subtask(
            &ctx,
            pool,
            run_id,
            st,
            effective_io,
            // M7: run with the submission's recorded language (same reasoning
            // as the compile call above) — the launch command/toolchain must
            // match the source that was actually written.
            submission.language,
            java_class.as_deref(),
        )
        .await?;
        parts.push((st.weight, score_pct));
    }

    let aggregate_pct = scoring::aggregate_pct(&parts);
    let duration_ms = started.elapsed().as_millis() as u64;
    db::finalize_judge_run(
        pool,
        run_id,
        aggregate_pct,
        duration_ms as i64,
        SubmissionStatus::Scored,
    )
    .await?;
    db::upsert_score(
        pool,
        submission.user_id,
        submission.statement_id,
        aggregate_pct,
    )
    .await?;
    db::mark_status(pool, submission_id, None, SubmissionStatus::Scored).await?;

    Ok(JudgeOutcome {
        scored: true,
        aggregate_pct,
        duration_ms,
    })
}

/// The result of one subtask's execution — everything the caller needs to
/// persist (submission runs) or report (curation checks). Fields mirror the
/// `subtask_results` row shape.
#[derive(Debug, Clone)]
pub(crate) struct SubtaskOutcome {
    pub verdict: SubtaskVerdict,
    pub time_ms: Option<i32>,
    pub memory_kb: Option<i64>,
    pub output_score: f64,
    pub time_factor: f64,
    pub memory_ok: bool,
    pub score: f64,
    pub diff_summary: Option<String>,
}

/// Stage one subtask's inputs, run it in the sandbox and classify the run.
/// No database access — shared by submission judging and curation checks.
///
/// R-phase 1 (C1): the run gets its OWN staging dir (`run-<pos>/`, mounted
/// at `/work` for this run alone — the container can never reach another
/// position's staging or the run root). The dir is reset first (defense in
/// depth), the solution payload is handed over through guarded writes, and
/// the inputs are staged through the guarded write path too.
pub(crate) async fn execute_subtask(
    ctx: &RunCtx<'_>,
    st: &SubtaskRecord,
    io: IoMode,
    language: Language,
    java_class: Option<&str>,
) -> Result<SubtaskOutcome, JudgeError> {
    let config = ctx.config;
    let staging = ctx.staging;
    let pos = st.position;
    let dirs = staging.run_dirs(pos);
    safepath::prepare_run_dir(&dirs.container)?;

    // ---- hand the solution payload over (guarded writes — C1) ----
    stage_solution_payload(&dirs.container, ctx.payload)?;

    // ---- stage inputs ----
    match io {
        IoMode::Stdin | IoMode::Files => stage_inputs(&dirs.container, io, st)?,
        IoMode::Both => {
            // Legacy rows may carry "both"; authoring rejects it since
            // Phase 17 — the judge fails it defensively. Record a clear
            // failure and continue.
            return Ok(SubtaskOutcome {
                verdict: SubtaskVerdict::RuntimeError,
                time_ms: None,
                memory_kb: None,
                output_score: 0.0,
                time_factor: 0.0,
                memory_ok: true,
                score: 0.0,
                diff_summary: Some("io_mode 'both' is not supported by the judge yet".to_string()),
            });
        }
    }
    if io == IoMode::Files {
        // The program's output tree (files mode) — created sandbox-writable.
        safepath::safe_create_dir_all(&dirs.container.join("output"))?;
    }

    // ---- run the sandbox ----
    let spec = languages::spec_for(language);
    let launch = languages::launch_command(spec, java_class);
    let wrapper = run_wrapper(io, &launch);
    let run_name = container_name(ctx.name_seed, "run", pos);
    let hardening = build_hardening(config, staging)?;
    let mut params = SandboxParams {
        // R-phase 1: the wrapper's captures land in the run dir (= /work
        // inside the container); that dir is also what the disk watchdog
        // polls (per-run isolation makes it the precise cap bound).
        capture_dir: &dirs.container,
        ..SandboxParams::new(
            config.image_for(language),
            &run_name,
            &wrapper,
            &dirs.host,
            st.memory_limit_mb as i64,
            st.time_limit_ms as u64,
        )
    };
    // Phase 11: the hard kill deadline is limit + grace — the scoring limit
    // itself is no longer the kill bound (a program slightly past its limit
    // may still exit on its own and be classified by its measured time).
    params.kill_deadline_ms = (st.time_limit_ms as u64).saturating_add(config.kill_grace_ms);
    apply_hardening(&mut params, &hardening, &dirs.container);

    let run_outcome = run_sandbox(&config.docker_bin, &params).await?;
    // Staging disk watchdog: a run that filled its staging dir is failed,
    // never scored (compile + evaluator phases check the same way).
    check_disk_watchdog(&run_outcome, config, "run")?;
    let peak = read_peak_memory_bytes(&dirs.container);
    let wall_time_ms = run_outcome.wall_time_ms;
    let program_time_ms = run_outcome.program_time_ms;

    // ---- classify the run ----
    let captured = Captured {
        outcome: run_outcome,
        peak,
        wall_time_ms,
        program_time_ms,
    };
    let (verdict, time_factor, output_score, diff_summary, memory_ok) =
        classify_run(ctx, st, io, language, &captured, &dirs.container, pos).await?;

    // Hard failures (timeouts / OOM / crashes) already encode output_score
    // 0 and time_factor 0 in classify_run, so the weighted score below is 0.
    let score_pct = scoring::subtask_score(output_score, time_factor) * 100.0;

    // Reported time: the in-container PROGRAM time when the wrapper managed
    // to write it (Phase 11 — excludes container boot overhead), falling back
    // to the container lifetime for killed runs.
    let reported_time_ms = captured
        .program_time_ms
        .unwrap_or(captured.wall_time_ms)
        .min(i32::MAX as u64) as i32;

    Ok(SubtaskOutcome {
        verdict,
        time_ms: Some(reported_time_ms),
        memory_kb: captured.peak.map(|b| (b / 1024) as i64),
        output_score,
        time_factor,
        memory_ok,
        score: score_pct,
        diff_summary,
    })
}

/// Hand the prepared solution's payload to a fresh run dir (R-phase 1 /
/// C1): every entry through the guarded write path — `compiled/` entries
/// land 0755 (the solution binary must be executable for uid 1000), the
/// rest 0644. Missing parents are created guarded. Factored out (dir in,
/// writes out) so the symlink pins can drive it directly.
fn stage_solution_payload(run_dir: &Path, payload: &[(String, Vec<u8>)]) -> Result<(), JudgeError> {
    for (rel, bytes) in payload {
        let dest = run_dir.join(rel);
        if rel.starts_with("compiled/") {
            safepath::safe_write_file_exec(&dest, bytes)?;
        } else {
            safepath::safe_write_file(&dest, bytes)?;
        }
    }
    Ok(())
}

/// Stage one subtask's inputs into its run dir (R-phase 1 / C1 — the exact
/// sites the review flagged: `input.txt` for stdin mode, the `input/<path>`
/// tree for files mode). Guarded writes: a symlink at the target OR any
/// parent component fails the run as a permanent `Staging` error instead of
/// being written through. Factored out (dir in, writes out) so the symlink
/// pins can drive it directly.
fn stage_inputs(dir: &Path, io: IoMode, st: &SubtaskRecord) -> Result<(), JudgeError> {
    match io {
        IoMode::Stdin => {
            let input = st.input_text.clone().unwrap_or_default();
            safepath::safe_write_file(&dir.join("input.txt"), input.as_bytes())?;
        }
        IoMode::Files => {
            let files = st.input_files.clone().unwrap_or_default();
            for f in &files {
                // The API rejects traversal components in file paths
                // (`file_path_violation`); the guarded walk refuses any
                // symlinked component regardless — defense in depth.
                let bytes = base64_decode(&f.content_b64)?;
                safepath::safe_write_file(&dir.join("input").join(&f.path), &bytes)?;
            }
        }
        IoMode::Both => {
            // execute_subtask rejects "both" before staging — defensive
            // error, never a panic in a library path.
            return Err(JudgeError::Staging(
                "io_mode 'both' is not supported by the judge".to_string(),
            ));
        }
    }
    Ok(())
}

/// Run one graded subtask and persist the result (submission judging only).
async fn run_subtask(
    ctx: &RunCtx<'_>,
    pool: &sqlx::PgPool,
    run_id: uuid::Uuid,
    st: &SubtaskRecord,
    io: IoMode,
    language: Language,
    java_class: Option<&str>,
) -> Result<f64, JudgeError> {
    let outcome = execute_subtask(ctx, st, io, language, java_class).await?;
    db::insert_subtask_result(
        pool,
        &SubtaskResultRow {
            judge_run_id: run_id,
            subtask_id: st.id,
            verdict: outcome.verdict,
            time_ms: outcome.time_ms,
            memory_kb: outcome.memory_kb,
            output_score: outcome.output_score,
            time_factor: outcome.time_factor,
            memory_ok: outcome.memory_ok,
            score: outcome.score,
            diff_summary: outcome.diff_summary,
        },
    )
    .await?;

    Ok(outcome.score)
}

/// Phase 11 TLE classification tolerance (ms).
///
/// The in-container measurement starts at the wrapper (after container boot
/// and shell startup) but still includes the LANGUAGE RUNTIME's own startup
/// (e.g. the CPython interpreter) plus scheduler jitter — a program that
/// sleeps *exactly* `time_limit_ms` therefore measures slightly beyond the
/// limit. This tolerance absorbs that systematic overhead so "sleep exactly
/// at the limit" is NOT classified TLE, while clearly-beyond runs (the
/// Phase 11 tests use limit + ~1 s) still are. It is deliberately far below
/// `JUDGE_KILL_GRACE_MS` (default 1000): a run may only exit on its own —
/// and be classified by measurement — within the grace window; past the hard
/// kill deadline the worker kills it and the verdict comes from the kill.
///
/// Author guidance (unchanged since Phase 4): set `time_target_ms` with
/// headroom — runtime startup eats the budget, the judge just measures it
/// honestly now.
pub const TLE_TOLERANCE_MS: u64 = 500;

/// Classify one run and compute its score components (verdict, time_factor,
/// output_score, diff_summary, memory_ok).
async fn classify_run(
    ctx: &RunCtx<'_>,
    st: &SubtaskRecord,
    io: IoMode,
    language: Language,
    captured: &Captured,
    sub_dir: &Path,
    pos: i32,
) -> Result<(SubtaskVerdict, f64, f64, Option<String>, bool), JudgeError> {
    let run_outcome = &captured.outcome;
    let peak = captured.peak;
    let wall_time_ms = captured.wall_time_ms;
    // Phase 11 timing basis: the measured in-container program time when
    // available (killed runs have none — they fall back to the container
    // lifetime, which is only used for the kill detail message).
    let measured_ms = captured.program_time_ms.unwrap_or(wall_time_ms);

    let limit_bytes = (st.memory_limit_mb as u64) * 1024 * 1024;
    let peak_over_limit = peak.map(|p| p > limit_bytes).unwrap_or(false);
    // OOM detection fallback (docs/SECURITY.md §memory): under gVisor (runsc)
    // the container's cgroup layout may expose none of the peak-memory files
    // the wrapper probes, and docker inspect may not report OOMKilled. When
    // the container died from SIGKILL (exit 137) WITHOUT our timeout kill,
    // the only remaining SIGKILL source in the sandbox is the kernel/cgroup
    // OOM killer — classify it as memory_limit_exceeded. (A program that
    // deliberately exits 137 is scored as memory_limit_exceeded too — the
    // conventional judge interpretation; see docs/SECURITY.md.)
    let sigkill_oom_fallback = !run_outcome.timed_out && run_outcome.exit_code == 137;
    let peak_over = run_outcome.oom_killed || peak_over_limit || sigkill_oom_fallback;

    // 1. Hard kills (time/memory) — score stays 0.
    if run_outcome.timed_out {
        let time_factor = 0.0;
        return Ok((
            SubtaskVerdict::TimeLimitExceeded,
            time_factor,
            0.0,
            Some(format!(
                "killed after {} ms — beyond the hard deadline (limit {} ms + {} ms grace)",
                wall_time_ms, st.time_limit_ms, ctx.config.kill_grace_ms
            )),
            true,
        ));
    }
    // 1b. Phase 11: the program EXITED on its own, but its measured
    // in-container time is beyond the limit (+ tolerance) → time_limit_exceeded.
    // The host-side kill deadline is only the backstop; the measurement is
    // the classification basis (container boot overhead no longer eats the
    // budget, so this fires purely on the program's own runtime).
    if let Some(program_ms) = captured.program_time_ms {
        let threshold = (st.time_limit_ms as u64).saturating_add(TLE_TOLERANCE_MS);
        if program_ms > threshold {
            let time_factor = 0.0;
            return Ok((
                SubtaskVerdict::TimeLimitExceeded,
                time_factor,
                0.0,
                Some(format!(
                    "ran for {} ms in-container — beyond the {} ms limit (+{TLE_TOLERANCE_MS} ms tolerance), not killed",
                    program_ms, st.time_limit_ms
                )),
                true,
            ));
        }
    }
    if peak_over {
        return Ok((
            SubtaskVerdict::MemoryLimitExceeded,
            0.0,
            0.0,
            Some(match (peak, run_outcome.oom_killed) {
                (Some(p), _) if p > limit_bytes => format!(
                    "peak memory {p} bytes exceeded limit {} MB",
                    st.memory_limit_mb
                ),
                (_, true) => format!("OOM-killed (limit {} MB)", st.memory_limit_mb),
                _ => format!(
                    "killed by SIGKILL (exit 137) at the {} MB memory limit — OOM \
                     fallback for runtimes without cgroup peak files",
                    st.memory_limit_mb
                ),
            }),
            false,
        ));
    }

    // 2. Program non-zero exit.
    if run_outcome.exit_code != 0 {
        let stderr_tail = read_text_file(&sub_dir.join("stderr.txt"), 2000);
        let crash = run_outcome.exit_code >= 128;
        return Ok((
            if crash {
                SubtaskVerdict::Crash
            } else {
                SubtaskVerdict::RuntimeError
            },
            0.0,
            0.0,
            Some(if stderr_tail.trim().is_empty() {
                format!("exit code {}", run_outcome.exit_code)
            } else {
                format!(
                    "exit code {}: {}",
                    run_outcome.exit_code,
                    stderr_tail.trim()
                )
            }),
            true,
        ));
    }

    // 3. Clean run — compare outputs. The curve uses the measured in-container
    // program time (Phase 11), clamped at the limit as before.
    let time_factor = scoring::time_factor(
        measured_ms.min(st.time_limit_ms as u64),
        st.time_target_ms as u64,
        st.time_limit_ms as u64,
    );

    let (output_score, diff_summary, forced_verdict) =
        match compare_outputs(ctx, st, io, language, sub_dir, pos).await? {
            ComparisonResult::Scored(score, summary) => (score, summary, None),
            // Phase 23 (the evaluator failure-mode fix): the comparison
            // INFRASTRUCTURE failed (custom-evaluator crash/timeout/invalid
            // output) — the documented intent (this module's header + the
            // Phase 4 contract) is verdict `runtime_error`, NOT a silent
            // wrong_answer: a broken evaluator is a judge-side failure, not
            // a wrong answer by the submission.
            ComparisonResult::Failed(reason) => {
                (0.0, Some(reason), Some(SubtaskVerdict::RuntimeError))
            }
        };

    let (verdict, memory_ok) = if let Some(v) = forced_verdict {
        (v, true)
    } else if output_score >= 1.0 {
        (SubtaskVerdict::Correct, true)
    } else {
        (SubtaskVerdict::WrongAnswer, true)
    };

    Ok((verdict, time_factor, output_score, diff_summary, memory_ok))
}

/// The outcome of one comparison — a graded score, or an infrastructure
/// failure (the custom evaluator itself crashed/timed out/produced invalid
/// output). Phase 23: the split exists so an evaluator failure lands as
/// verdict `runtime_error` (the documented contract) instead of being
/// indistinguishable from a legitimate low score.
enum ComparisonResult {
    /// A graded comparison: (output_score 0..1, diff summary).
    Scored(f64, Option<String>),
    /// The comparison infrastructure failed — verdict runtime_error.
    Failed(String),
}

/// Built-in or custom-evaluator comparison over the captured outputs.
async fn compare_outputs(
    ctx: &RunCtx<'_>,
    st: &SubtaskRecord,
    io: IoMode,
    language: Language,
    sub_dir: &Path,
    pos: i32,
) -> Result<ComparisonResult, JudgeError> {
    match st.comparison {
        ComparisonType::FileDiff => {
            let expected = expected_files_map(st)?;
            let actual = collect_files(&sub_dir.join("output"))?;
            match scoring::file_diff_match(&expected, &actual) {
                Ok(()) => Ok(ComparisonResult::Scored(1.0, None)),
                Err(summary) => Ok(ComparisonResult::Scored(0.0, Some(summary))),
            }
        }
        ComparisonType::Exact
        | ComparisonType::UnorderedLines
        | ComparisonType::NumericTolerance => {
            let actual = read_text_file_checked(
                &sub_dir.join("stdout.txt"),
                MAX_OUTPUT_FILE_BYTES as usize,
            )?;
            let expected = st.expected_output.as_deref().unwrap_or("");
            match st.comparison {
                ComparisonType::Exact => Ok(if scoring::exact_match(expected, &actual) {
                    ComparisonResult::Scored(1.0, None)
                } else {
                    ComparisonResult::Scored(
                        0.0,
                        Some(format!(
                            "output mismatch (expected {} bytes, got {})",
                            expected.len(),
                            actual.len()
                        )),
                    )
                }),
                ComparisonType::UnorderedLines => {
                    Ok(if scoring::unordered_lines_match(expected, &actual) {
                        ComparisonResult::Scored(1.0, None)
                    } else {
                        ComparisonResult::Scored(
                            0.0,
                            Some(format!(
                                "unordered-line mismatch (expected {} lines, got {})",
                                expected.lines().count(),
                                actual.lines().count()
                            )),
                        )
                    })
                }
                ComparisonType::NumericTolerance => {
                    let tol = st.tolerance.unwrap_or(0.0);
                    Ok(
                        if scoring::numeric_tolerance_match(expected, &actual, tol) {
                            ComparisonResult::Scored(1.0, None)
                        } else {
                            ComparisonResult::Scored(
                                0.0,
                                Some("numeric mismatch within tolerance".to_string()),
                            )
                        },
                    )
                }
                _ => unreachable!(),
            }
        }
        ComparisonType::CustomEvaluator => {
            run_custom_evaluator(ctx, st, io, language, sub_dir, pos).await
        }
    }
}

/// Decode expected files into a path → bytes map.
fn expected_files_map(st: &SubtaskRecord) -> Result<BTreeMap<String, Vec<u8>>, JudgeError> {
    let mut out = BTreeMap::new();
    for f in st.expected_files.as_deref().unwrap_or(&[]) {
        let bytes = base64_decode(&f.content_b64)?;
        out.insert(f.path.clone(), bytes);
    }
    Ok(out)
}

/// Copy the run's stdout/stderr captures into the evaluator's submission dir
/// (the stdin-mode eval prep).
///
/// Phase 34 (review finding 1): both READS go through [`read_capped`] — the
/// run dir is a HOST path, and the program can `unlink` + `symlink` its own
/// capture mid-run (the seccomp profile allows unlink/symlink/unlinkat/
/// symlinkat); the raw `std::fs::read` this replaces FOLLOWED the symlink, and
/// by read-back the container is gone, so the target resolved against the
/// WORKER's filesystem view — including other users' submission sources in the
/// storage volume. The copied bytes then sat in the evaluator's staging, where
/// an author-controlled evaluator could exfiltrate them via `reason` →
/// `diff_summary` → the results DTO. The guarded reader NEVER FOLLOWS a
/// symlink (refusing it) and ALWAYS CAPS the read (the raw read was uncapped).
/// The lenient skip-on-error semantics are preserved: a symlinked / oversized
/// / missing capture is simply not copied (the evaluator grades what is
/// there). Pinned by `evaluator_prep_does_not_follow_symlinked_captures`.
///
/// R-phase 1 (C1): the WRITES go through the guarded path — a symlink planted
/// at a copy destination (output.txt/stderr.txt in the evaluator's fresh
/// submission dir) fails the run as a permanent `Staging` error instead of
/// being written through. Pinned by
/// `copy_captures_for_evaluator_refuses_symlinked_destinations`.
fn copy_captures_for_evaluator(sub_dir: &Path, submission_out: &Path) -> Result<(), JudgeError> {
    if let Ok(bytes) = read_capped(&sub_dir.join("stdout.txt"), MAX_OUTPUT_FILE_BYTES as usize) {
        safepath::safe_write_file(&submission_out.join("output.txt"), &bytes)?;
    }
    if let Ok(bytes) = read_capped(&sub_dir.join("stderr.txt"), MAX_OUTPUT_FILE_BYTES as usize) {
        safepath::safe_write_file(&submission_out.join("stderr.txt"), &bytes)?;
    }
    Ok(())
}

/// Copy the run's produced output tree into the evaluator's submission dir
/// (the files-mode eval prep). The READ side is Phase 34's guarded walk
/// ([`collect_files`] — symlinks skipped, caps enforced); the WRITE side is
/// the guarded path (R-phase 1 / C1 — a symlink at a destination fails the
/// run instead of being written through). Pinned by
/// `copy_produced_files_refuses_symlinked_destinations`.
fn copy_produced_files(sub_dir: &Path, submission_out: &Path) -> Result<(), JudgeError> {
    let produced = collect_files(&sub_dir.join("output"))?;
    for (path, bytes) in produced {
        safepath::safe_write_file(&submission_out.join(&path), &bytes)?;
    }
    Ok(())
}

/// Stage the expected outputs for the evaluator (R-phase 1 / C1 — guarded
/// writes). Pinned by
/// `stage_expected_outputs_refuses_symlinked_destinations`.
fn stage_expected_outputs(
    expected_dir: &Path,
    io: IoMode,
    st: &SubtaskRecord,
) -> Result<(), JudgeError> {
    match io {
        IoMode::Stdin => {
            let expected = st.expected_output.as_deref().unwrap_or("");
            safepath::safe_write_file(&expected_dir.join("output.txt"), expected.as_bytes())?;
        }
        IoMode::Files => {
            for f in st.expected_files.as_deref().unwrap_or(&[]) {
                let bytes = base64_decode(&f.content_b64)?;
                safepath::safe_write_file(&expected_dir.join(&f.path), &bytes)?;
            }
        }
        IoMode::Both => {
            // run_custom_evaluator rejects "both" before staging — defensive
            // error, never a panic in a library path.
            return Err(JudgeError::Staging(
                "io_mode 'both' is not supported by the judge".to_string(),
            ));
        }
    }
    Ok(())
}

/// Stage the expected outputs + evaluator script and run the evaluator in a
/// fresh sandbox (same limits). Returns a graded [`ComparisonResult`] —
/// Phase 23: evaluator INFRASTRUCTURE failures (timeout, non-zero exit,
/// invalid JSON, missing score) are [`ComparisonResult::Failed`] → verdict
/// `runtime_error` (the documented contract), while a legitimate score (any
/// value 0..1, clamped) grades normally (>= 1.0 → correct, else
/// wrong_answer). The failure modes are pinned by the worker tests
/// (`sandbox.rs`: crash / invalid JSON / timeout / missing fields).
async fn run_custom_evaluator(
    ctx: &RunCtx<'_>,
    st: &SubtaskRecord,
    io: IoMode,
    _language: Language,
    sub_dir: &Path,
    pos: i32,
) -> Result<ComparisonResult, JudgeError> {
    let config = ctx.config;
    let staging = ctx.staging;
    // evaluator image is language-independent (python)
    // R-phase 1 (C1): the evaluator runs in its OWN staging dir
    // (`eval-<pos>/`, mounted at `/work` for the evaluator alone) — the
    // submission's run dir (which the program just wrote) is NOT visible to
    // it, and nothing staged here is visible to any other run.
    let dirs = staging.eval_dirs(pos);
    safepath::prepare_run_dir(&dirs.container)?;

    // submission output dir
    let submission_out = dirs.container.join("submission");
    safepath::safe_create_dir_all(&submission_out)?;
    match io {
        IoMode::Stdin => {
            // Phase 34 (review finding 1): route the capture copy through the
            // guarded reader — see `copy_captures_for_evaluator`. R-phase 1:
            // the copies' writes are guarded too.
            copy_captures_for_evaluator(sub_dir, &submission_out)?;
        }
        IoMode::Files => {
            copy_produced_files(sub_dir, &submission_out)?;
        }
        IoMode::Both => {
            return Ok(ComparisonResult::Scored(
                0.0,
                Some("io_mode 'both' not supported".to_string()),
            ))
        }
    }

    // expected output dir
    let expected_dir = dirs.container.join("expected");
    safepath::safe_create_dir_all(&expected_dir)?;
    stage_expected_outputs(&expected_dir, io, st)?;

    // evaluator script (guarded write — C1)
    let evaluator_source = st
        .evaluator_source
        .clone()
        .ok_or_else(|| JudgeError::Staging("missing evaluator_source".into()))?;
    safepath::safe_write_file(
        &dirs.container.join("evaluator.py"),
        evaluator_source.as_bytes(),
    )?;

    let wrapper = {
        let peak_probe = peak_probe();
        // R-phase 1: /work IS the evaluator's staging dir — the submission/
        // expected trees and the captures sit at its root. `umask 022` —
        // the same R4-3 pin as the run wrapper: the shared probe's fresh
        // `.peakmem` stays owner-writable (0644) for the reader-side mode
        // guard.
        format!(
        "set +e\numask 022\nulimit -f 16384\ncd /work\npython3 ./evaluator.py /work/submission /work/expected > ./stdout.txt 2> ./stderr.txt\nrc=$?\n{peak_probe}\nexit $rc"
        )
    };
    let eval_name = container_name(ctx.name_seed, "eval", pos);
    let hardening = build_hardening(config, staging)?;
    let mut params = SandboxParams {
        capture_dir: &dirs.container,
        ..SandboxParams::new(
            config.image_python.as_str(),
            &eval_name,
            &wrapper,
            &dirs.host,
            st.memory_limit_mb as i64,
            config.evaluator_time_limit_ms,
        )
    };
    apply_hardening(&mut params, &hardening, &dirs.container);
    let outcome = run_sandbox(&config.docker_bin, &params).await?;
    check_disk_watchdog(&outcome, config, "evaluator")?;

    let stdout_txt = read_text_file(&dirs.container.join("stdout.txt"), 4096);
    let stderr_txt = read_text_file(&dirs.container.join("stderr.txt"), 4000);

    if outcome.timed_out {
        return Ok(ComparisonResult::Failed("evaluator timed out".to_string()));
    }
    if outcome.exit_code != 0 {
        let tail: String = stderr_txt.chars().take(1200).collect();
        return Ok(ComparisonResult::Failed(format!(
            "evaluator failed: {tail}"
        )));
    }

    // First line of stdout must be the JSON result.
    let first_line = stdout_txt.lines().next().unwrap_or("").trim();
    let parsed: serde_json::Value =
        serde_json::from_str(first_line).unwrap_or(serde_json::Value::Null);
    let score = parsed.get("score").and_then(|v| v.as_f64());
    let reason = parsed.get("reason").and_then(|v| v.as_str()).unwrap_or("");
    match score {
        Some(s) => {
            let clamped = s.clamp(0.0, 1.0);
            Ok(ComparisonResult::Scored(
                clamped,
                if reason.is_empty() {
                    None
                } else {
                    Some(reason.to_string())
                },
            ))
        }
        // Invalid JSON / a missing or non-numeric `score` — the evaluator
        // produced no gradeable result: an infrastructure failure
        // (runtime_error), not a legitimate 0 score (Phase 23 fix).
        None => Ok(ComparisonResult::Failed(
            "evaluator produced no JSON score".to_string(),
        )),
    }
}

fn run_wrapper(io: IoMode, launch: &str) -> String {
    let peak_probe = peak_probe();
    // Phase 11: timestamp around the program exec (in-container program
    // time → `.etime`), exactly like the `.peakmem` probe. The measurement
    // excludes container boot + shell startup, so that overhead no longer
    // eats the scoring budget; it still includes the language runtime's own
    // startup (see TLE_TOLERANCE_MS).
    //
    // R-phase 1 (C1): /work IS this run's OWN staging dir (per-run
    // isolation) — the wrapper works at its root; there is no shared
    // `/work/sub/<pos>` tree for the program to rename aside anymore.
    let up = uptime_ms_fn();
    // M2/R4-2: `rm -f` is UNCONDITIONAL — the FRONT of the timing line,
    // OUTSIDE the `_t0/_t1` guard, so it runs even when the measurement
    // failed (`up_ms` error) and the write is skipped: a planted `.etime`
    // must not survive a skipped write either (the capture then stays
    // absent → `None` → wall-time fallback). Why `rm -f` ALONE still does
    // not achieve "a forged value is never read" (R4-3): the program runs
    // as uid 1000 AND — in production — OWNS its run dir (chown 1000:1000
    // — safepath::prepare_run_dir; `--user 1000:1000` — docker), so it can
    // revoke its own write permission (`chmod . 0555`; owner chmod always
    // succeeds and chmod is seccomp-allowed). Unlink needs `w` on the
    // DIRECTORY regardless of the file's mode/ownership — under a locked
    // dir the wrapper's `rm -f` fails with EACCES and a planted capture
    // SURVIVES. The guarantee is therefore closed READER-SIDE: captures
    // without OWNER-WRITE are rejected as tampering (docker's
    // `capture_is_trusted` — M2/R4-3), so every plant-mode × dir-lock
    // combination lands on a real value or the fallback, never a forged
    // one: 444 plant + locked dir → rejected → `None` → wall-time fallback
    // (never favors the program); 0644/0600 plant + locked dir → the
    // wrapper's O_TRUNC write still succeeds (an existing owner-writable
    // file truncates without dir `w`) → the real value; no plant → fresh
    // 0644 (below: the wrapper pins `umask 022`, so the mode guard can
    // never reject a legitimate measurement). Residual (out of scope, plan
    // phase 4): a same-uid background child could in principle rewrite a
    // capture after this write but before container exit — neither `rm -f`
    // nor a per-run nonce closes that.
    let timing = "rm -f ./.etime 2>/dev/null; if [ -n \"$_t0\" ] && [ -n \"$_t1\" ]; then echo $(( _t1 - _t0 )) > ./.etime; fi";
    // R4-3 (M2): pin `umask 022` so every capture the wrapper creates fresh
    // is 0644 — OWNER-WRITABLE — and the reader-side mode guard can never
    // reject a legitimate measurement. POSIX sh — busybox-ash safe. (The
    // evaluator wrapper carries the same pin; it shares the peak probe.)
    match io {
        IoMode::Stdin => format!(
            "set +e\numask 022\nulimit -f 16384\ncd /work\n{up}\n_t0=$(up_ms)\n{launch} < ./input.txt > ./stdout.txt 2> ./stderr.txt\nrc=$?\n_t1=$(up_ms)\n{timing}\n{peak_probe}\necho $rc > ./.exit\nexit $rc"
        ),
        IoMode::Files => format!(
            "set +e\numask 022\nulimit -f 16384\ncd /work\n{up}\n_t0=$(up_ms)\n{launch} > ./stdout.txt 2> ./stderr.txt\nrc=$?\n_t1=$(up_ms)\n{timing}\n{peak_probe}\necho $rc > ./.exit\nexit $rc"
        ),
        IoMode::Both => unreachable!("both mode is rejected by execute_subtask"),
    }
}

/// Shell snippet defining `up_ms` — monotonic milliseconds read from
/// `/proc/uptime` (Phase 11 in-container timing).
///
/// Why not `date +%s%3N`: busybox `date` (alpine images) has no `%N`
/// support. `/proc/uptime` is present in every sandbox (procfs is mounted;
/// readable under the seccomp profile; gVisor's synthetic procfs implements
/// it) and carries centiseconds. The snippet is pure POSIX sh — verified on
/// busybox ash (python/temurin images), dash and bash (gcc:14, CI runners).
///
/// Parsing: `12345.67 23456.78` → seconds `12345`, fraction scaled to
/// milliseconds `670` → `12345670` ms. Leading zeros are stripped before the
/// arithmetic (`$(( 050 ))` would be OCTAL — 40, a real trap for fractions
/// like `.05`). A missing dot (never in practice) degrades to a zero
/// fraction; an unreadable `/proc/uptime` makes `up_ms` fail → the wrapper
/// writes NO `.etime` → the run falls back to container-lifetime timing
/// (measurement-based TLE simply cannot fire for that runtime).
fn uptime_ms_fn() -> &'static str {
    r#"up_ms() { read _u _ < /proc/uptime 2>/dev/null || return 1; _s=${_u%%.*}; _f=${_u#*.}; [ "$_f" = "$_u" ] && _f=000; case ${#_f} in 0) _f3=000;; 1) _f3="${_f}00";; 2) _f3="${_f}0";; *) _f3=$(printf '%.3s' "$_f");; esac; case $_f3 in 0*) while [ "${_f3#0}" != "$_f3" ]; do _f3="${_f3#0}"; done; [ -n "$_f3" ] || _f3=0;; esac; echo $(( _s * 1000 + _f3 )); }"#
}

/// Shell snippet that captures peak memory into `./.peakmem`, probing the
/// cgroup files that exist (docs/SECURITY.md §memory):
///
/// 1. `/sys/fs/cgroup/memory.peak` — cgroup v2 peak counter (kernel ≥ 6.1;
///    present on modern Linux hosts incl. OrbStack's VM and CI runners, and
///    what Phase 4 used once `docker stats` proved unusable there).
/// 2. `/sys/fs/cgroup/memory/memory.max_usage_in_bytes` — cgroup v1 peak.
/// 3. `/sys/fs/cgroup/memory.current` / `.../memory.usage_in_bytes` —
///    cgroup v2/v1 *current* usage: a lower bound of the peak. Only used
///    when no peak counter exists; an exceeded program is OOM-killed by the
///    cgroup anyway (the memory limit is enforced), so a lower bound can
///    never let a truly over-limit run pass the gate unkillled — and the OOM
///    verdict itself falls back to inspect state + exit 137 (classify_run).
///
/// Under gVisor (runsc) the synthetic cgroup layout may expose NONE of these
/// (no `.peakmem` is written → `memory_peak_bytes` is None); the OOM verdict
/// then relies on the exit-137 fallback. The `memory_kb` column is simply
/// NULL for such runs.
fn peak_probe() -> String {
    // M2/R4-1: `rm -f` is UNCONDITIONAL — BEFORE the probe loop, NOT inside
    // the `[ -r "$f" ]` branch. Under gVisor/runsc the peak probe finds NO
    // cgroup files at all (docs/SECURITY.md §5 — CI-observed, pin
    // 20261207.0: `memory_kb=None` on every runsc run): with the rm inside
    // the readable branch it would NEVER run there, and a program-planted
    // read-only `.peakmem` would survive for `read_peak_memory_bytes` to
    // trust — a live forgery path on the runtime SECURITY.md recommends for
    // public deploys. Unconditional: a pre-created capture is ALWAYS
    // removed — when no counter is readable, `.peakmem` stays absent →
    // `None` → the documented memory_kb-NULL fallback, which never favors
    // the program. As for `.etime` (R4-3), `rm -f` alone does NOT achieve
    // "a forged value is never read": the program can lock the run dir
    // (`chmod . 0555` — it owns the dir in production) and the rm then
    // fails with EACCES; the reader-side owner-write guard closes that
    // (docker's `capture_is_trusted`). Honest residual: under a runtime
    // WITHOUT cgroup counters AND a dir-locked run, an owner-WRITABLE
    // planted `.peakmem` (0644) survives the failed rm and is read — it
    // affects only the REPORTED `memory_kb` (memory feeds no score); a
    // planted huge value could still flip the verdict to
    // memory_limit_exceeded via `peak_over_limit`, but that is self-harm
    // only (a low plant cannot raise any score). The hard gate stays
    // cgroup-enforced (OOM kill / exit-137 fallback).
    // Shared by the run wrapper AND the evaluator wrapper — both call sites
    // get the guard (both pin `umask 022`, so fresh captures are 0644).
    "rm -f ./.peakmem 2>/dev/null; for f in /sys/fs/cgroup/memory.peak /sys/fs/cgroup/memory/memory.max_usage_in_bytes /sys/fs/cgroup/memory.current /sys/fs/cgroup/memory/memory.usage_in_bytes; do if [ -r \"$f\" ]; then cat \"$f\" > ./.peakmem 2>/dev/null && break; fi; done"
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Phase 11 retry classification — the contract the queue loop relies
    /// on (transient → requeue until max, permanent → fail immediately).
    #[test]
    fn judge_error_classification_transient_vs_permanent() {
        // Permanent: the job's own data/behavior — retrying cannot fix it.
        assert!(!JudgeError::SubmissionNotFound.is_transient());
        assert!(!JudgeError::Source("bad path".into()).is_transient());
        assert!(!JudgeError::Staging("disk cap exceeded".into()).is_transient());

        // Transient: infrastructure blips — a retry may succeed.
        assert!(JudgeError::Resource("no space left on device".into()).is_transient());
        assert!(JudgeError::Io(std::io::Error::other("boom")).is_transient());
        assert!(JudgeError::Sandbox(crate::docker::SandboxError::Spawn(
            "Cannot connect to the Docker daemon".into()
        ))
        .is_transient());
        assert!(JudgeError::Sandbox(crate::docker::SandboxError::Wait("x".into())).is_transient());
        assert!(JudgeError::Db(sqlx::Error::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "refused"
        )))
        .is_transient());
    }

    /// The in-container timing wrapper must timestamp around the program
    /// exec and write `.etime` (the same mechanism as `.peakmem`) — and the
    /// snippet must survive busybox ash (no bashisms like `[[ ]]`).
    /// R-phase 1: the wrapper works at `/work`'s root — /work IS the run's
    /// OWN staging dir (per-run isolation); the shared `/work/sub/<pos>`
    /// tree (the C1 rename-aside target) is gone.
    #[test]
    fn run_wrapper_measures_program_time_in_container() {
        for io in [IoMode::Stdin, IoMode::Files] {
            let wrapper = run_wrapper(io, "python3 /work/solution.py");
            assert!(wrapper.contains("up_ms()"), "wrapper must define up_ms");
            assert!(
                wrapper.contains("/proc/uptime"),
                "timing source must be /proc/uptime"
            );
            assert!(
                wrapper.contains("_t0=$(up_ms)"),
                "t0 must bracket the launch"
            );
            assert!(
                wrapper.contains("_t1=$(up_ms)"),
                "t1 must bracket the launch"
            );
            assert!(
                wrapper.contains("./.etime"),
                "the measured time must be written to .etime"
            );
            assert!(!wrapper.contains("[["), "busybox ash has no [[ ]]");
            // The launch sits BETWEEN the two timestamps.
            let t0 = wrapper.find("_t0=$(up_ms)").unwrap();
            let launch = wrapper.find("python3 /work/solution.py").unwrap();
            let t1 = wrapper.find("_t1=$(up_ms)").unwrap();
            assert!(
                t0 < launch && launch < t1,
                "timestamps must bracket the program"
            );
            // R-phase 1 (C1) layout pin: the wrapper cds to /work itself and
            // never references the old shared per-position tree.
            assert!(
                wrapper.contains("cd /work\n"),
                "the wrapper must cd into the run's own /work: {wrapper}"
            );
            assert!(
                !wrapper.contains("/work/sub"),
                "the shared /work/sub tree must be gone (C1): {wrapper}"
            );
        }
    }

    /// M2 pin (string-level): every capture write must be preceded by an
    /// UNCONDITIONAL `rm -f` on the SAME capture file:
    /// - `.etime` (R4-2): the rm sits at the FRONT of the timing line,
    ///   OUTSIDE the `_t0/_t1` guard — it runs even when the measurement
    ///   failed and the write is skipped (a planted `.etime` must not
    ///   survive a skipped write);
    /// - `.peakmem` (R4-1): the rm sits BEFORE the probe loop, NOT inside
    ///   the `[ -r "$f" ]` branch — under runsc NO cgroup file is readable
    ///   (SECURITY.md §5), so an rm inside the readable branch would never
    ///   run there and a planted read-only `.peakmem` would survive;
    /// - the wrappers pin `umask 022` (R4-3): fresh captures are 0644 =
    ///   owner-writable, so the reader-side mode guard can never reject a
    ///   legitimate measurement. (`rm -f` alone is NOT the whole guarantee —
    ///   a dir-locked run defeats it; the reader-side owner-write guard in
    ///   docker is pinned separately by
    ///   `peak_and_etime_readers_reject_non_owner_writable_captures`.)
    #[test]
    fn run_wrapper_removes_precreated_captures_before_writing() {
        for io in [IoMode::Stdin, IoMode::Files] {
            let wrapper = run_wrapper(io, "true");
            // R4-3 determinism: fresh captures are owner-writable (0644).
            assert!(
                wrapper.contains("umask 022"),
                "the wrapper must pin umask 022 so fresh captures are owner-writable: {wrapper}"
            );
            // .etime: the timing line carries the rm OUTSIDE the guard.
            let timing_line = wrapper
                .lines()
                .find(|l| l.contains("./.etime"))
                .expect("the wrapper must have a timing line");
            assert!(
                timing_line.starts_with("rm -f ./.etime 2>/dev/null;"),
                "the .etime rm must be UNCONDITIONAL — the front of the timing line, outside the _t0/_t1 guard (R4-2): {timing_line}"
            );
            let rm = timing_line.find("rm -f ./.etime").unwrap();
            let write = timing_line
                .find("echo $(( _t1 - _t0 )) > ./.etime")
                .expect("the .etime write must exist");
            assert!(
                rm < write,
                "rm -f must come BEFORE the .etime write: {timing_line}"
            );
            // .peakmem: the rm precedes the write (the probe-level pin below
            // checks it sits before the loop itself).
            let prm = wrapper
                .find("rm -f ./.peakmem")
                .expect("the .peakmem write must be preceded by rm -f (M2)");
            let pwrite = wrapper
                .find("cat \"$f\" > ./.peakmem")
                .expect("the .peakmem write must exist");
            assert!(
                prm < pwrite,
                "rm -f must come BEFORE the .peakmem write: {wrapper}"
            );
        }
        // The evaluator wrapper reuses the SAME guarded probe — pin it at the
        // source so both call sites can never drift apart. R4-1: the rm is
        // UNCONDITIONAL and BEFORE the loop (runsc exposes no cgroup files,
        // so the readable branch may never fire).
        let probe = peak_probe();
        assert!(
            probe.starts_with("rm -f ./.peakmem 2>/dev/null;"),
            "the probe's rm must be UNCONDITIONAL — before the for loop, not inside the readable branch (R4-1): {probe}"
        );
        let prm = probe
            .find("rm -f ./.peakmem")
            .expect("the probe must rm -f .peakmem before writing (M2)");
        let pwrite = probe
            .find("cat \"$f\" > ./.peakmem")
            .expect("the probe must write .peakmem");
        assert!(
            prm < pwrite,
            "rm -f must come BEFORE the .peakmem write: {probe}"
        );
        let loop_at = probe.find("for f in").expect("the probe must iterate");
        assert!(
            prm < loop_at,
            "rm -f must come BEFORE the probe loop (R4-1): {probe}"
        );
    }

    /// M2 pin (mechanism, host-side): run the wrapper's `.etime` timing
    /// snippet through a real POSIX shell against a pre-created READ-ONLY
    /// `.etime` (value `0`, mode 444 — exactly the review's forgery) and
    /// assert the REAL measured value replaces it. Before the fix (plain
    /// `echo … > ./.etime`), the redirect fails with EACCES on the 444 file
    /// and the forged `0` survives for `read_program_time_ms` to trust.
    /// The snippet now leads with the UNCONDITIONAL `rm -f` (R4-2): the
    /// second case pins that the rm ALSO runs when the `_t0/_t1` guard
    /// skips the write (a failed `up_ms`) — the planted file is removed and
    /// the capture stays absent → the reader answers None → wall-time
    /// fallback, never the forged value.
    #[cfg(unix)]
    #[test]
    fn timing_snippet_replaces_precreated_readonly_etime() {
        use std::os::unix::fs::PermissionsExt;
        // The timing snippet is one line of the generated wrapper — the rm
        // leads it, OUTSIDE the `_t0/_t1` guard (R4-2).
        let wrapper = run_wrapper(IoMode::Stdin, "true");
        let snippet = wrapper
            .lines()
            .find(|l| l.starts_with("rm -f ./.etime"))
            .expect("the timing snippet must be a wrapper line");

        // Case 1 — measurement present: the REAL value replaces the forgery.
        let dir = std::env::temp_dir().join(format!("prepass-m2-etime-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        // The forgery: `.etime` = `0`, mode 444, owned by the run uid.
        let forged = dir.join(".etime");
        std::fs::write(&forged, b"0\n").unwrap();
        std::fs::set_permissions(&forged, std::fs::Permissions::from_mode(0o444)).unwrap();

        // Fixed timestamps in a shell, cwd = the run dir — the forged file
        // sits exactly where the container's program planted it.
        let script = format!("_t0=1000\n_t1=3500\n{snippet}\n");
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(&script)
            .current_dir(&dir)
            .output()
            .expect("run sh");
        assert!(
            out.status.success(),
            "the timing snippet must run clean: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let content = std::fs::read_to_string(&forged).expect(".etime must exist after the write");
        assert_eq!(
            content.trim(),
            "2500",
            "the REAL measured value must replace the forged one: {content:?}"
        );
        std::fs::remove_dir_all(&dir).ok();

        // Case 2 (R4-2) — measurement FAILED (guard skips the write): the
        // unconditional rm still removes the planted capture, so it stays
        // ABSENT → `read_program_time_ms` → None → wall-time fallback.
        let dir2 =
            std::env::temp_dir().join(format!("prepass-m2-etime-skip-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir2).unwrap();
        let forged2 = dir2.join(".etime");
        std::fs::write(&forged2, b"0\n").unwrap();
        std::fs::set_permissions(&forged2, std::fs::Permissions::from_mode(0o444)).unwrap();
        // Only `_t0` — `_t1` unset, exactly the `up_ms`-failure shape.
        let script2 = format!("_t0=1000\n{snippet}\n");
        let out2 = std::process::Command::new("sh")
            .arg("-c")
            .arg(&script2)
            .current_dir(&dir2)
            .output()
            .expect("run sh");
        assert!(
            out2.status.success(),
            "the timing snippet must run clean with a skipped write: {}",
            String::from_utf8_lossy(&out2.stderr)
        );
        assert!(
            !forged2.exists(),
            "the unconditional rm must remove the planted .etime even when the write is skipped (R4-2)"
        );
        assert_eq!(
            crate::docker::read_program_time_ms(&dir2),
            None,
            "a skipped write must leave the capture absent → None → wall-time fallback"
        );
        std::fs::remove_dir_all(&dir2).ok();
    }

    /// Phase 12 (reviewer-added): the RUN wrapper keeps the 8 MiB per-file
    /// cap (16384 × 512-byte blocks) for every language and I/O mode — only
    /// the COMPILE phase may raise the cap (Go's registry spec), and that
    /// happens via `SandboxParams::fsize_limit_bytes`, never via the wrapper.
    #[test]
    fn run_wrapper_keeps_the_8mib_fsize_cap_for_every_language() {
        for io in [IoMode::Stdin, IoMode::Files] {
            let wrapper = run_wrapper(io, "/work/compiled/solution.bin");
            assert!(
                wrapper.contains("ulimit -f 16384"),
                "run wrapper must keep the 8 MiB ulimit -f cap: {wrapper}"
            );
            assert!(
                !wrapper.contains("ulimit -f 131072"),
                "run wrapper must never carry the raised (compile-only) cap: {wrapper}"
            );
        }
    }

    /// The TLE tolerance is documented, small, and far below the default
    /// kill grace (a run can only exit on its own — and be classified by
    /// measurement — inside the grace window).
    #[test]
    fn tle_tolerance_is_small_and_below_the_kill_grace() {
        // Const assertions: these pin the DOCUMENTED contract, not runtime
        // behaviour — a change to the constant must be a deliberate edit.
        const { assert!(TLE_TOLERANCE_MS > 0) };
        const { assert!(TLE_TOLERANCE_MS < 1000) }; // default JUDGE_KILL_GRACE_MS
    }

    // ---- Phase 34: the symlink-safe output read-back (the Phase 9 deferred
    // ---- finding — a sandbox program can leave a symlink in the staging
    // ---- dir whose ABSOLUTE target resolves against the HOST filesystem at
    // ---- read-back time).

    /// `collect_files` SKIPS symlinks — a symlinked file is never read and a
    /// symlinked directory is never recursed into (the host target stays
    /// unread). Regular files collect as before.
    #[test]
    fn collect_files_skips_symlinks() {
        let dir =
            std::env::temp_dir().join(format!("prepass-symlink-test-{}", uuid::Uuid::new_v4()));
        let sub = dir.join("out");
        std::fs::create_dir_all(&sub).unwrap();
        // A regular file (collects).
        std::fs::write(sub.join("real.txt"), b"real output\n").unwrap();
        // A symlink to a file OUTSIDE the staging dir (the "host" target —
        // a SEPARATE temp dir standing in for the host filesystem; the point
        // is it must NEVER be read).
        let host_root = std::env::temp_dir().join(format!("prepass-host-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&host_root).unwrap();
        let host_target = host_root.join("host-secret.txt");
        std::fs::write(&host_target, b"HOST SECRET\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&host_target, sub.join("evil.txt")).unwrap();
        // A symlink to a DIRECTORY outside the staging dir (must not recurse).
        let host_dir = host_root.join("host-dir");
        std::fs::create_dir_all(&host_dir).unwrap();
        std::fs::write(host_dir.join("nested.txt"), b"NESTED HOST SECRET\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&host_dir, sub.join("evil-dir")).unwrap();

        let collected = collect_files(&dir).unwrap();
        let keys: Vec<&String> = collected.keys().collect();
        assert!(
            collected.contains_key("out/real.txt"),
            "the regular file must collect: {keys:?}"
        );
        assert!(
            !collected.contains_key("out/evil.txt"),
            "a symlinked file must never be collected: {keys:?}"
        );
        assert!(
            !collected.values().any(|v| v.starts_with(b"HOST SECRET")),
            "the symlink target's content must never be read"
        );
        assert!(
            !collected
                .values()
                .any(|v| v.starts_with(b"NESTED HOST SECRET")),
            "a symlinked directory must never be recursed into"
        );
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&host_root).ok();
    }

    /// `read_capped` REFUSES symlinks (a Staging error — permanent, never
    /// retried) and reads regular files normally.
    #[test]
    fn read_capped_refuses_symlinks() {
        let dir =
            std::env::temp_dir().join(format!("prepass-symlink-read-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let real = dir.join("stdout.txt");
        std::fs::write(&real, b"hello\n").unwrap();
        assert_eq!(read_capped(&real, 100).unwrap(), b"hello\n");

        #[cfg(unix)]
        {
            let host_root =
                std::env::temp_dir().join(format!("prepass-host2-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&host_root).unwrap();
            let host_target = host_root.join("host-secret.txt");
            std::fs::write(&host_target, b"HOST SECRET\n").unwrap();
            let link = dir.join("linked.txt");
            std::os::unix::fs::symlink(&host_target, &link).unwrap();
            let err = read_capped(&link, 100).unwrap_err();
            assert!(
                matches!(err, JudgeError::Staging(_)),
                "a symlinked capture must fail as Staging: {err:?}"
            );
            // A MISSING file still answers the absent-file Staging error (the
            // lenient reader's empty-string path is unchanged).
            let missing = dir.join("missing.txt");
            assert!(matches!(
                read_capped(&missing, 100),
                Err(JudgeError::Staging(_))
            ));
            std::fs::remove_dir_all(&host_root).ok();
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The capture readers (`.peakmem` / `.etime`) treat a symlinked capture
    /// as ABSENT (None — the documented OOM/timing fallbacks still apply)
    /// instead of following it to the host filesystem.
    #[test]
    fn peak_and_etime_readers_ignore_symlinked_captures() {
        let dir =
            std::env::temp_dir().join(format!("prepass-symlink-capture-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        // A regular .peakmem reads.
        std::fs::write(dir.join(".peakmem"), b"4096\n").unwrap();
        assert_eq!(crate::docker::read_peak_memory_bytes(&dir), Some(4096));

        #[cfg(unix)]
        {
            let host_root =
                std::env::temp_dir().join(format!("prepass-host3-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&host_root).unwrap();
            let host_target = host_root.join("host-value.txt");
            std::fs::write(&host_target, b"999999\n").unwrap();
            // Replace .peakmem with a symlink → the reader must answer None
            // (never read the host target).
            std::fs::remove_file(dir.join(".peakmem")).unwrap();
            std::os::unix::fs::symlink(&host_target, dir.join(".peakmem")).unwrap();
            assert_eq!(
                crate::docker::read_peak_memory_bytes(&dir),
                None,
                "a symlinked .peakmem must be treated as absent"
            );
            // Same for .etime.
            std::os::unix::fs::symlink(&host_target, dir.join(".etime")).unwrap();
            assert_eq!(
                crate::docker::read_program_time_ms(&dir),
                None,
                "a symlinked .etime must be treated as absent"
            );
            std::fs::remove_dir_all(&host_root).ok();
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// M2/R4-3 pin: the capture readers REJECT a planted capture that lacks
    /// OWNER-WRITE (mode 444 — the forgery that survives a dir-locked run's
    /// `rm -f`, because unlink needs `w` on the DIRECTORY and the program
    /// owns its run dir in production): the reader treats it as ABSENT
    /// (None → the documented wall-time/OOM fallbacks, which never favor the
    /// program) instead of trusting the forged value. An owner-writable
    /// capture (0644 — what the wrapper writes under its pinned `umask 022`)
    /// still reads: the mode guard can never reject a legitimate
    /// measurement. (This is the reader-side half of the M2 guarantee — the
    /// wrapper's unconditional `rm -f` is pinned in
    /// `run_wrapper_removes_precreated_captures_before_writing`.)
    #[cfg(unix)]
    #[test]
    fn peak_and_etime_readers_reject_non_owner_writable_captures() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("prepass-mode-guard-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        // 0644 (owner-writable) — a wrapper-written capture: must read.
        std::fs::write(dir.join(".peakmem"), b"4096\n").unwrap();
        std::fs::set_permissions(dir.join(".peakmem"), std::fs::Permissions::from_mode(0o644))
            .unwrap();
        assert_eq!(crate::docker::read_peak_memory_bytes(&dir), Some(4096));
        std::fs::write(dir.join(".etime"), b"1500\n").unwrap();
        std::fs::set_permissions(dir.join(".etime"), std::fs::Permissions::from_mode(0o644))
            .unwrap();
        assert_eq!(crate::docker::read_program_time_ms(&dir), Some(1500));

        // 0444 (NO owner-write) — the R4-3 plant: must be rejected (None),
        // never read. (Rewrite via unlink first — the DIR stays writable for
        // the test; the guard checks the FILE's mode bits, not access.)
        std::fs::remove_file(dir.join(".peakmem")).unwrap();
        std::fs::write(dir.join(".peakmem"), b"2048\n").unwrap();
        std::fs::set_permissions(dir.join(".peakmem"), std::fs::Permissions::from_mode(0o444))
            .unwrap();
        assert_eq!(
            crate::docker::read_peak_memory_bytes(&dir),
            None,
            "a planted 444 .peakmem must be treated as absent (R4-3)"
        );
        std::fs::remove_file(dir.join(".etime")).unwrap();
        std::fs::write(dir.join(".etime"), b"0\n").unwrap();
        std::fs::set_permissions(dir.join(".etime"), std::fs::Permissions::from_mode(0o444))
            .unwrap();
        assert_eq!(
            crate::docker::read_program_time_ms(&dir),
            None,
            "a planted 444 .etime must be treated as absent (R4-3)"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// Phase 34 (review finding 1): the evaluator-prep stdin copy must NEVER
    /// follow a symlinked capture. The program can `unlink` + `symlink` its
    /// own stdout.txt mid-run; by read-back the container is gone, so a raw
    /// read would resolve the target against the WORKER's filesystem view
    /// (including other users' submission sources) and copy it into the
    /// evaluator's staging — where an author-controlled evaluator could
    /// exfiltrate it. The guarded reader refuses the symlink: the decoy's
    /// content is NEVER copied (the lenient skip leaves output.txt absent),
    /// while a regular capture still copies.
    #[test]
    fn evaluator_prep_does_not_follow_symlinked_captures() {
        let dir = std::env::temp_dir().join(format!("prepass-eval-prep-{}", uuid::Uuid::new_v4()));
        let sub_dir = dir.join("sub");
        let submission_out = dir.join("submission");
        std::fs::create_dir_all(&sub_dir).unwrap();
        std::fs::create_dir_all(&submission_out).unwrap();
        // The decoy "host" file — stands in for another user's submission
        // source in the storage volume (the exfiltration target).
        let host_root =
            std::env::temp_dir().join(format!("prepass-host-eval-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&host_root).unwrap();
        let decoy = host_root.join("secret.txt");
        std::fs::write(&decoy, b"OTHER USER'S SECRET\n").unwrap();
        // The symlinked capture (the program's tampering) + a regular capture.
        #[cfg(unix)]
        std::os::unix::fs::symlink(&decoy, sub_dir.join("stdout.txt")).unwrap();
        std::fs::write(sub_dir.join("stderr.txt"), b"some stderr\n").unwrap();

        copy_captures_for_evaluator(&sub_dir, &submission_out).unwrap();

        // The symlinked stdout.txt was refused — output.txt was never written.
        assert!(
            !submission_out.join("output.txt").exists(),
            "a symlinked stdout.txt must not be copied (output.txt must stay absent)"
        );
        // The regular stderr.txt still copies.
        assert_eq!(
            std::fs::read(submission_out.join("stderr.txt")).unwrap(),
            b"some stderr\n",
            "a regular capture must still copy"
        );
        // Belt-and-braces: NO file in the submission dir carries the decoy.
        for entry in std::fs::read_dir(&submission_out).unwrap() {
            let path = entry.unwrap().path();
            let bytes = std::fs::read(&path).unwrap();
            assert!(
                !bytes.starts_with(b"OTHER USER'S SECRET"),
                "the decoy content leaked into {}",
                path.display()
            );
        }
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&host_root).ok();
    }

    // ---- R-phase 1 (C1): the symlink-safe WRITE side — the mirror of the
    // ---- Phase 34 read guards above. Every staging write site is pinned:
    // ---- plant a symlink, assert (a) no write follows the link, (b) the
    // ---- operation fails with a permanent Staging error, (c) the link
    // ---- target is untouched.

    /// R-phase 1: the compiled-artifact walk (compile dir → payload) is
    /// symlink-safe like every other staging read — a symlinked artifact is
    /// skipped, never read through; regular files (incl. nested dirs) collect.
    #[test]
    fn collect_artifacts_skips_symlinks() {
        let dir = pin_dir("artifacts");
        let compiled = dir.join("compiled");
        std::fs::create_dir_all(compiled.join("nested")).unwrap();
        std::fs::write(compiled.join("solution.bin"), b"\x7fELF bin").unwrap();
        std::fs::write(compiled.join("nested/Main.class"), b"\xca\xfe class").unwrap();
        std::fs::write(compiled.join(".compiler_stderr"), b"noise").unwrap();
        let host_root = pin_dir("artifacts-host");
        let host_target = host_root.join("host-file.txt");
        std::fs::write(&host_target, b"HOST SECRET").unwrap();
        std::os::unix::fs::symlink(&host_target, compiled.join("evil.bin")).unwrap();
        std::os::unix::fs::symlink(&host_root, compiled.join("evil-dir")).unwrap();

        let collected = collect_artifacts(&compiled).unwrap();
        let keys: Vec<&String> = collected.keys().collect();
        assert!(collected.contains_key("solution.bin"), "got {keys:?}");
        assert!(
            collected.contains_key("nested/Main.class"),
            "nested artifacts collect: {keys:?}"
        );
        assert!(
            !collected.contains_key("evil.bin"),
            "a symlinked artifact must never be read: {keys:?}"
        );
        assert!(
            !collected.values().any(|v| v.starts_with(b"HOST SECRET")),
            "the symlink target's content must never be read"
        );
        assert!(
            !collected.contains_key(".compiler_stderr"),
            "hidden files stay behind: {keys:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&host_root).ok();
    }

    /// A minimal subtask record for the staging pins (the fields the staging
    /// functions read).
    fn pin_subtask(
        input_text: Option<&str>,
        input_files: Option<Vec<(&str, &[u8])>>,
    ) -> SubtaskRecord {
        SubtaskRecord {
            id: uuid::Uuid::nil(),
            statement_id: uuid::Uuid::nil(),
            position: 0,
            weight: 1.0,
            is_example: false,
            hidden: true,
            io_mode: None,
            input_text: input_text.map(|s| s.to_string()),
            input_files: input_files.map(|files| {
                files
                    .into_iter()
                    .map(|(path, bytes)| crate::models::FileEntry {
                        path: path.to_string(),
                        content_b64: base64::engine::general_purpose::STANDARD.encode(bytes),
                    })
                    .collect()
            }),
            expected_output: None,
            expected_files: None,
            time_target_ms: 1000,
            time_limit_ms: 5000,
            memory_limit_mb: 512,
            comparison: ComparisonType::Exact,
            tolerance: None,
            evaluator_source: None,
            evaluator_args: None,
        }
    }

    /// A fresh temp dir for one pin (Phase 34 test style).
    fn pin_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("prepass-c1-pin-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The run root is worker-private: 0700, NOT world-writable — the
    /// `0777` + no-sticky-bit pattern that enabled C1's rename-aside trick
    /// is gone (the pinned run-root constraint).
    #[test]
    fn staging_guard_run_root_is_worker_private() {
        let dir = pin_dir("root-mode");
        let root = dir.join("prepass-judging-test-a1");
        let guard = StagingGuard::new(root.clone(), root.clone()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::symlink_metadata(guard.root())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(
                mode & 0o777,
                0o700,
                "the run root must be worker-owned 0700, never world-writable: {mode:o}"
            );
        }
        // The per-run dirs are handed out as pairs (worker + host views)...
        let run = guard.run_dirs(3);
        assert_eq!(run.container, root.join("run-3"));
        assert_eq!(run.host, root.join("run-3"));
        assert_eq!(guard.compile_dirs().container, root.join("compile"));
        assert_eq!(guard.eval_dirs(1).container, root.join("eval-1"));
        // ...and the old shared-tree accessors are gone (compile-time pin:
        // this test file no longer references subtask_dir/eval_dir).
        std::fs::remove_dir_all(&dir).ok();
    }

    /// stdin-mode input staging: a symlink planted at `input.txt` (the
    /// pre-R-phase-1 C1 site) is REFUSED — no write follows the link, the
    /// error is a permanent Staging error, the host target is untouched.
    #[test]
    fn stage_inputs_refuses_symlinked_input_txt() {
        let dir = pin_dir("stage-stdin");
        let host_root = pin_dir("stage-stdin-host");
        let host_target = host_root.join("host-file.txt");
        std::fs::write(&host_target, b"HOST SECRET").unwrap();
        std::os::unix::fs::symlink(&host_target, dir.join("input.txt")).unwrap();

        let st = pin_subtask(Some("attacker content"), None);
        let err = stage_inputs(&dir, IoMode::Stdin, &st).unwrap_err();
        assert!(
            matches!(err, JudgeError::Staging(_)),
            "a symlinked input.txt must fail as Staging: {err:?}"
        );
        assert!(
            !err.is_transient(),
            "a staging violation must be PERMANENT (retrying cannot fix tampering)"
        );
        assert_eq!(std::fs::read(&host_target).unwrap(), b"HOST SECRET");
        assert!(
            std::fs::symlink_metadata(dir.join("input.txt"))
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link must survive untouched"
        );
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&host_root).ok();
    }

    /// files-mode input staging: symlinks planted at the `input/` tree
    /// (a symlinked intermediate dir AND a symlinked file inside it) are
    /// REFUSED — nothing is created through either link.
    #[test]
    fn stage_inputs_files_mode_refuses_symlinked_inputs() {
        let dir = pin_dir("stage-files");
        let host_root = pin_dir("stage-files-host");
        std::fs::create_dir_all(&host_root).unwrap();
        // Case 1: the whole `input` dir is a symlink.
        std::os::unix::fs::symlink(&host_root, dir.join("input")).unwrap();
        let st = pin_subtask(None, Some(vec![("in.txt", b"data".as_slice())]));
        let err = stage_inputs(&dir, IoMode::Files, &st).unwrap_err();
        assert!(
            matches!(err, JudgeError::Staging(_)),
            "a symlinked input/ dir must fail as Staging: {err:?}"
        );
        assert!(
            !host_root.join("in.txt").exists(),
            "nothing may be created through the symlinked dir"
        );
        // Case 2: `input/` is real, but the file inside is a symlink.
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let host_target = host_root.join("host-file.txt");
        std::fs::write(&host_target, b"HOST SECRET").unwrap();
        std::fs::create_dir_all(dir.join("input")).unwrap();
        std::os::unix::fs::symlink(&host_target, dir.join("input/in.txt")).unwrap();
        let err = stage_inputs(&dir, IoMode::Files, &st).unwrap_err();
        assert!(
            matches!(err, JudgeError::Staging(_)),
            "a symlinked input file must fail as Staging: {err:?}"
        );
        assert_eq!(std::fs::read(&host_target).unwrap(), b"HOST SECRET");
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&host_root).ok();
    }

    /// The solution-payload handover: a symlink planted at a payload
    /// destination (what a previous run could plant under the OLD layout)
    /// is REFUSED — the link target is untouched.
    #[test]
    fn stage_solution_payload_refuses_symlinked_destinations() {
        let dir = pin_dir("stage-payload");
        let host_root = pin_dir("stage-payload-host");
        let host_target = host_root.join("host-file.txt");
        std::fs::write(&host_target, b"HOST SECRET").unwrap();
        std::os::unix::fs::symlink(&host_target, dir.join("solution.py")).unwrap();

        let payload = vec![("solution.py".to_string(), b"print(1)".to_vec())];
        let err = stage_solution_payload(&dir, &payload).unwrap_err();
        assert!(
            matches!(err, JudgeError::Staging(_)),
            "a symlinked payload destination must fail as Staging: {err:?}"
        );
        assert_eq!(std::fs::read(&host_target).unwrap(), b"HOST SECRET");

        // The happy path still works (regular files + the compiled/ exec bit).
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let payload = vec![
            ("solution.py".to_string(), b"print(1)".to_vec()),
            ("compiled/solution.bin".to_string(), b"\x7fELF".to_vec()),
        ];
        stage_solution_payload(&dir, &payload).unwrap();
        assert_eq!(std::fs::read(dir.join("solution.py")).unwrap(), b"print(1)");
        assert_eq!(
            std::fs::read(dir.join("compiled/solution.bin")).unwrap(),
            b"\x7fELF"
        );
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&host_root).ok();
    }

    /// The evaluator capture copy's WRITE side: a symlink planted at the
    /// copy destination (output.txt in the fresh submission dir) is REFUSED
    /// — the (regular) source capture is never written through the link.
    #[test]
    fn copy_captures_for_evaluator_refuses_symlinked_destinations() {
        let dir = pin_dir("eval-copy");
        let sub_dir = dir.join("sub");
        let submission_out = dir.join("submission");
        std::fs::create_dir_all(&sub_dir).unwrap();
        std::fs::create_dir_all(&submission_out).unwrap();
        std::fs::write(sub_dir.join("stdout.txt"), b"run output\n").unwrap();
        let host_root = pin_dir("eval-copy-host");
        let host_target = host_root.join("host-file.txt");
        std::fs::write(&host_target, b"HOST SECRET").unwrap();
        std::os::unix::fs::symlink(&host_target, submission_out.join("output.txt")).unwrap();

        let err = copy_captures_for_evaluator(&sub_dir, &submission_out).unwrap_err();
        assert!(
            matches!(err, JudgeError::Staging(_)),
            "a symlinked copy destination must fail as Staging: {err:?}"
        );
        assert_eq!(std::fs::read(&host_target).unwrap(), b"HOST SECRET");
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&host_root).ok();
    }

    /// The files-mode evaluator prep: a symlink planted at a copy
    /// destination is REFUSED (the produced-output READ is Phase 34's
    /// guarded walk; this pins the write side).
    #[test]
    fn copy_produced_files_refuses_symlinked_destinations() {
        let dir = pin_dir("eval-files");
        let sub_dir = dir.join("sub");
        let submission_out = dir.join("submission");
        std::fs::create_dir_all(sub_dir.join("output")).unwrap();
        std::fs::create_dir_all(&submission_out).unwrap();
        std::fs::write(sub_dir.join("output/out.txt"), b"produced\n").unwrap();
        let host_root = pin_dir("eval-files-host");
        let host_target = host_root.join("host-file.txt");
        std::fs::write(&host_target, b"HOST SECRET").unwrap();
        std::os::unix::fs::symlink(&host_target, submission_out.join("out.txt")).unwrap();

        let err = copy_produced_files(&sub_dir, &submission_out).unwrap_err();
        assert!(
            matches!(err, JudgeError::Staging(_)),
            "a symlinked copy destination must fail as Staging: {err:?}"
        );
        assert_eq!(std::fs::read(&host_target).unwrap(), b"HOST SECRET");
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&host_root).ok();
    }

    /// The expected-output staging: a symlink planted at a destination is
    /// REFUSED (stdin and files modes).
    #[test]
    fn stage_expected_outputs_refuses_symlinked_destinations() {
        let dir = pin_dir("eval-expected");
        let expected_dir = dir.join("expected");
        std::fs::create_dir_all(&expected_dir).unwrap();
        let host_root = pin_dir("eval-expected-host");
        let host_target = host_root.join("host-file.txt");
        std::fs::write(&host_target, b"HOST SECRET").unwrap();
        std::os::unix::fs::symlink(&host_target, expected_dir.join("output.txt")).unwrap();

        let st = pin_subtask(None, None);
        let mut st = st;
        st.expected_output = Some("expected".to_string());
        let err = stage_expected_outputs(&expected_dir, IoMode::Stdin, &st).unwrap_err();
        assert!(
            matches!(err, JudgeError::Staging(_)),
            "a symlinked expected destination must fail as Staging: {err:?}"
        );
        assert_eq!(std::fs::read(&host_target).unwrap(), b"HOST SECRET");
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&host_root).ok();
    }
}
