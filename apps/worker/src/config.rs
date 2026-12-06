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
    /// Path to the docker CLI used to spawn sandbox containers.
    pub docker_bin: String,
    /// Subtask time budget for the *evaluator* run, in ms. Kept separate
    /// from the submission time limit so a slow evaluator cannot be
    /// mistaken for a slow solution.
    pub evaluator_time_limit_ms: u64,
}

fn required(key: &str) -> String {
    env::var(key)
        .unwrap_or_else(|_| panic!("environment variable {key} must be set (see .env.example)"))
}

impl WorkerConfig {
    pub fn from_env() -> Self {
        let database_url = required("DATABASE_URL");
        let redis_url = required("REDIS_URL");
        let redis_queue = env::var("REDIS_QUEUE").unwrap_or_else(|_| "prepass:judge".to_string());
        let harness_memory_max_mb = env::var("HARNESS_MEMORY_MAX_MB")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2048);
        let storage_dir = env::var("STORAGE_DIR").unwrap_or_else(|_| "./var/sources".to_string());
        let compile_time_limit_ms = env::var("JUDGE_COMPILE_TIME_LIMIT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(30_000);
        let image_python =
            env::var("SANDBOX_IMAGE_PYTHON").unwrap_or_else(|_| "python:3.12-alpine".to_string());
        let image_cpp = env::var("SANDBOX_IMAGE_CPP").unwrap_or_else(|_| "gcc:14".to_string());
        let image_java = env::var("SANDBOX_IMAGE_JAVA")
            .unwrap_or_else(|_| "eclipse-temurin:21-jdk-alpine".to_string());
        let docker_bin = env::var("DOCKER_BIN").unwrap_or_else(|_| "docker".to_string());
        let evaluator_time_limit_ms = env::var("JUDGE_EVALUATOR_TIME_LIMIT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(10_000);

        Self {
            database_url,
            redis_url,
            redis_queue,
            harness_memory_max_mb,
            storage_dir,
            compile_time_limit_ms,
            image_python,
            image_cpp,
            image_java,
            docker_bin,
            evaluator_time_limit_ms,
        }
    }

    /// Pinned sandbox image for a language.
    pub fn image_for(&self, language: super::models::Language) -> &str {
        match language {
            super::models::Language::Python => &self.image_python,
            super::models::Language::Cpp => &self.image_cpp,
            super::models::Language::Java => &self.image_java,
        }
    }
}
