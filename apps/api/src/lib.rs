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
pub mod queue;
pub mod state;
pub mod storage;
pub mod validation;

use axum::routing::{get, patch, post};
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
        // Admin & moderator tooling (Phase 7).
        .route("/api/admin/stats", get(handlers::admin::get_stats))
        .route(
            "/api/admin/rate-limit",
            get(handlers::admin::get_rate_limit).put(handlers::admin::update_rate_limit),
        )
        .route(
            "/api/admin/users/{id}/role",
            patch(handlers::admin::update_user_role),
        )
        // Submissions & results (Phase 5).
        .route(
            "/api/statements/{slug}/submissions",
            post(handlers::submissions::submit_submission),
        )
        .route(
            "/api/statements/{slug}/reference-solution",
            get(handlers::submissions::get_reference_solution),
        )
        .route(
            "/api/submissions",
            get(handlers::submissions::list_submissions),
        )
        .route(
            "/api/submissions/{id}",
            get(handlers::submissions::get_submission_detail),
        )
        // Curation workflow (Phase 6).
        .route(
            "/api/author/statements/{slug}/curation-requests",
            get(handlers::curation::list_my_curation_requests)
                .post(handlers::curation::submit_curation_request),
        )
        .route(
            "/api/curation/requests",
            get(handlers::curation::list_curation_requests),
        )
        .route(
            "/api/curation/requests/{id}",
            get(handlers::curation::get_curation_request),
        )
        .route(
            "/api/curation/requests/{id}/approve",
            post(handlers::curation::approve_curation_request),
        )
        .route(
            "/api/curation/requests/{id}/reject",
            post(handlers::curation::reject_curation_request),
        )
        // Statements — public browse + authoring.
        .route(
            "/api/statements",
            get(handlers::statements::list_statements).post(handlers::statements::create_statement),
        )
        .route(
            "/api/statements/{slug}",
            get(handlers::statements::get_statement),
        )
        .route(
            "/api/author/statements",
            get(handlers::statements::list_my_statements),
        )
        .route(
            "/api/author/statements/{slug}",
            get(handlers::statements::get_my_statement)
                .put(handlers::statements::update_my_statement)
                .delete(handlers::statements::delete_my_statement),
        )
        .route(
            "/api/author/statements/{slug}/publish",
            post(handlers::statements::publish_my_statement),
        )
        .with_state(state)
}

async fn health() -> &'static str {
    "ok"
}
