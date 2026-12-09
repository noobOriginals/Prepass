//! In-memory sliding-window throttles (auth hardening + abuse controls).
//!
//! The API has no proxy-level rate limit in the self-hosted topology, so
//! brute-force and abuse protection has to live in the application. This is
//! deliberately simple and honest: sliding windows of attempts. They are not
//! per-IP — real client IPs are often hidden behind a reverse proxy, and
//! trusting `X-Forwarded-For` would invite spoofing.
//!
//! Scope note: the throttles guard credential stuffing / password spraying
//! and write-endpoint abuse. They are not DoS controls (argon2id cost is
//! bounded and small); broader DoS protection remains a reverse-proxy concern
//! (docs/DEPLOY.md). Throttled state is per-process: running several API
//! replicas means each enforces its own window — acceptable for the
//! single-process self-hosted topology this ships for, and the limit is
//! always enforced, never spoofable.
//!
//! Two shapes live here:
//!   - [`SlidingWindow`] — the generic primitive: a time-windowed counter
//!     per key with a caller-supplied budget. Used for the registration
//!     throttle and the generalized per-user write limiter (whose budgets
//!     come from `rate_limit_configs`, read per check).
//!   - [`LoginThrottle`] — a fixed-budget [`SlidingWindow`] for logins
//!     (10 attempts / 15 min per email). Attempts are recorded regardless
//!     of outcome, so a success cannot reset an attacker's window.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Default: 10 attempts per 15 minutes per email.
pub const DEFAULT_MAX_ATTEMPTS: u32 = 10;
pub const DEFAULT_WINDOW: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
struct WindowState {
    // key → timestamps of attempts inside the window.
    attempts: HashMap<String, Vec<Instant>>,
    // When the map was last pruned (to bound memory under heavy spraying).
    last_prune: Option<Instant>,
}

/// Generic sliding-window counter: `check(key, max)` records an attempt for
/// `key` and returns false when the window already holds `max` attempts.
pub struct SlidingWindow {
    window: Duration,
    inner: Mutex<WindowState>,
}

impl SlidingWindow {
    pub fn new(window: Duration) -> Self {
        Self {
            window,
            inner: Mutex::new(WindowState::default()),
        }
    }

    pub fn window(&self) -> Duration {
        self.window
    }

    /// Returns true when the attempt for `key` is allowed (and records it).
    /// Returns false when the window is exhausted at `max` — the caller
    /// answers 429. Denied attempts are NOT recorded (they cannot extend
    /// the lockout); allowed ones are, so the budget reflects real traffic.
    pub fn check(&self, key: &str, max: u32) -> bool {
        self.check_with_window(key, max, self.window)
    }

    /// [`Self::check`] with a CALLER-SUPPLIED window (Phase 27). The
    /// instance's own window then serves as the structural-prune CEILING
    /// (it bounds the attempts map); the per-check window decides which
    /// recorded attempts count. Used by the discussion cooldown, whose
    /// window length is admin-configurable (`discussion_comment_cooldown_sec`
    /// — the key's value IS its window) and therefore cannot be fixed at
    /// construction. (A zero window would record nothing and always allow —
    /// the seeded cooldown is bounded >= 1 by the `rate_limit_configs`
    /// CHECK, so that edge is unreachable from the config surface.)
    pub fn check_with_window(&self, key: &str, max: u32, window: Duration) -> bool {
        let now = Instant::now();
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());

        // Periodic structural prune at the INSTANCE window (the ceiling):
        // bound the map under heavy use without dropping attempts a longer
        // per-check window would still count.
        let last_prune = state.last_prune.unwrap_or(now);
        if now.duration_since(last_prune) >= self.window {
            state.attempts.retain(|_, v| {
                v.retain(|t| now.duration_since(*t) < self.window);
                !v.is_empty()
            });
            state.last_prune = Some(now);
        }

        let entry = state.attempts.entry(key.to_string()).or_default();
        entry.retain(|t| now.duration_since(*t) < window);
        if entry.len() as u32 >= max {
            return false;
        }
        entry.push(now);
        true
    }
}

pub struct LoginThrottle {
    window: SlidingWindow,
    max_attempts: u32,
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
            window: SlidingWindow::new(window),
            max_attempts,
        }
    }

    /// Returns true when the attempt for `key` is allowed (and records it).
    /// Returns false when the window is exhausted — the caller answers 429.
    /// Attempts are recorded regardless of outcome, so successful logins
    /// cannot be used to reset an attacker's window.
    pub fn check(&self, key: &str) -> bool {
        self.window.check(key, self.max_attempts)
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

    #[test]
    fn per_check_window_drives_the_count() {
        // Phase 27: the discussion cooldown passes its window per check —
        // the instance's own window (the prune ceiling) does not decide.
        let window = SlidingWindow::new(Duration::from_secs(3600));
        // A 1s-window check: the second call inside the window is denied...
        assert!(window.check_with_window("u:cooldown", 1, Duration::from_secs(1)));
        assert!(!window.check_with_window("u:cooldown", 1, Duration::from_secs(1)));
        // ...once the per-check window elapsed, the attempt counts again.
        std::thread::sleep(Duration::from_millis(1100));
        assert!(window.check_with_window("u:cooldown", 1, Duration::from_secs(1)));
        // A ZERO window never accumulates (the cooldown disabled) — even
        // back-to-back calls are allowed.
        assert!(window.check_with_window("u:off", 1, Duration::ZERO));
        assert!(window.check_with_window("u:off", 1, Duration::ZERO));
    }

    #[test]
    fn sliding_window_budget_is_per_call() {
        // The generalized window takes its budget per check — the basis for
        // reading limits from rate_limit_configs on every enforcement.
        let window = SlidingWindow::new(Duration::from_secs(60));
        assert!(window.check("u:action", 1)); // 1 recorded
        assert!(!window.check("u:action", 1)); // denied at budget 1, not recorded
        assert!(window.check("u:action", 3)); // budget raised: 2 recorded
        assert!(window.check("u:action", 3)); // 3 recorded
        assert!(!window.check("u:action", 3)); // denied at budget 3
    }
}
