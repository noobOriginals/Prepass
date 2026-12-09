//! `STORAGE_DRIVER` config validation (Phase 16).
//!
//! Only `local` is accepted; any other value fails fast at config load with
//! the "S3-compatible driver is planned" message. These tests mutate process
//! environment variables (`std::env` is process-global), so they serialize
//! through a file-local mutex — they never race each other, and no other
//! test in this binary reads the variables they touch.

use std::sync::{Mutex, OnceLock};

use prepass_api::config::Config;

fn env_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Set the minimal env for `Config::from_env` with the given
/// `STORAGE_DRIVER` (`None` = unset → default).
fn set_config_env(driver: Option<&str>) {
    std::env::set_var(
        "DATABASE_URL",
        "postgres://prepass:prepass@127.0.0.1:5432/prepass",
    );
    std::env::set_var("JWT_SECRET", "test-secret-key-for-only-this-test");
    std::env::set_var("REDIS_URL", "redis://127.0.0.1:6379");
    match driver {
        Some(value) => std::env::set_var("STORAGE_DRIVER", value),
        None => std::env::remove_var("STORAGE_DRIVER"),
    }
}

#[test]
#[should_panic(expected = "only 'local' is implemented")]
fn storage_driver_rejects_unimplemented_values() {
    let _guard = env_lock();
    set_config_env(Some("s3"));
    let _ = Config::from_env();
}

#[test]
fn storage_driver_accepts_local() {
    let _guard = env_lock();
    set_config_env(Some("local"));
    let _config = Config::from_env();
}

#[test]
fn storage_driver_defaults_to_local_when_unset() {
    let _guard = env_lock();
    set_config_env(None);
    let _config = Config::from_env();
}
