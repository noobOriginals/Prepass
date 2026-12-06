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
}

impl Config {
    /// Load configuration from the environment.
    ///
    /// Panics with a pointer to `.env.example` when a required variable is
    /// missing — a missing `DATABASE_URL` or `JWT_SECRET` is always a
    /// misconfiguration, never something to paper over with a default.
    pub fn from_env() -> Self {
        let database_url = required("DATABASE_URL");
        let jwt_secret = required("JWT_SECRET");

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

        Self {
            database_url,
            api_host,
            api_port,
            jwt_secret,
            jwt_access_ttl_secs,
            harness_memory_max_mb,
        }
    }
}

fn required(key: &str) -> String {
    env::var(key)
        .unwrap_or_else(|_| panic!("environment variable {key} must be set (see .env.example)"))
}
