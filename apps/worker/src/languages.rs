//! Data-driven language registry (Phase 12).
//!
//! Every language the judge supports is described by ONE [`LanguageSpec`]:
//! its upload extensions, which pinned sandbox image backs it, how its source
//! is staged, its compile step (command template + output binary + per-file
//! size cap) and its run command. `compile.rs`/`runner.rs` no longer carry
//! per-language `match` logic — they render the spec. Adding a language is
//! an enum variant + a spec entry here (plus the API enum/extension map and
//! the frontend selects).
//!
//! The Phase 12 languages (Rust, C, Go) plug in here; Python/C++/Java keep
//! byte-identical commands (pinned by the unit tests below).
//!
//! Sandbox contract (all languages): `/work` is the run's OWN staging dir
//! (writable host bind mount — R-phase 1 per-run isolation, C1); compiled
//! artifacts live under `/work/compiled/` (handed to each run dir by the
//! worker's guarded copy — `runner::prepare_and_compile`); the wrapper's
//! `ulimit -f` and the container `--ulimit fsize` bound per-file writes (see
//! `docker.rs`). The command templates below are UNCHANGED by the R-phase 1
//! layout redesign — they were already `/work`-relative; only what `/work`
//! IS changed (a per-run dir, not the shared run root).

use crate::config::WorkerConfig;
use crate::models::Language;

/// Default per-file size cap for COMPILE containers (bytes) — the Phase 4..11
/// value (8 MiB; `ulimit -f` blocks = bytes / 512 = 16384). Go is the one
/// exception: its compiler writes intermediate package archives larger than
/// 8 MiB (the runtime's `_pkg_.a` alone is ~12 MiB on a hello-world build),
/// so its compile spec carries [`GO_COMPILE_FSIZE_LIMIT_BYTES`]. RUN
/// containers keep the default everywhere — a submission's own output stays
/// capped at 8 MiB (matching `MAX_OUTPUT_FILE_BYTES`).
pub const DEFAULT_COMPILE_FSIZE_LIMIT_BYTES: u64 = 8 * 1024 * 1024;

/// Go compile-phase per-file cap. The largest single file a stdlib-only
/// `go build` writes is ~12 MiB (measured: the runtime package archive, both
/// in `$WORK` and in `GOCACHE`); 64 MiB leaves headroom for programs pulling
/// in more of the stdlib while still bounding a pathological compiler-run
/// (the staging disk watchdog independently caps the whole run dir).
pub const GO_COMPILE_FSIZE_LIMIT_BYTES: u64 = 64 * 1024 * 1024;

/// How a language's source file is named when staged into the run root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceNaming {
    /// `solution.<extension>` — every language except Java.
    FixedExtension,
    /// `<PublicClass>.java` (fallback `solution.java`) — javac requires the
    /// file name to match the public class declared in the source.
    JavaPublicClass,
}

/// The compile step of one language.
#[derive(Debug, Clone, Copy)]
pub struct CompileSpec {
    /// Shell command template executed with cwd `/work`. Placeholders:
    /// `{source}` — the staged source file name; `{binary}` — the output
    /// binary path (`/work/compiled/<output_binary>`). The template is
    /// responsible for redirecting stderr to `/work/compiled/.compiler_stderr`
    /// (the failure detail shown to the author) — every entry does.
    pub command: &'static str,
    /// Per-file size cap (bytes) for the compile container — applied BOTH
    /// in-wrapper (`ulimit -f`, 512-byte blocks) and at the container level
    /// (`--ulimit fsize`, raw bytes). See [`DEFAULT_COMPILE_FSIZE_LIMIT_BYTES`].
    pub fsize_limit_bytes: u64,
    /// Name of the output binary under `/work/compiled/` (None for javac,
    /// which emits `<Class>.class` files instead of one binary).
    pub output_binary: Option<&'static str>,
}

