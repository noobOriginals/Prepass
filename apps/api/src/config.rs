//! Configuration loaded from environment variables (never hardcoded).
//!
//! See `.env.example` for the full list.

use std::env;

#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    pub api_host: String,
    pub api_port: u16,
    pub jwt_secret: String,
    pub jwt_access_ttl_secs: i64,
    /// Harness-wide memory ceiling in MB. Per-subtask memory limits must stay
    /// at or below this value (docs/PLAN.md §5).
    pub harness_memory_max_mb: i64,
    /// Redis URL the API pushes judging jobs onto (the worker BRPOPs from it).
    /// Required in real environments — without it submissions cannot be judged.
    pub redis_url: String,
    /// Redis list key submissions are pushed onto.
    pub redis_queue: String,
    /// Local disk root for uploaded source files (storage key = relative path).
    pub storage_dir: String,
    /// Maximum accepted upload size in bytes (docs/PLAN.md §7 — single file).
    pub max_upload_bytes: i64,
}

impl Config {
    /// Load configuration from the environment.
    ///
    /// Panics with a pointer to `.env.example` when a required variable is
    /// missing — a missing `DATABASE_URL`, `JWT_SECRET` or `REDIS_URL` is
    /// always a misconfiguration, never something to paper over with a default.
    pub fn from_env() -> Self {
        let database_url = required("DATABASE_URL");
        let jwt_secret = required("JWT_SECRET");
        let redis_url = required("REDIS_URL");

        let api_host = env::var("API_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
        let api_port = env::var("API_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(8080);
        let jwt_access_ttl_secs = env::var("JWT_ACCESS_TTL_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(900);
        let harness_memory_max_mb = env::var("HARNESS_MEMORY_MAX_MB")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2048);
        let redis_queue = env::var("REDIS_QUEUE").unwrap_or_else(|_| "prepass:judge".to_string());
        let storage_dir = env::var("STORAGE_DIR").unwrap_or_else(|_| "./var/sources".to_string());
        let max_upload_bytes = env::var("MAX_UPLOAD_BYTES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(262_144);

        Self {
            database_url,
            api_host,
            api_port,
            jwt_secret,
            jwt_access_ttl_secs,
            harness_memory_max_mb,
            redis_url,
            redis_queue,
            storage_dir,
            max_upload_bytes,
        }
    }
}

fn required(key: &str) -> String {
    env::var(key)
        .unwrap_or_else(|_| panic!("environment variable {key} must be set (see .env.example)"))
}
