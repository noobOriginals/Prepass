//! In-memory login throttle (auth hardening, self-hosted deployments).
//!
//! The API has no proxy-level rate limit in the self-hosted topology, so
//! brute-force protection has to live in the application. This is deliberately
//! simple and honest: a per-email sliding window of attempts. It is not
//! per-IP — real client IPs are often hidden behind a reverse proxy, and
//! trusting `X-Forwarded-For` would invite spoofing.
//!
//! Scope note: the throttle guards credential stuffing / password spraying
//! against a single account. It is not a DoS control (argon2id cost is bounded
//! and small); broader DoS protection remains a reverse-proxy concern
//! (docs/DEPLOY.md). Throttled state is per-process: running several API
//! replicas means each enforces its own window — acceptable for the
//! single-process self-hosted topology this ships for, and the limit is
//! always enforced, never spoofable.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Default: 10 attempts per 15 minutes per email.
pub const DEFAULT_MAX_ATTEMPTS: u32 = 10;
pub const DEFAULT_WINDOW: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
struct ThrottleState {
    // email → timestamps of attempts inside the window.
    attempts: HashMap<String, Vec<Instant>>,
    // When the map was last pruned (to bound memory under heavy spraying).
    last_prune: Option<Instant>,
}

pub struct LoginThrottle {
    max_attempts: u32,
    window: Duration,
    inner: Mutex<ThrottleState>,
}

impl Default for LoginThrottle {
    fn default() -> Self {
        Self::new()
    }
}

impl LoginThrottle {
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_MAX_ATTEMPTS, DEFAULT_WINDOW)
    }

    pub fn with_limits(max_attempts: u32, window: Duration) -> Self {
        Self {
            max_attempts,
            window,
            inner: Mutex::new(ThrottleState::default()),
        }
    }

    /// Returns true when the attempt for `key` is allowed (and records it).
    /// Returns false when the window is exhausted — the caller answers 429.
    /// Attempts are recorded regardless of outcome, so successful logins
    /// cannot be used to reset an attacker's window.
    pub fn check(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());

        // Periodic structural prune: bound the map under heavy spraying so
        // memory does not grow without limit.
        let last_prune = state.last_prune.unwrap_or(now);
        if now.duration_since(last_prune) >= self.window {
            state.attempts.retain(|_, v| {
                v.retain(|t| now.duration_since(*t) < self.window);
                !v.is_empty()
            });
            state.last_prune = Some(now);
        }

        let entry = state.attempts.entry(key.to_string()).or_default();
        entry.retain(|t| now.duration_since(*t) < self.window);
        if entry.len() as u32 >= self.max_attempts {
            return false;
        }
        entry.push(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_up_to_max_then_rejects() {
        let throttle = LoginThrottle::with_limits(2, Duration::from_secs(60));
        assert!(throttle.check("a@example.com"));
        assert!(throttle.check("a@example.com"));
        assert!(!throttle.check("a@example.com"));
    }

    #[test]
    fn window_expires_attempts() {
        let throttle = LoginThrottle::with_limits(1, Duration::from_millis(5));
        assert!(throttle.check("a@example.com"));
        assert!(!throttle.check("a@example.com"));
        std::thread::sleep(Duration::from_millis(10));
        assert!(throttle.check("a@example.com"));
    }

    #[test]
    fn keys_are_independent() {
        let throttle = LoginThrottle::with_limits(1, Duration::from_secs(60));
        assert!(throttle.check("a@example.com"));
        assert!(!throttle.check("a@example.com"));
        assert!(throttle.check("b@example.com"));
    }
}
