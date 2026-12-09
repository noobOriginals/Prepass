//! Application state shared by all handlers: the Postgres pool + config +
//! in-memory throttles.

use std::sync::Arc;

use sqlx::PgPool;

use crate::auth::throttle::{LoginThrottle, SlidingWindow};
use crate::config::Config;
use crate::rate_limit::ACTION_WINDOW;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<Config>,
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
        Self {
            pool,
            register_throttle: Arc::new(SlidingWindow::new(std::time::Duration::from_secs(
                config.register_throttle_window_secs.max(1) as u64,
            ))),
            user_action_throttle: Arc::new(SlidingWindow::new(ACTION_WINDOW)),
            config,
            login_throttle: Arc::new(throttle),
        }
    }
}