/// One language's full judging pipeline — the single place a language plugs
/// into the worker.
#[derive(Debug, Clone, Copy)]
pub struct LanguageSpec {
    /// The language this spec describes.
    pub id: Language,
    /// Upload extensions accepted for this language; the FIRST is the
    /// canonical one used for staging (`solution.<ext>`) and storage keys.
    /// One entry per language today — mirrors the API's one-extension map
    /// (`apps/api/src/storage.rs::extension_for`); kept a list so a future
    /// alias (e.g. a second C++ extension) does not need a shape change.
    pub extensions: &'static [&'static str],
    /// Resolve the pinned sandbox image for this language. C deliberately
    /// reuses the C++/gcc pin (same toolchain image, `gcc` for C11).
    pub image: fn(&WorkerConfig) -> &str,
    pub source_naming: SourceNaming,
    /// The compile step — None for interpreted languages (Python), which
    /// skip compilation entirely. The compile runs in its OWN staging dir
    /// (`/work` = the compile dir — R-phase 1), so the templates' `/work/...`
    /// paths resolve inside it unchanged.
    pub compile: Option<CompileSpec>,
    /// Run command template, executed with cwd `/work` (the run's OWN
    /// staging dir — R-phase 1). Placeholders: `{class}` — the Java main
    /// class; `{binary}` — `/work/compiled/<output_binary>`.
    pub run: &'static str,
    /// Extra files staged beside the source in the compile dir before
    /// compile (name → content — R-phase 1: the compile dir, not a shared
    /// run root). Go needs a minimal `go.mod` next to the submitted source
    /// so `go build .` has a module; every other language stages none. The
    /// `go` directive is pinned to the pinned image's toolchain (1.25) —
    /// bump both together when the image moves (docs/DEPLOY.md §5).
    pub extra_staged_files: &'static [(&'static str, &'static str)],
}

/// The Go module file staged next to the submitted source: module name +
/// go directive only (no requires — submissions are stdlib-only; the
/// compile runs with `GOPROXY=off` and `--network none`, so anything else
/// could not be fetched anyway).
const GO_MOD: &str = "module prepass-solution\n\ngo 1.25\n";

/// The Go compile environment (inline in the template below):
/// - `CGO_ENABLED=0` — static binary, no C toolchain needed (the alpine
///   image has no gcc; the binary runs fine on musl).
/// - `GOFLAGS=-mod=mod`, `GOPROXY=off` — stdlib-only builds; a stray import
///   fails fast with a clear error instead of attempting (impossible)
///   module fetches under `--network none`.
/// - `GOTOOLCHAIN=local` — never attempt a toolchain download.
/// - `GOCACHE`/`GOPATH`/`HOME`/`TMPDIR` inside `/work` — the rootfs is
///   read-only and the image's defaults (`/root`) are not writable by the
///   untrusted uid; the staging dir is the only writable space (and is
///   bounded by the staging disk watchdog + per-file caps). `TMPDIR` must
///   pre-exist (the template `mkdir -p`s it) — `go build` does not create
///   it.
const GO_COMPILE_COMMAND: &str = "mkdir -p /work/.gotmp && CGO_ENABLED=0 GOFLAGS=-mod=mod \
GOPROXY=off GOTOOLCHAIN=local GOCACHE=/work/.gocache GOPATH=/work/gopath HOME=/work \
TMPDIR=/work/.gotmp go build -o {binary} . 2> /work/compiled/.compiler_stderr";

