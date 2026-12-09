//! Configuration loaded from environment variables. Values are never
//! hardcoded — see `.env.example` for the full list.

use std::env;

#[derive(Debug, Clone)]
pub struct WorkerConfig {
    pub database_url: String,
    pub redis_url: String,
    /// Redis list key submissions are pushed onto by the API.
    pub redis_queue: String,
    /// Harness-wide memory ceiling (mb). Subtask limits must stay below this.
    pub harness_memory_max_mb: i64,
    /// Local disk root for uploaded source files (storage key = relative path).
    pub storage_dir: String,
    /// Wall-clock budget for a source compilation pass (compiles are not
    /// scored, but they must not hang).
    pub compile_time_limit_ms: u64,
    /// Pinned sandbox images (docs/PLAN.md §5). Override in environments
    /// with different registries only.
    pub image_python: String,
    pub image_cpp: String,
    pub image_java: String,
    /// Phase 12: Rust pipeline image (`rust:1-alpine`). C deliberately has
    /// no image of its own — it reuses `image_cpp` (the pinned gcc image).
    pub image_rust: String,
    /// Phase 12: Go pipeline image (`golang:*-alpine`).
    pub image_go: String,
    /// Path to the docker CLI used to spawn sandbox containers.
    pub docker_bin: String,
    /// Worker-side staging root (container view). Staged files are written
    /// under here; the sandbox bind-mounts it at `/work`.
    pub staging_dir: String,
    /// Host-side staging root — the `-v` argument source. When unset the
    /// container path is used (host-run worker, dev default).
    pub staging_host_dir: Option<String>,
    /// Named docker volume holding the host-side staging dir. When set (and
    /// no explicit `staging_host_dir`), the host mountpoint is resolved via
    /// `docker volume inspect`. Used by the production compose profile.
    pub staging_volume: Option<String>,
    /// File the worker writes its liveness heartbeat into (epoch seconds).
    /// The compose healthcheck reads this — see deploy/docker-compose.yml.
    pub heartbeat_file: String,
    /// Subtask time budget for the *evaluator* run, in ms. Kept separate
    /// from the submission time limit so a slow evaluator cannot be
    /// mistaken for a slow solution.
    pub evaluator_time_limit_ms: u64,
    /// Phase 23: time budget for the test-GENERATOR pipeline runs, in ms —
    /// the per-seed generator run AND the expected-output reference-solution
    /// runs (and the stress re-judge). Kept separate from the evaluator
    /// budget with the same rationale: a slow generator run must not be
    /// confused with a slow evaluator, and the author tooling gets its own
    /// tunable knob (`JUDGE_GENERATOR_TIME_LIMIT_MS`). Generous by design —
    /// an expected output that times out is not an expected output.
    pub generator_time_limit_ms: u64,
    /// OCI runtime for sandbox containers (`SANDBOX_RUNTIME=runc|runsc`,
    /// default `runc`). Validated at load; the worker probes the daemon at
    /// startup (`runtime::probe`) and fails fast when it is missing — never
    /// a silent fallback. See docs/SECURITY.md.
    pub sandbox_runtime: String,
    /// Staging disk watchdog cap in MB (`SANDBOX_DISK_MAX_MB`, default 256).
    /// While a run is in flight the worker polls the per-run staging dir;
    /// on exceed it kills the container and fails the run. `0` disables the
    /// watchdog (not recommended — see docs/SECURITY.md).
    pub disk_max_mb: u64,
    /// Phase 11: bounded number of jobs processed concurrently
    /// (`WORKER_CONCURRENCY`, default 1 — sequential, the Phase 4..10
    /// behavior). Jobs are fully isolated (per-submission staging dirs);
    /// horizontal scaling beyond one worker per host is documented in
    /// docs/DEPLOY.md. Values < 1 are clamped to 1.
    pub worker_concurrency: usize,
    /// Phase 11: maximum processing attempts per job (`JUDGE_MAX_ATTEMPTS`,
    /// default 3). A job whose attempt reaches this and still fails with a
    /// TRANSIENT error is failed with a reason naming the attempts; the
    /// startup recovery uses the same bound for processing-list entries.
    /// Values < 1 are clamped to 1.
    pub judge_max_attempts: u32,
    /// Phase 11: hard-kill grace past the subtask time limit
    /// (`JUDGE_KILL_GRACE_MS`, default 1000). The worker kills the container
    /// at `time_limit_ms + JUDGE_KILL_GRACE_MS` — the host-side deadline is
    /// the hard backstop, while TLE classification is based on the measured
    /// in-container program time (see runner.rs).
    pub kill_grace_ms: u64,
}

fn required(key: &str) -> String {
    env::var(key)
        .unwrap_or_else(|_| panic!("environment variable {key} must be set (see .env.example)"))
}

/// Parse an optional u64 env var, falling back to `default` — and warning
/// when the var is SET but unparseable (a typo must not be silent).
fn env_u64(key: &str, default: u64) -> u64 {
    match env::var(key) {
        Ok(v) => v.trim().parse().unwrap_or_else(|_| {
            tracing::warn!(key, value = %v, default, "invalid env value — using default");
            default
        }),
        Err(_) => default,
    }
}

fn env_u32(key: &str, default: u32) -> u32 {
    env_u64(key, default as u64) as u32
}

fn env_usize(key: &str, default: usize) -> usize {
    env_u64(key, default as u64) as usize
}

