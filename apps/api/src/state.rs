//! Application state shared by all handlers: the Postgres pool + config.

use std::sync::Arc;

use sqlx::PgPool;

use crate::auth::throttle::LoginThrottle;
use crate::config::Config;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<Config>,
    /// Per-email login throttle shared across all login requests (see
    /// `auth::throttle`).
    pub login_throttle: Arc<LoginThrottle>,
}

impl AppState {
    pub fn new(pool: PgPool, config: Config) -> Self {
        Self::with_login_throttle(pool, config, LoginThrottle::new())
    }

    /// Build state with an explicit login throttle (tests, alternate limits).
    pub fn with_login_throttle(pool: PgPool, config: Config, throttle: LoginThrottle) -> Self {
        Self {
            pool,
            config: Arc::new(config),
            login_throttle: Arc::new(throttle),
        }
    }
}
