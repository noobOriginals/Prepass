//! Prepass judge worker.
//!
//! Skeleton (Phase 0): starts, logs, idles. The Redis queue, Docker sandbox and
//! per-language pipelines arrive in Phase 4. Untrusted submissions NEVER run
//! outside the sandbox.

use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    // Phase 4 will connect this to Redis + Postgres and consume jobs.
    tracing::info!("prepass-worker started (skeleton — queue wired in Phase 4)");

    loop {
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        tracing::debug!("prepass-worker heartbeat");
    }
}
