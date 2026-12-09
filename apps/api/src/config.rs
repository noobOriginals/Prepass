//! Configuration loaded from environment variables (never hardcoded).
//!
//! See `deploy/.env.example` for the full list and `docs/DEPLOY.md` for the
//! production deployment guide.

use std::env;

/// Environment names that change safety-critical behavior. Anything other
/// than "production" is treated as development (defaults may be insecure).
pub const ENVIRONMENT_PRODUCTION: &str = "production";

/// The development-only JWT secret from `.env.example`. Refused in production.
const KNOWN_DEV_SECRETS: &[&str] = &[
    "dev-only-change-me-please",
    "change-me",
    "change-me-please",
    "secret",
];

#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    pub api_host: String,
    pub api_port: u16,
    pub jwt_secret: String,
    /// Access-token lifetime. Default 86400 (24h) — the old 900s default
    /// caused silent logins expiring mid-session. Sessions are still
    /// revocable: `users.auth_version` invalidates all outstanding tokens
    /// on password change / admin reset (Phase 10).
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
    /// Path to the built SvelteKit SPA to serve at `/` (relative to the working
    /// directory). When unset the API serves JSON only (dev mode — the SvelteKit
    /// dev server is used instead).
    pub static_dir: Option<String>,
    /// Deployment environment. `production` turns on the fail-fast safety
    /// guards (weak secrets, dev-default host, etc.).
    pub environment: String,
    /// Registration throttle: max register attempts per email per window
    /// (Phase 10 — anti spam-account creation; mirrors the login throttle).
    pub register_throttle_max: u32,
    /// Registration throttle window, seconds (default 3600 = 1 hour).
    pub register_throttle_window_secs: i64,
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
            .unwrap_or(86_400);
        let harness_memory_max_mb = env::var("HARNESS_MEMORY_MAX_MB")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2048);
        let redis_queue = env::var("REDIS_QUEUE").unwrap_or_else(|_| "prepass:judge".to_string());
        let storage_dir = env::var("STORAGE_DIR").unwrap_or_else(|_| "./var/sources".to_string());
        // Phase 16: the storage driver. Only "local" is implemented (the
        // S3-compatible driver is planned — docs/DEPLOY.md); any other value
        // is a configuration error and fails fast HERE, at config load —
        // never a silent fallback. The validated value is not stored: the
        // only accepted driver is the only implementation (AppState builds
        // the LocalDriver from STORAGE_DIR); the field returns when a second
        // driver exists.
        let storage_driver = env::var("STORAGE_DRIVER").unwrap_or_else(|_| "local".to_string());
        if let Err(e) = prepass_storage::validate_driver(&storage_driver) {
            panic!("{e}");
        }
        let max_upload_bytes = env::var("MAX_UPLOAD_BYTES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(262_144);
        let static_dir = env::var("STATIC_DIR").ok().filter(|v| !v.trim().is_empty());
        let environment = env::var("ENVIRONMENT")
            .unwrap_or_else(|_| "development".to_string())
            .to_ascii_lowercase();
        let register_throttle_max = env::var("REGISTER_THROTTLE_MAX")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(5);
        // 0 would disable registration entirely and confusingly (every
        // request 429s). Clamp to 1 — registration keeps working at the
        // tightest sensible budget — and say so loudly. Chosen over
        // fail-fast: a throttle knob should degrade, not take the app down.
        let register_throttle_max = if register_throttle_max == 0 {
            tracing::warn!(
                "REGISTER_THROTTLE_MAX=0 would disable registration — clamped to 1 \
                 (set a positive value, or unset for the default of 5)"
            );
            1
        } else {
            register_throttle_max
        };
        let register_throttle_window_secs = env::var("REGISTER_THROTTLE_WINDOW_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(3600);

        let config = Self {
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
            static_dir,
            environment,
            register_throttle_max,
            register_throttle_window_secs,
        };

        if config.is_production() {
            config.validate_production();
        }
        config
    }

    pub fn is_production(&self) -> bool {
        self.environment == ENVIRONMENT_PRODUCTION
    }

    /// Fail fast on safety-critical misconfigurations for production deploys.
    /// Called only when `ENVIRONMENT=production`.
    fn validate_production(&self) {
        let mut problems = Vec::new();

        if self.jwt_secret.len() < 32 || KNOWN_DEV_SECRETS.contains(&self.jwt_secret.as_str()) {
            problems.push(
                "JWT_SECRET is too weak or a known dev default (need >= 32 chars from a CSPRNG, e.g. `openssl rand -base64 48`)",
            );
        }
        // A relative STORAGE_DIR resolves against the working directory of
        // whatever process starts the API — not necessarily the deployment's
        // intended data root. Fail-fast is overkill; warn loudly instead.
        if self.storage_dir.starts_with('.') {
            tracing::warn!(dir = %self.storage_dir, "STORAGE_DIR is relative — use an absolute path or a mounted volume in production");
        }

        if self.static_dir.is_none() {
            tracing::warn!(
                "STATIC_DIR is not set — the API serves JSON only; no frontend will be served"
            );
        }

        if !problems.is_empty() {
            for p in &problems {
                eprintln!("production config error: {p}");
            }
            panic!(
                "production configuration is invalid (see errors above) — do NOT deploy until fixed"
            );
        }
    }
}

fn required(key: &str) -> String {
    env::var(key)
        .unwrap_or_else(|_| panic!("environment variable {key} must be set (see .env.example)"))
}