/// The registry — one spec per language, keyed by the enum.
pub const LANGUAGES: &[LanguageSpec] = &[
    LanguageSpec {
        id: Language::Python,
        extensions: &["py"],
        image: |c| &c.image_python,
        source_naming: SourceNaming::FixedExtension,
        compile: None,
        run: "python3 /work/solution.py",
        extra_staged_files: &[],
    },
    LanguageSpec {
        id: Language::Cpp,
        extensions: &["cpp"],
        image: |c| &c.image_cpp,
        source_naming: SourceNaming::FixedExtension,
        compile: Some(CompileSpec {
            command:
                "g++ -O2 -std=c++20 -o {binary} /work/{source} 2> /work/compiled/.compiler_stderr",
            fsize_limit_bytes: DEFAULT_COMPILE_FSIZE_LIMIT_BYTES,
            output_binary: Some("solution.bin"),
        }),
        run: "{binary}",
        extra_staged_files: &[],
    },
    LanguageSpec {
        id: Language::Java,
        extensions: &["java"],
        image: |c| &c.image_java,
        source_naming: SourceNaming::JavaPublicClass,
        compile: Some(CompileSpec {
            command: "javac -d /work/compiled /work/{source} 2> /work/compiled/.compiler_stderr",
            fsize_limit_bytes: DEFAULT_COMPILE_FSIZE_LIMIT_BYTES,
            output_binary: None,
        }),
        run: "java -cp /work/compiled {class}",
        extra_staged_files: &[],
    },
    LanguageSpec {
        id: Language::Rust,
        extensions: &["rs"],
        image: |c| &c.image_rust,
        source_naming: SourceNaming::FixedExtension,
        // Single file, stdlib-only, no Cargo: `rustc -O` is the stable
        // shorthand for `-C opt-level=2` (verified on the pinned image,
        // rustc 1.100.1). rustc needs no writable HOME and no registry.
        compile: Some(CompileSpec {
            command: "rustc -O /work/{source} -o {binary} 2> /work/compiled/.compiler_stderr",
            fsize_limit_bytes: DEFAULT_COMPILE_FSIZE_LIMIT_BYTES,
            output_binary: Some("solution.bin"),
        }),
        run: "{binary}",
        extra_staged_files: &[],
    },
    LanguageSpec {
        id: Language::C,
        extensions: &["c"],
        // C reuses the pinned gcc image (same digest as C++ — Phase 12).
        image: |c| &c.image_cpp,
        source_naming: SourceNaming::FixedExtension,
        compile: Some(CompileSpec {
            command:
                "gcc -O2 -std=c11 /work/{source} -o {binary} 2> /work/compiled/.compiler_stderr",
            fsize_limit_bytes: DEFAULT_COMPILE_FSIZE_LIMIT_BYTES,
            output_binary: Some("solution.bin"),
        }),
        run: "{binary}",
        extra_staged_files: &[],
    },
    LanguageSpec {
        id: Language::Go,
        extensions: &["go"],
        image: |c| &c.image_go,
        source_naming: SourceNaming::FixedExtension,
        compile: Some(CompileSpec {
            command: GO_COMPILE_COMMAND,
            fsize_limit_bytes: GO_COMPILE_FSIZE_LIMIT_BYTES,
            output_binary: Some("solution.bin"),
        }),
        run: "{binary}",
        extra_staged_files: &[("go.mod", GO_MOD)],
    },
];

/// The spec for a language. Every enum variant has a spec (pinned by the
/// unit tests) — the `unreachable` is a compile-time-exhaustiveness backstop
/// only reachable if a variant is added without one.
pub fn spec_for(language: Language) -> &'static LanguageSpec {
    LANGUAGES
        .iter()
        .find(|spec| spec.id == language)
        .unwrap_or_else(|| unreachable!("no language spec registered for {language}"))
}

/// Render a placeholder-bearing command template: `{source}` → the staged
/// source file name, `{binary}` → the compile output path.
fn render(template: &str, source_file: Option<&str>, binary: Option<&str>) -> String {
    let mut out = template.to_string();
    if let Some(source) = source_file {
        out = out.replace("{source}", source);
    }
    if let Some(binary) = binary {
        out = out.replace("{binary}", binary);
    }
    out
}

/// Build the compile shell command for the language. Artifacts are written
/// under `/work/compiled/`. `source_file` is the name of the staged source
/// file (e.g. `solution.cpp` or `Main.java` — javac requires the file name
/// to match the public class).
///
/// Per-file output cap (SIGXFSZ) — compiler stderr and artifacts are bounded
/// by this so a pathological source cannot fill the host disk (the cap is
/// per-spec: Go's compiler needs more than the default 8 MiB).
pub fn compile_command(spec: &LanguageSpec, source_file: &str) -> String {
    let compile = spec
        .compile
        .as_ref()
        .expect("compile_command called for an interpreted language");
    let binary = compile
        .output_binary
        .map(|name| format!("/work/compiled/{name}"));
    let command = render(compile.command, Some(source_file), binary.as_deref());
    let blocks = compile.fsize_limit_bytes / 512;
    format!("set +e\nulimit -f {blocks}\n{command}")
}