impl WorkerConfig {
    pub fn from_env() -> Self {
        let database_url = required("DATABASE_URL");
        let redis_url = required("REDIS_URL");
        let staging_dir = env::var("STAGING_DIR").unwrap_or_else(|_| "./var/staging".to_string());
        let staging_host_dir = env::var("STAGING_HOST_DIR")
            .ok()
            .filter(|v| !v.trim().is_empty());
        let staging_volume = env::var("STAGING_VOLUME")
            .ok()
            .filter(|v| !v.trim().is_empty());
        let heartbeat_file = env::var("WORKER_HEARTBEAT_FILE")
            .unwrap_or_else(|_| "/tmp/prepass-worker-heartbeat".to_string());
        tracing::info!(
            staging_dir = %staging_dir,
            staging_host_dir = ?staging_host_dir,
            staging_volume = ?staging_volume,
            "staging layout"
        );
        let redis_queue = env::var("REDIS_QUEUE").unwrap_or_else(|_| "prepass:judge".to_string());
        let harness_memory_max_mb = env::var("HARNESS_MEMORY_MAX_MB")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2048);
        let storage_dir = env::var("STORAGE_DIR").unwrap_or_else(|_| "./var/sources".to_string());
        // Phase 16: the storage driver. Only "local" is implemented (the
        // S3-compatible driver is planned — docs/DEPLOY.md); any other value
        // fails fast HERE, at config load — never a silent fallback. The
        // worker reads sources through the shared prepass-storage key
        // contract (db::resolve_source_path); the validated value is not
        // stored — the only accepted driver is the only implementation.
        let storage_driver = env::var("STORAGE_DRIVER").unwrap_or_else(|_| "local".to_string());
        if let Err(e) = prepass_storage::validate_driver(&storage_driver) {
            panic!("{e}");
        }
        let compile_time_limit_ms = env::var("JUDGE_COMPILE_TIME_LIMIT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(30_000);
        // Defaults are digest-pinned (not floating tags) — see docs/DEPLOY.md §5.
        let image_python = env::var("SANDBOX_IMAGE_PYTHON").unwrap_or_else(|_| {
            "python:3.12-alpine@sha256:c5ba3deef00c7758561a0f03c26f44f10589263d40e732b8748e0d1f38f6dd89"
                .to_string()
        });
        let image_cpp = env::var("SANDBOX_IMAGE_CPP").unwrap_or_else(|_| {
            "gcc:14@sha256:23d8491750e365f14d8c923822163e5d2df7668df379d848ce4838adb621f65b"
                .to_string()
        });
        let image_java = env::var("SANDBOX_IMAGE_JAVA").unwrap_or_else(|_| {
            "eclipse-temurin:21-jdk-alpine@sha256:c07bb82e004a166b5d3d63b84ad70e2e822f228505e2e0c0b8dfdc2890d22f13"
                .to_string()
        });
        // Phase 12: Rust + Go pins (index digests — multi-arch; C reuses the
        // gcc pin above). Bump procedure: docs/DEPLOY.md §5.
        let image_rust = env::var("SANDBOX_IMAGE_RUST").unwrap_or_else(|_| {
            "rust:1-alpine@sha256:18f976945a72e7862f00f6aa3b3c96e4abb0db4316dbb098498b0eb1b936c915"
                .to_string()
        });
        let image_go = env::var("SANDBOX_IMAGE_GO").unwrap_or_else(|_| {
            "golang:1.25-alpine@sha256:1ae0735f00daffa3aaf1363a5184c0d2dc55c78e3db4ec70241cdac97bf84b59"
                .to_string()
        });
        let docker_bin = env::var("DOCKER_BIN").unwrap_or_else(|_| "docker".to_string());
        let evaluator_time_limit_ms = env::var("JUDGE_EVALUATOR_TIME_LIMIT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(10_000);
        let generator_time_limit_ms = env::var("JUDGE_GENERATOR_TIME_LIMIT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(10_000);
        // Phase 9: the runtime is security-relevant — an invalid value must
        // fail loudly here rather than be silently normalized to runc.
        let sandbox_runtime = crate::runtime::validate(
            &env::var("SANDBOX_RUNTIME").unwrap_or_else(|_| "runc".to_string()),
        )
        .unwrap_or_else(|e| panic!("{e} (see .env.example)"))
        .to_string();
        let disk_max_mb = env::var("SANDBOX_DISK_MAX_MB")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(256);
        // Phase 11: queue retries, concurrency and the kill deadline.
        let worker_concurrency = env_usize("WORKER_CONCURRENCY", 1).max(1);
        let judge_max_attempts = env_u32("JUDGE_MAX_ATTEMPTS", 3).max(1);
        let kill_grace_ms = env_u64("JUDGE_KILL_GRACE_MS", 1000);

        Self {
            database_url,
            redis_url,
            redis_queue,
            harness_memory_max_mb,
            storage_dir,
            staging_dir,
            staging_host_dir,
            staging_volume,
            compile_time_limit_ms,
            image_python,
            image_cpp,
            image_java,
            image_rust,
            image_go,
            docker_bin,
            evaluator_time_limit_ms,
            generator_time_limit_ms,
            heartbeat_file,
            sandbox_runtime,
            disk_max_mb,
            worker_concurrency,
            judge_max_attempts,
            kill_grace_ms,
        }
    }

    /// Pinned sandbox image for a language — resolved through the language
    /// registry (`crate::languages`), the single place the image mapping
    /// lives (C deliberately reuses the C++/gcc pin; Phase 12).
    pub fn image_for(&self, language: super::models::Language) -> &str {
        let spec = super::languages::spec_for(language);
        (spec.image)(self)
    }
}
