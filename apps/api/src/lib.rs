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

pub mod audit;
pub mod auth;
pub mod config;
pub mod csp;
pub mod error;
pub mod handlers;
pub mod lint;
pub mod models;
pub mod pagination;
pub mod queue;
pub mod rate_limit;
/// Phase 25: the reputation award helpers (curator-accepted +10 / first
/// publish +1 — atomic with the mutations that fire them).
pub mod reputation;
pub mod revisions;
pub mod search;
/// Phase 33: the first-run CONTENT seeding engine (the `seed-content`
/// binary's logic — statements + the official Starter pack collection,
/// idempotent by slug). Shared with the integration tests.
pub mod seed_content;
pub mod state;
pub mod storage;
pub mod validation;

use axum::extract::Request;
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, patch, post, put};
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
        // Public user profile (Phase 25) — no auth; public surface only
        // (the leak-scan test pins the shape). Distinct from the admin-only
        // /api/users list above.
        .route(
            "/api/users/{handle}/profile",
            get(handlers::profile::get_user_profile),
        )
        // Admin & moderator tooling (Phase 7; generalized + audit trail in Phase 10).
        .route("/api/admin/stats", get(handlers::admin::get_stats))
        .route(
            "/api/admin/rate-limit",
            get(handlers::admin::list_rate_limits),
        )
        .route(
            "/api/admin/rate-limit/{key}",
            put(handlers::admin::update_rate_limit),
        )
        .route(
            "/api/admin/audit-events",
            get(handlers::admin::list_audit_events),
        )
        .route(
            "/api/admin/users/{id}/role",
            patch(handlers::admin::update_user_role),
        )
        .route(
            "/api/admin/users/{id}/reset-password",
            post(handlers::admin::reset_user_password),
        )
        // Statement moderation tooling (Phase 18): admin + moderator.
        .route(
            "/api/admin/statements",
            get(handlers::admin::list_admin_statements),
        )
        .route(
            "/api/admin/statements/{id}/close",
            post(handlers::admin::close_statement),
        )
        .route(
            "/api/admin/statements/{id}/reopen",
            post(handlers::admin::reopen_statement),
        )
        // Comment-report queue (Phase 27 — the Phase 18 admin-surface
        // pattern): moderator/admin only. `resolve` upholds a report
        // (soft-deletes the comment); `dismiss` rejects it (the comment
        // stays). Both are audited.
        .route(
            "/api/admin/comment-reports",
            get(handlers::discussions::list_comment_reports),
        )
        .route(
            "/api/admin/comment-reports/{id}/resolve",
            post(handlers::discussions::resolve_comment_report),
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
        // Leaderboards (Phase 29): the per-statement board (top N by best,
        // earliest-achieved tie-break, "your rank") + the global board (the
        // documented sum of per-statement bests). Both PUBLIC by default;
        // the opt-out rule (self/admin exceptions) lives in
        // handlers/leaderboard.rs.
        .route(
            "/api/statements/{slug}/leaderboard",
            get(handlers::leaderboard::get_statement_leaderboard),
        )
        .route(
            "/api/leaderboards",
            get(handlers::leaderboard::get_global_leaderboard),
        )
        // Timed practice sessions (Phase 30): the session lifecycle —
        // start (one active per user, 409 otherwise), the caller's current
        // active session (200 + null when none), the owner-only detail,
        // end (→ the stored summary) + abandon, and the paginated history.
        // The rules + the summary aggregation live in handlers/practice.rs.
        .route(
            "/api/practice/sessions",
            get(handlers::practice::list_sessions).post(handlers::practice::create_session),
        )
        .route(
            "/api/practice/sessions/current",
            get(handlers::practice::get_current_session),
        )
        .route(
            "/api/practice/sessions/{id}",
            get(handlers::practice::get_session),
        )
        .route(
            "/api/practice/sessions/{id}/end",
            post(handlers::practice::end_session),
        )
        .route(
            "/api/practice/sessions/{id}/abandon",
            post(handlers::practice::abandon_session),
        )
        .route(
            "/api/submissions",
            get(handlers::submissions::list_submissions),
        )
        .route(
            "/api/submissions/{id}",
            get(handlers::submissions::get_submission_detail),
        )
        // Owner-only view of the submission's stored source (Phase 22).
        .route(
            "/api/submissions/{id}/source",
            get(handlers::submissions::get_submission_source),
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
        // Curation v2 (Phase 24): the request-scoped conversation + the
        // editorial checklist. Scope = the review payload's audience
        // (curators/admins + the request's submitter); strangers 404.
        // Comments are rate-limited (Phase 10 limiter); mark-seen and
        // checklist saves are not (idempotent state updates — documented).
        .route(
            "/api/curation/requests/{id}/comments",
            get(handlers::curation::list_curation_comments)
                .post(handlers::curation::post_curation_comment),
        )
        .route(
            "/api/curation/requests/{id}/comments/seen",
            post(handlers::curation::mark_curation_comments_seen),
        )
        .route(
            "/api/curation/requests/{id}/comments/{comment_id}",
            delete(handlers::curation::delete_curation_comment),
        )
        .route(
            "/api/curation/requests/{id}/checklist",
            put(handlers::curation::update_curation_checklist),
        )
        // Tags (Phase 28): the public tag vocabulary — the list feeds the
        // authoring UI's tag picker + the browse tag filter; the single-tag
        // endpoint backs the /tags/{slug} page (unknown slug → 404).
        .route("/api/tags", get(handlers::tags::list_tags))
        .route("/api/tags/{slug}", get(handlers::tags::get_tag))
        // Statements — public browse + authoring.
        .route(
            "/api/statements",
            get(handlers::statements::list_statements).post(handlers::statements::create_statement),
        )
        .route(
            "/api/statements/{slug}",
            get(handlers::statements::get_statement),
        )
        // Discussions (Phase 27): the per-statement comment thread. The
        // statement-scoped endpoints follow the statement's visibility
        // (published → everyone incl. anonymous; closed → owner only);
        // posting is rate-limited (cooldown + daily cap). The report
        // endpoint feeds the moderator/admin queue below.
        .route(
            "/api/statements/{slug}/comments",
            get(handlers::discussions::list_discussion_comments)
                .post(handlers::discussions::post_discussion_comment),
        )
        .route(
            "/api/statements/{slug}/comments/{comment_id}",
            delete(handlers::discussions::delete_discussion_comment),
        )
        .route(
            "/api/statements/{slug}/comments/{comment_id}/report",
            post(handlers::discussions::report_discussion_comment),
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
        .route(
            "/api/author/statements/{slug}/unpublish",
            post(handlers::statements::unpublish_my_statement),
        )
        // Revision history (Phase 19) — author/curator gated ONLY: the
        // snapshots contain hidden-subtask data (see handlers/revisions.rs).
        .route(
            "/api/author/statements/{slug}/revisions",
            get(handlers::revisions::list_revisions),
        )
        .route(
            "/api/author/statements/{slug}/revisions/{n}",
            get(handlers::revisions::get_revision),
        )
        // Statement validation, quality lint & reference solutions
        // (Phase 20). Owner-gated: the validation rows carry per-subtask
        // reference timings (the author's own data); lint reports are
        // author feedback. No public endpoint reads statement_validations.
        .route(
            "/api/author/statements/{slug}/validate",
            post(handlers::validation::validate_statement),
        )
        .route(
            "/api/author/statements/{slug}/validation",
            get(handlers::validation::get_latest_validation),
        )
        .route(
            "/api/author/statements/{slug}/lint",
            get(handlers::validation::lint_statement),
        )
        // Test generators + stress testing (Phase 23). Owner-gated: the
        // generation rows carry generated inputs/expected outputs +
        // reference timings (the author's own data); candidates become
        // subtask rows via the existing PUT. No public endpoint reads
        // statement_generations.
        .route(
            "/api/author/statements/{slug}/generate-tests",
            post(handlers::generation::generate_tests),
        )
        .route(
            "/api/author/statements/{slug}/stress-test",
            post(handlers::generation::stress_test),
        )
        .route(
            "/api/author/statements/{slug}/generations/latest",
            get(handlers::generation::get_latest_generation),
        )
        // Favourites (Phase 26): the toggle + the caller's favourites list.
        // The per-statement STATE rides the public detail DTO
        // (`is_favourited`, best-effort auth) — no separate state route
        // (the documented fold-in).
        .route(
            "/api/me/favourites",
            get(handlers::favourites::list_my_favourites),
        )
        .route(
            "/api/statements/{slug}/favourite",
            post(handlers::favourites::toggle_favourite),
        )
        // Collections (Phase 26): the visibility-filtered list + CRUD +
        // items + reorder. Visibility/authz rules live in
        // handlers/collections.rs (private → 404 for non-owners; the
        // official flag is curator/admin-only).
        .route(
            "/api/collections",
            get(handlers::collections::list_collections)
                .post(handlers::collections::create_collection),
        )
        .route(
            "/api/collections/{slug}",
            get(handlers::collections::get_collection)
                .patch(handlers::collections::update_collection)
                .delete(handlers::collections::delete_collection),
        )
        .route(
            "/api/collections/{slug}/items",
            post(handlers::collections::add_collection_item),
        )
        .route(
            "/api/collections/{slug}/items/order",
            put(handlers::collections::reorder_collection_items),
        )
        .route(
            "/api/collections/{slug}/items/{statement_id}",
            delete(handlers::collections::remove_collection_item),
        )
        // Contests (Phase 31): the scheduled-window model + management —
        // create/list/detail/patch, the draft-only problem set, and the
        // lifecycle transitions (publish/finish/cancel — race-safe status-
        // guarded updates). The rules + the edit policy live in
        // handlers/contests.rs.
        .route(
            "/api/contests",
            get(handlers::contests::list_contests).post(handlers::contests::create_contest),
        )
        .route(
            "/api/contests/{slug}",
            get(handlers::contests::get_contest).patch(handlers::contests::update_contest),
        )
        .route(
            "/api/contests/{slug}/problems",
            post(handlers::contests::add_contest_problem),
        )
        .route(
            "/api/contests/{slug}/problems/{statement_id}",
            delete(handlers::contests::remove_contest_problem),
        )
        .route(
            "/api/contests/{slug}/publish",
            post(handlers::contests::publish_contest),
        )
        .route(
            "/api/contests/{slug}/finish",
            post(handlers::contests::finish_contest),
        )
        .route(
            "/api/contests/{slug}/cancel",
            post(handlers::contests::cancel_contest),
        )
        // The standings (Phase 32): computed LIVE over the window —
        // per-problem best over the contest-tagged submissions inside the
        // closed window, user total = the sum of the per-problem bests,
        // tie-break earliest-achieved; LIVE until `ends_at`, FINAL after
        // (the lazy auto-finish — documented in handlers/contests.rs).
        .route(
            "/api/contests/{slug}/standings",
            get(handlers::contests::get_contest_standings),
        )
        // The statement-scoped participation surface (Phase 31): the LIVE
        // contests (published + inside their window) that include the
        // statement, visibility-filtered — powers the statement page's
        // "submit to this contest" offer + the submit page's tagging
        // checkbox.
        .route(
            "/api/statements/{slug}/contests",
            get(handlers::contests::list_statement_contests),
        )
        // Every unknown /api path still answers with a JSON error.
        .route("/api/{*rest}", any(api_not_found));

    // Capture the static dir before the state is moved into with_state.
    let static_dir = state.config.static_dir.clone();

    let app = app.with_state(state);

    // The CSP is built once at router construction: when a built SPA is
    // configured, its inline boot scripts are hashed and `script-src` drops
    // `'unsafe-inline'` (Phase 10); otherwise the policy falls back to
    // `'unsafe-inline'` with a warning (see `csp`). Computed before
    // `static_dir` is moved into the fallback-service match below.
    let static_path: Option<&std::path::Path> = static_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(std::path::Path::new);
    let csp: std::sync::Arc<str> = std::sync::Arc::from(csp::content_security_policy(static_path));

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
    app.layer(middleware::from_fn(move |request, next| {
        security_headers(request, next, csp.clone())
    }))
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
/// is allowed beyond what the SPA boot needs. The CSP value is precomputed
/// (hashed inline boot scripts when a built SPA is configured — see `csp`).
async fn security_headers(request: Request, next: Next, csp: std::sync::Arc<str>) -> Response {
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
    insert_header(headers, header::CONTENT_SECURITY_POLICY, csp.as_ref());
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
