//! Prepass judge worker.
//!
//! Consumes judging jobs from Redis (`prepass:judge` by default) and runs
//! each submission against its hidden subtasks in a Docker sandbox.
//!
//! Usage:
//!   prepass-worker               poll the queue (default)
//!   prepass-worker --once <uuid> process a single submission (ops/testing)
//!
//! Untrusted code NEVER runs on the host — only inside the sandbox.

use std::sync::Arc;

use prepass_worker::config::WorkerConfig;

fn usage(code: i32) -> ! {
    eprintln!("Usage: prepass-worker [--once <submission_id>]");
    std::process::exit(code);
}

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    // Args
    let mut once: Option<uuid::Uuid> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--once" => {
                let Some(value) = args.next() else {
                    usage(2);
                };
                let Ok(id) = uuid::Uuid::parse_str(&value) else {
                    eprintln!("invalid submission id: {value}");
                    usage(2);
                };
                once = Some(id);
            }
            "--help" | "-h" => usage(0),
            other => {
                eprintln!("unknown argument: {other}");
                usage(2);
            }
        }
    }

    let config = Arc::new(WorkerConfig::from_env());

    // Phase 9: fail fast when the configured sandbox runtime
    // (SANDBOX_RUNTIME=runc|runsc) is not registered with the Docker daemon.
    // Never a silent fallback — the isolation tier must be explicit (see
    // docs/SECURITY.md). Runs before any DB/queue work so even --once mode
    // refuses to start on a misconfigured host.
    if let Err(e) = prepass_worker::runtime::probe(&config.docker_bin, &config.sandbox_runtime) {
        tracing::error!(error = %e, "sandbox runtime probe failed — refusing to start");
        eprintln!("error: {e}");
        std::process::exit(1);
    }

    let pool = sqlx::PgPool::connect(&config.database_url)
        .await
        .expect("failed to connect to Postgres (DATABASE_URL)");

    match once {
        Some(id) => {
            tracing::info!(%id, "single-submission mode");
            let outcome = prepass_worker::runner::process_submission(&pool, &config, id).await;
            match outcome {
                Ok(outcome) => {
                    if outcome.scored {
                        tracing::info!(
                            aggregate_pct = %outcome.aggregate_pct,
                            duration_ms = outcome.duration_ms,
                            "scored"
                        );
                    } else {
                        tracing::warn!("submission failed");
                    }
                }
                Err(e) => {
                    tracing::error!(%id, error = %e, "judging failed");
                    std::process::exit(1);
                }
            }
        }
        None => {
            if let Err(e) = prepass_worker::queue::run_queue(config, pool).await {
                tracing::error!(error = %e, "queue loop failed — exiting");
                std::process::exit(1);
            }
        }
    }
}