/// The run (launch) command for the language. `java_class` is the prepared
/// Java main class (None for other languages, or when Java cannot be
/// launched standalone — the template's `{class}` then falls back to
/// "solution", exactly like the pre-Phase-12 runner).
pub fn launch_command(spec: &LanguageSpec, java_class: Option<&str>) -> String {
    let binary = spec
        .compile
        .as_ref()
        .and_then(|c| c.output_binary)
        .map(|name| format!("/work/compiled/{name}"));
    render(spec.run, None, binary.as_deref()).replace("{class}", java_class.unwrap_or("solution"))
}

/// The staged source file name for a solution's source text. Most languages
/// stage as `solution.<ext>`; Java stages as `<PublicClass>.java`.
pub fn stage_source_name(spec: &LanguageSpec, source: &str) -> String {
    match spec.source_naming {
        SourceNaming::FixedExtension => format!("solution.{}", spec.extensions[0]),
        SourceNaming::JavaPublicClass => {
            format!("{}.java", java_main_class(source, "solution"))
        }
    }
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

    /// Every enum variant has exactly one spec, and extensions are unique
    /// across languages (a duplicate would make uploads ambiguous).
    #[test]
    fn registry_covers_every_language_with_unique_extensions() {
        for language in [
            Language::Python,
            Language::Cpp,
            Language::Java,
            Language::Rust,
            Language::C,
            Language::Go,
        ] {
            let spec = spec_for(language);
            assert_eq!(spec.id, language);
            assert!(!spec.extensions.is_empty());
        }
        let mut exts: Vec<&str> = Vec::new();
        for spec in LANGUAGES {
            for e in spec.extensions {
                assert!(
                    !exts.contains(e),
                    "extension {e} is registered by more than one language"
                );
                exts.push(e);
            }
        }
        assert_eq!(exts.len(), LANGUAGES.len(), "one extension per language");
    }

    /// Phase 12 (reviewer-added): pin the EXACT extension list per language —
    /// these mirror the API's upload map (`apps/api/src/storage.rs::
    /// extension_for`); drift on either side would desync upload validation
    /// from source staging, so the values are pinned here too.
    #[test]
    fn extensions_match_the_api_upload_map_exactly() {
        let expected: &[(Language, &str)] = &[
            (Language::Python, "py"),
            (Language::Cpp, "cpp"),
            (Language::Java, "java"),
            (Language::Rust, "rs"),
            (Language::C, "c"),
            (Language::Go, "go"),
        ];
        for (language, ext) in expected {
            let spec = spec_for(*language);
            assert_eq!(
                spec.extensions.len(),
                1,
                "{language}: exactly one extension (staging + API map parity)"
            );
            assert_eq!(
                spec.extensions[0], *ext,
                "{language} must stage as solution.{ext} (API map parity)"
            );
        }
    }

    /// Behavior-identical pins: the rendered compile commands for the
    /// pre-Phase-12 languages must match the Phase 4..11 strings byte for
    /// byte (the Phase 4 contract, including the ulimit wrapping).
    #[test]
    fn compile_commands_are_byte_identical_for_legacy_languages() {
        assert_eq!(
            compile_command(spec_for(Language::Cpp), "solution.cpp"),
            "set +e\nulimit -f 16384\n\
g++ -O2 -std=c++20 -o /work/compiled/solution.bin /work/solution.cpp \
2> /work/compiled/.compiler_stderr"
        );
        assert_eq!(
            compile_command(spec_for(Language::Java), "Main.java"),
            "set +e\nulimit -f 16384\n\
javac -d /work/compiled /work/Main.java 2> /work/compiled/.compiler_stderr"
        );
    }

    /// The new languages render the documented commands (Rust `-O` single
    /// file, C `gcc -O2 -std=c11`, Go staged-module build with the offline
    /// toolchain environment and the writable-dir overrides).
    #[test]
    fn compile_commands_for_phase12_languages() {
        let rust = compile_command(spec_for(Language::Rust), "solution.rs");
        assert!(rust.contains("rustc -O /work/solution.rs -o /work/compiled/solution.bin"));
        assert!(rust.contains("ulimit -f 16384"));

        let c = compile_command(spec_for(Language::C), "solution.c");
        assert!(c.contains("gcc -O2 -std=c11 /work/solution.c -o /work/compiled/solution.bin"));
        assert!(c.contains("ulimit -f 16384"));

        let go = compile_command(spec_for(Language::Go), "solution.go");
        assert!(go.contains("go build -o /work/compiled/solution.bin ."));
        // Offline + stdlib-only + writable-dir toolchain environment.
        for needle in [
            "GOPROXY=off",
            "GOFLAGS=-mod=mod",
            "GOTOOLCHAIN=local",
            "CGO_ENABLED=0",
            "GOCACHE=/work/.gocache",
            "GOPATH=/work/gopath",
            "HOME=/work",
            "TMPDIR=/work/.gotmp",
        ] {
            assert!(go.contains(needle), "go compile must set {needle}: {go}");
        }
        // Go's compiler writes >8 MiB intermediates — the cap must be higher
        // than the default, in BOTH ulimit units (blocks = bytes/512).
        assert!(go.contains(&format!("ulimit -f {}", GO_COMPILE_FSIZE_LIMIT_BYTES / 512)));
    }

    /// Behavior-identical pins for the launch commands (Phase 4 contract).
    #[test]
    fn launch_commands_match_legacy_behavior() {
        assert_eq!(
            launch_command(spec_for(Language::Python), None),
            "python3 /work/solution.py"
        );
        assert_eq!(
            launch_command(spec_for(Language::Cpp), None),
            "/work/compiled/solution.bin"
        );
        assert_eq!(
            launch_command(spec_for(Language::Java), Some("Main")),
            "java -cp /work/compiled Main"
        );
        // The fallback class keeps the pre-Phase-12 runner's behavior.
        assert_eq!(
            launch_command(spec_for(Language::Java), None),
            "java -cp /work/compiled solution"
        );
        // New compiled languages run their binary.
        for language in [Language::Rust, Language::C, Language::Go] {
            assert_eq!(
                launch_command(spec_for(language), None),
                "/work/compiled/solution.bin"
            );
        }
    }

    /// Source staging names: `solution.<ext>` for fixed-extension languages,
    /// `<PublicClass>.java` for Java.
    #[test]
    fn stage_source_names() {
        assert_eq!(
            stage_source_name(spec_for(Language::Python), "print(1)"),
            "solution.py"
        );
        assert_eq!(
            stage_source_name(spec_for(Language::Rust), "fn main() {}"),
            "solution.rs"
        );
        assert_eq!(
            stage_source_name(spec_for(Language::C), "int main(){}"),
            "solution.c"
        );
        assert_eq!(
            stage_source_name(spec_for(Language::Go), "package main"),
            "solution.go"
        );
        assert_eq!(
            stage_source_name(
                spec_for(Language::Java),
                "public class Main { public static void main(String[] a) {} }"
            ),
            "Main.java"
        );
        assert_eq!(
            stage_source_name(spec_for(Language::Java), "class Foo {}"),
            "solution.java"
        );
    }

    /// Go stages a minimal go.mod (module + go directive) next to the source.
    #[test]
    fn go_stages_a_minimal_go_mod() {
        let extras = spec_for(Language::Go).extra_staged_files;
        assert_eq!(extras.len(), 1);
        assert_eq!(extras[0].0, "go.mod");
        assert!(extras[0].1.contains("module "));
        assert!(extras[0].1.contains("go 1.25"));
        // No language other than Go stages extra files.
        for spec in LANGUAGES {
            if spec.id != Language::Go {
                assert!(spec.extra_staged_files.is_empty());
            }
        }
    }

    /// Java class parsing (moved verbatim from compile.rs in the Phase 12
    /// registry refactor).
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
