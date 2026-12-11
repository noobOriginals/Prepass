//! Compilation pipeline driver (any compiled language — see the registry).
//!
//! WHAT to compile (command, output, per-file cap) is data, not code here:
//! every language's compile step lives in its [`LanguageSpec`]
//! (`crate::languages`). This module only RUNS the compile in a sandbox and
//! reports the outcome.
//!
//! R-phase 1 (finding C1): the compile runs in its OWN staging dir
//! (`StagingGuard::compile_dirs` — mounted at `/work` for the compile
//! container alone). The compiled artifacts are NOT shared through the
//! mount anymore: `runner::prepare_and_compile` collects them into the
//! solution payload through the guarded walk and hands them to every run
//! dir through guarded writes — every byte crossing between staging areas
//! crosses a guard. The compile is harness machinery — it is NOT scored,
//! and uses the harness memory ceiling rather than a subtask's (tight)
//! runtime limit.

use crate::config::WorkerConfig;
use crate::docker::{run_sandbox, SandboxParams};
use crate::languages::{self, LanguageSpec};
use crate::runner::{apply_hardening, build_hardening, check_disk_watchdog};

pub struct CompileOutcome {
    pub ok: bool,
    /// Compiler stderr tail when compilation failed.
    pub compiler_stderr_tail: String,
    pub wall_time_ms: u64,
}

/// Run the compile in its own sandbox and report the outcome. Never runs
/// host-side. The Phase 9 sandbox hardening (runtime, seccomp profile,
/// staging disk watchdog) applies to compiles exactly like to runs.
///
/// `source_file` is the name of the staged source file (e.g. `solution.cpp`
/// or `Main.java` — javac requires the file name to match the public class).
pub(crate) async fn compile_source(
    config: &WorkerConfig,
    spec: &LanguageSpec,
    image: &str,
    staging: &crate::runner::StagingGuard,
    container_name: &str,
    source_file: &str,
    time_limit_ms: u64,
) -> Result<CompileOutcome, crate::runner::JudgeError> {
    let compile = spec
        .compile
        .as_ref()
        .expect("compile_source called for an interpreted language");
    let command = languages::compile_command(spec, source_file);
    let hardening = build_hardening(config, staging)?;
    // R-phase 1: the compile's OWN staging dir (mounted at /work for this
    // container alone); the disk watchdog watches exactly it.
    let dirs = staging.compile_dirs();
    let mut params = SandboxParams {
        capture_dir: &dirs.container,
        ..SandboxParams::new(
            image,
            container_name,
            &command,
            &dirs.host,
            config.harness_memory_max_mb,
            time_limit_ms,
        )
    };
    // Per-language per-file cap (Go's compiler writes >8 MiB intermediates;
    // every other language keeps the default 8 MiB).
    params.fsize_limit_bytes = compile.fsize_limit_bytes;
    apply_hardening(&mut params, &hardening, &dirs.container);
    let outcome = run_sandbox(&config.docker_bin, &params).await?;
    check_disk_watchdog(&outcome, config, "compile")?;
    // Phase 34 (review finding 3, defense-in-depth): never follow symlinks —
    // the capture dir is a HOST path, and a symlinked capture would resolve
    // against the worker's filesystem view. NOT exploitable in the current
    // pipeline (no code execution in the compile phase — Python compile:None,
    // Rust rustc -O has no build.rs, C is single-file gcc, Java is
    // single-file javac with no annotation processor, Go go build runs
    // GOPROXY=off so cgo/gcc is unreachable), but guarded for consistency +
    // in case a future phase adds a compiling-eval step. A symlink is treated
    // as absent (the empty tail), matching the read's lenient semantics.
    let compiler_stderr_path = dirs.container.join("compiled").join(".compiler_stderr");
    let compiler_stderr_tail = match std::fs::symlink_metadata(&compiler_stderr_path) {
        Ok(meta) if meta.file_type().is_symlink() => String::new(),
        _ => std::fs::read_to_string(&compiler_stderr_path).unwrap_or_default(),
    };
    let ok = !outcome.timed_out && !outcome.oom_killed && outcome.exit_code == 0;
    Ok(CompileOutcome {
        ok,
        compiler_stderr_tail,
        wall_time_ms: outcome.wall_time_ms,
    })
}
