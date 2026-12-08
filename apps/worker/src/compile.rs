//! Compilation pipelines for C++ and Java (Python needs no compile).
//!
//! The compiled artifact lives in the per-submission staging dir
//! (`compiled/`); both the compile step and every later run container mount
//! that staging dir, so the artifact is shared safely across subtasks. The
//! compile is harness machinery — it is NOT scored, and uses the harness
//! memory ceiling rather than a subtask's (tight) runtime limit.

use crate::config::WorkerConfig;
use crate::docker::{run_sandbox, SandboxParams};
use crate::models::Language;
use crate::runner::{apply_hardening, build_hardening, check_disk_watchdog};

pub struct CompileOutcome {
    pub ok: bool,
    /// Compiler stderr tail when compilation failed.
    pub compiler_stderr_tail: String,
    pub wall_time_ms: u64,
}

/// Build the compile shell command for the language. Artifacts are written
/// under `/work/compiled/`. `source_file` is the name of the staged source
/// file (e.g. `solution.cpp` or `Main.java` — javac requires the file name
/// to match the public class).
pub fn compile_command(language: Language, source_file: &str) -> String {
    let command = match language {
        Language::Cpp => {
            format!(
                "g++ -O2 -std=c++20 -o /work/compiled/solution.bin /work/{source_file} 2> /work/compiled/.compiler_stderr"
            )
        }
        Language::Java => {
            format!(
                "javac -d /work/compiled /work/{source_file} 2> /work/compiled/.compiler_stderr"
            )
        }
        Language::Python => unreachable!("python is never compiled"),
    };
    // Per-file output cap (SIGXFSZ) — compiler stderr and artifacts are
    // bounded by this so a pathological source cannot fill the host disk.
    format!("set +e\nulimit -f 16384\n{command}")
}

/// Run the compile in its own sandbox and report the outcome. Never runs
/// host-side. The Phase 9 sandbox hardening (runtime, seccomp profile,
/// staging disk watchdog) applies to compiles exactly like to runs.
pub(crate) async fn compile_source(
    config: &WorkerConfig,
    language: Language,
    image: &str,
    staging: &crate::runner::StagingGuard,
    container_name: &str,
    source_file: &str,
    time_limit_ms: u64,
) -> Result<CompileOutcome, crate::runner::JudgeError> {
    let command = compile_command(language, source_file);
    let hardening = build_hardening(config, staging)?;
    let mut params = SandboxParams::new(
        image,
        container_name,
        &command,
        staging.host_root(),
        config.harness_memory_max_mb,
        time_limit_ms,
    );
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

/// Determine the Java main class name for the run command. Prefers the
/// `public class X` declared in the source; falls back to "solution".
pub fn java_main_class(source: &str, fallback: &str) -> String {
    if let Some(name) = find_public_class(source) {
        return name;
    }
    fallback.to_string()
}

fn find_public_class(source: &str) -> Option<String> {
    let mut search_from = 0;
    while search_from < source.len() {
        let pos = source[search_from..].find("public")?;
        let abs = search_from + pos;
        let after = &source[abs..];
        for prefix in [
            "public class ",
            "public final class ",
            "public abstract class ",
            "public final abstract class ",
            "public sealed class ",
            "public final sealed class ",
        ] {
            if let Some(rest) = after.strip_prefix(prefix) {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    return Some(name);
                }
            }
        }
        search_from = abs + "public".len();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_class_parsing_simple() {
        let src = "public class Main {\n  public static void main(String[] a) {}\n}\n";
        assert_eq!(java_main_class(src, "solution"), "Main");
    }

    #[test]
    fn java_class_parsing_with_modifiers() {
        assert_eq!(
            java_main_class("public final class App { }\n", "solution"),
            "App"
        );
        assert_eq!(
            java_main_class("public abstract class Q { }\n", "solution"),
            "Q"
        );
    }

    #[test]
    fn java_class_fallback_when_absent() {
        assert_eq!(java_main_class("class Foo { }\n", "Bar"), "Bar");
    }
}
