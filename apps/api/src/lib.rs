//! Prepass API server — library root.
//!
//! Exposes the router builder and all modules so both the binary and the
//! integration tests can construct the app without binding a socket.
//!
//! The router serves:
//!   - `/health`, `/health/ready` — liveness and readiness
//!   - `/api/...` — the JSON API (always JSON, even for unknown paths)
//!   - `/` — the built SvelteKit SPA (when `STATIC_DIR` is set), with an SPA
//!     fallback so client-side routes resolve to `index.html`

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

use axum::extract::Request;
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, patch, post};
use axum::{Json, Router};
use state::AppState;
use tower_http::services::{ServeDir, ServeFile};

/// Build the full API router with all routes wired to the given state.
pub fn router(state: AppState) -> Router {
    let app = Router::new()
        .route("/health", get(handlers::health::health))
        .route("/health/ready", get(handlers::health::ready))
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
        // Every unknown /api path still answers with a JSON error.
        .route("/api/{*rest}", any(api_not_found));

    // Capture the static dir before the state is moved into with_state.
    let static_dir = state.config.static_dir.clone();

    let app = app.with_state(state);

    // Static SPA (production): unmatched non-API paths serve the built app —
    // real files when they exist, index.html otherwise (client-side routing).
    let app = match static_dir {
        Some(dir) if !dir.trim().is_empty() => {
            let dir = std::path::PathBuf::from(dir);
            let index = dir.join("index.html");
            let static_service = ServeDir::new(&dir).fallback(ServeFile::new(index));
            app.fallback_service(static_service)
        }
        _ => app.fallback(not_found_json),
    };

    // Security headers on every response — API, SPA, fallback, everything
    // outside the (intentionally excluded) static asset pass-through.
    app.layer(middleware::from_fn(security_headers))
}

async fn api_not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(serde_json::json!({
            "error": { "code": "not_found", "message": "not found" }
        })),
    )
        .into_response()
}

async fn not_found_json() -> Response {
    api_not_found().await
}

/// Security headers on every response — API and SPA alike. Conservative: the
/// app is same-origin and self-contained (no third-party assets), so nothing
/// is allowed beyond what the SPA boot needs (its inline boot script — see
/// docs/DEPLOY.md for the `unsafe-inline` note).
async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;

    let headers = response.headers_mut();
    insert_header(headers, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    insert_header(headers, header::X_FRAME_OPTIONS, "DENY");
    insert_header(
        headers,
        header::REFERRER_POLICY,
        "strict-origin-when-cross-origin",
    );
    insert_header(
        headers,
        header::HeaderName::from_static("permissions-policy"),
        "camera=(), microphone=(), geolocation=()",
    );
    insert_header(
        headers,
        header::CONTENT_SECURITY_POLICY,
        CONTENT_SECURITY_POLICY,
    );
    insert_header(
        headers,
        header::HeaderName::from_static("cross-origin-opener-policy"),
        "same-origin",
    );

    response
}

fn insert_header(headers: &mut axum::http::HeaderMap, name: header::HeaderName, value: &str) {
    if let Ok(v) = HeaderValue::from_str(value) {
        headers.entry(name).or_insert(v);
    }
}

// The inline `__sveltekit_...` boot script in the SPA fallback requires
// script-src 'unsafe-inline'. The built app ships no inline styles; 'unsafe-inline'
// for style-src is kept for Svelte component engine compatibility in odd cases.
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; \
    script-src 'self' 'unsafe-inline'; \
    style-src 'self' 'unsafe-inline'; \
    img-src 'self' data:; \
    font-src 'self'; \
    connect-src 'self'; \
    worker-src 'self'; \
    frame-ancestors 'none'; \
    base-uri 'self'; \
    form-action 'self'; \
    object-src 'none'";
