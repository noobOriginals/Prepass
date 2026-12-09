//! Application state shared by all handlers: the Postgres pool + config +
//! in-memory throttles.

use std::sync::Arc;

use prepass_storage::LocalDriver;
use sqlx::PgPool;

use crate::auth::throttle::{LoginThrottle, SlidingWindow};
use crate::config::Config;
use crate::rate_limit::ACTION_WINDOW;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<Config>,
    /// Storage driver for uploaded sources (Phase 16) — built from
    /// `config.storage_dir` at construction. Concrete type for now: the
    /// `Storage` trait (`prepass-storage`) is the contract an S3-compatible
    /// driver will implement; when that lands this becomes an enum/boxed
    /// dispatch (the trait is deliberately not `dyn`-compatible yet —
    /// RPITIT with an explicit `Send` bound).
    pub storage: Arc<LocalDriver>,
    /// Per-email login throttle shared across all login requests (see
    /// `auth::throttle`).
    pub login_throttle: Arc<LoginThrottle>,
    /// Per-email registration throttle (Phase 10) — same sliding-window
    /// pattern, tighter budget (default 5/hour, env-overridable).
    pub register_throttle: Arc<SlidingWindow>,
    /// Per-user write-action limiter (Phase 10): in-memory sliding window
    /// keyed `(user_id, action)`; budgets are read from `rate_limit_configs`
    /// per check (see `rate_limit`).
    pub user_action_throttle: Arc<SlidingWindow>,
}

impl AppState {
    pub fn new(pool: PgPool, config: Config) -> Self {
        Self::with_login_throttle(pool, config, LoginThrottle::new())
    }

    /// Build state with an explicit login throttle (tests, alternate limits).
    pub fn with_login_throttle(pool: PgPool, config: Config, throttle: LoginThrottle) -> Self {
        let config = Arc::new(config);
        // Phase 16: the storage driver is built once, from STORAGE_DIR.
        // STORAGE_DRIVER was already validated at config load (only "local"
        // is implemented), so this is always the local driver; a failure
        // here means an unusable STORAGE_DIR (e.g. cwd gone) — fail fast at
        // startup rather than 500ing every upload later.
        let storage = Arc::new(LocalDriver::new(&config.storage_dir).unwrap_or_else(|e| {
            panic!("STORAGE_DIR is unusable: {e} — fix the configuration (docs/DEPLOY.md §4)")
        }));
        Self {
            pool,
            storage,
            register_throttle: Arc::new(SlidingWindow::new(std::time::Duration::from_secs(
                config.register_throttle_window_secs.max(1) as u64,
            ))),
            user_action_throttle: Arc::new(SlidingWindow::new(ACTION_WINDOW)),
            config,
            login_throttle: Arc::new(throttle),
        }
    }
}
