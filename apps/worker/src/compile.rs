//! Compilation pipeline driver (any compiled language — see the registry).
//!
//! WHAT to compile (command, output, per-file cap) is data, not code here:
//! every language's compile step lives in its [`LanguageSpec`]
//! (`crate::languages`). This module only RUNS the compile in a sandbox and
//! reports the outcome.
//!
//! The compiled artifact lives in the per-submission staging dir
//! (`compiled/`); both the compile step and every later run container mount
//! that staging dir, so the artifact is shared safely across subtasks. The
//! compile is harness machinery — it is NOT scored, and uses the harness
//! memory ceiling rather than a subtask's (tight) runtime limit.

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
    let mut params = SandboxParams::new(
        image,
        container_name,
        &command,
        staging.host_root(),
        config.harness_memory_max_mb,
        time_limit_ms,
    );
    // Per-language per-file cap (Go's compiler writes >8 MiB intermediates;
    // every other language keeps the default 8 MiB).
    params.fsize_limit_bytes = compile.fsize_limit_bytes;
    apply_hardening(&mut params, &hardening);
    let outcome = run_sandbox(&config.docker_bin, &params).await?;
    check_disk_watchdog(&outcome, config, "compile")?;
    let compiler_stderr_tail =
        std::fs::read_to_string(staging.root().join("compiled").join(".compiler_stderr"))
            .unwrap_or_default();
    let ok = !outcome.timed_out && !outcome.oom_killed && outcome.exit_code == 0;
    Ok(CompileOutcome {
        ok,
        compiler_stderr_tail,
        wall_time_ms: outcome.wall_time_ms,
    })
}
