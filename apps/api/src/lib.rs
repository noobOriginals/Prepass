//! Prepass API server — library root.
//!
//! Exposes the router builder and all modules so both the binary and the
//! integration tests can construct the app without binding a socket.

pub mod auth;
pub mod config;
pub mod error;
pub mod handlers;
pub mod models;
pub mod pagination;
pub mod state;

use axum::routing::{get, post};
use axum::Router;
use state::AppState;

/// Build the full API router with all routes wired to the given state.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/auth/register", post(handlers::auth::register))
        .route("/api/auth/login", post(handlers::auth::login))
        .route(
            "/api/me",
            get(handlers::auth::me).patch(handlers::auth::update_me),
        )
        .route("/api/users", get(handlers::users::list_users))
        .with_state(state)
}

async fn health() -> &'static str {
    "ok"
}
