//! Prepass API server — binary entrypoint.
//!
//! Loads configuration, connects to Postgres, and serves the API.

use prepass_api::config::Config;
use prepass_api::state::AppState;
use sqlx::postgres::PgPoolOptions;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config = Config::from_env();
    let addr = format!("{}:{}", config.api_host, config.api_port);

    let pool = PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(std::time::Duration::from_secs(10))
        .connect(&config.database_url)
        .await
        .expect("failed to connect to Postgres");

    let state = AppState::new(pool, config);
    if let Some(dir) = state.config.static_dir.as_deref() {
        let index = std::path::Path::new(dir).join("index.html");
        if index.is_file() {
            tracing::info!(dir = %dir, "serving SPA from static directory");
        } else {
            tracing::warn!(
                dir = %dir,
                "STATIC_DIR is set but index.html is missing — static serving will 404"
            );
        }
    }
    let app = prepass_api::router(state);

    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|e| panic!("failed to bind {addr}: {e}"));
    tracing::info!("prepass-api listening on http://{addr}");

    axum::serve(listener, app.into_make_service())
        .await
        .expect("server error");
}
