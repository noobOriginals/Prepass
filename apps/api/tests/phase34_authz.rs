//! Phase 34 integration tests: the AUTHZ MATRIX — every API endpoint × every
//! role, with the expected outcome per cell.
//!
//! # The shape (documented decision)
//!
//! **Table-driven**, one row per endpoint (method + path template), each row
//! carrying the expected status for all six role columns:
//!
//! ```text
//! [0] anonymous   (no Authorization header)
//! [1] user        (role `user`, NOT the fixture's resource owner)
//! [2] owner       (role `author`, the fixture's resource owner/creator)
//! [3] curator     (role `curator`)
//! [4] moderator   (role `moderator`)
//! [5] admin       (role `admin`)
//! ```
//!
//! "owner" means **the owner/creator of that surface's fixture resource** —
//! the author-role user owns every statement, collection, contest and
//! session the matrix exercises (the fixtures seed it that way). The matrix
//! pins the DOCUMENTED authz semantics of every endpoint:
//!
//!   * `401` — no/invalid credentials where auth is required;
//!   * `403` — authenticated but the wrong ROLE (the admin/moderator/curator
//!     tiers);
//!   * `404` — existence-hiding: authenticated, but the resource is not the
//!     caller's to see (owner-only surfaces, private collections/contests,
//!     closed statements for non-owners) — a 404 never confirms existence;
//!   * `2xx` — the documented success (200/201/204 per endpoint).
//!
//! # How a row resolves its resources
//!
//! A row's path template is SELF-DESCRIBING: every `{placeholder}` names a
//! fixture variable (e.g. `{s1_closed}`, `{close_id}`), so the same endpoint
//! can appear in several rows against several fixture resources (the
//! published/draft/closed detail rows) with no override machinery. Variables
//! are either `One` (every role column hits the same resource) or `Six`
//! (PER-role resources — a mutating row where two role columns both succeed
//! gives each its own target, so every cell pins the AUTHZ outcome, not a
//! leftover-state artifact; the failing columns' targets are irrelevant —
//! the gate fires first — they just need to EXIST so a red run can never be
//! a missing-resource 404 masquerading as a pass). Two keys resolve
//! dynamically per call (`OwnerLatestSession` / `OwnerLatestSubmission` —
//! the practice + submissions surfaces' lifecycle rows).
//!
//! Per-surface tests each build their OWN fixture (a fresh throwaway DB +
//! six role users + the surface's resources) and run the surface's rows in
//! table order — mutations are ordered so later rows still see the state the
//! expectations assume (the order comments on each surface's rows document
//! it).
//!
//! # Completeness (the anti-drift pin)
//!
//! [`route_coverage_is_complete`] parses `src/lib.rs` (via `include_str!`)
//! and asserts the matrix covers EVERY `.route(...)` registration — every
//! (path, method) pair the router serves has a matrix row, and no matrix row
//! points at an endpoint the router does not serve. Paths compare with
//! `{...}` segments normalized to `*` (the placeholder NAMES are fixture
//! wiring, not endpoint identity). A new endpoint added without a matrix row
//! (or a removed endpoint whose row lingers) FAILS the gate. The catch-all
//! `/api/{*rest}` is excluded (it IS the JSON 404, not an endpoint).
//!
//! # What the matrix does NOT re-pin
//!
//! Business-rule nuances inside an already-granted access (e.g. the
//! in-scope non-author 403 on curation-comment deletion, the report
//! self-report 400, the contest window-lock 409) stay pinned by the phase
//! suites that introduced them (curation_v2.rs, phase27.rs, phase31.rs, …) —
//! this file is the ROLE matrix, one outcome per (endpoint, role) cell. The
//! multipart submission endpoint is exercised with a real multipart body (the
//! runner special-cases the path); the register/login rows carry fresh /
//! per-role credentials via the runner-injected vars.

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use tower::ServiceExt;
use uuid::Uuid;

mod common;
use common::TestDb;

use prepass_api::config::Config;
use prepass_api::state::AppState;

const TEST_SECRET: &str = "test-secret-key-for-only-this-test";
/// The shared password for the six fixture users (≥8 chars — the server's
/// floor; ≤72 — the argon2 cap, the Phase 34 parked validation item).
const PASSWORD: &str = "matrix-pass-123";
/// Role names in column order (index 0 = anonymous — no user behind it).
const ROLE_NAMES: [&str; 6] = [
    "anonymous",
    "user",
    "owner",
    "curator",
    "moderator",
    "admin",
];
/// The DB role labels for columns 1..=5.
const ROLE_LABELS: [&str; 5] = ["user", "author", "curator", "moderator", "admin"];

// ---------------------------------------------------------------- rows

/// One matrix row: an endpoint (method + self-describing path template —
/// every `{placeholder}` names a fixture var) + the expected status per role
/// column. `body` is an optional JSON template (its placeholders resolve the
/// same way); `None` = no request body.
struct Row {
    surface: &'static str,
    method: &'static str,
    path: &'static str,
    body: Option<&'static str>,
    expect: [StatusCode; 6],
}

/// A placeholder value: one value for every role column, or one PER column
/// (the six entries let a mutating row give each role its own target), or a
/// dynamic per-call resolution.
enum Var {
    One(String),
    Six([String; 6]),
    /// The OWNER's latest practice session (resolved per call — the practice
    /// surface's lifecycle rows share one user with the one-active rule).
    OwnerLatestSession,
    /// The OWNER's latest submission (resolved per call — the submissions
    /// surface's owner-only rows).
    OwnerLatestSubmission,
}

// Short aliases for the expected-value arrays (the six columns in order).
mod st {
    use axum::http::StatusCode;
    const OK: StatusCode = StatusCode::OK;
    const CREATED: StatusCode = StatusCode::CREATED;
    const NO_CONTENT: StatusCode = StatusCode::NO_CONTENT;
    const UNAUTHORIZED: StatusCode = StatusCode::UNAUTHORIZED;
    const FORBIDDEN: StatusCode = StatusCode::FORBIDDEN;
    const NOT_FOUND: StatusCode = StatusCode::NOT_FOUND;
    /// 200 for every role column (the public surfaces).
    pub const ALL200: [StatusCode; 6] = [OK, OK, OK, OK, OK, OK];
    /// 201 for every role column INCLUDING anonymous (register).
    pub const PUB201: [StatusCode; 6] = [CREATED, CREATED, CREATED, CREATED, CREATED, CREATED];
    /// 401 anonymous + 200 for every authenticated role.
    pub const AUTH200: [StatusCode; 6] = [UNAUTHORIZED, OK, OK, OK, OK, OK];
    /// 401 anonymous + 201 for every authenticated role (the open-to-all
    /// authenticated surfaces: authoring, commenting, reporting, submitting,
    /// session/contest/collection creation).
    pub const ALL201: [StatusCode; 6] = [UNAUTHORIZED, CREATED, CREATED, CREATED, CREATED, CREATED];
    /// 404 for every role column.
    pub const ALL404: [StatusCode; 6] = [
        NOT_FOUND, NOT_FOUND, NOT_FOUND, NOT_FOUND, NOT_FOUND, NOT_FOUND,
    ];
    /// 401 anonymous + 404 for every authenticated role.
    pub const AUTH404: [StatusCode; 6] = [
        UNAUTHORIZED,
        NOT_FOUND,
        NOT_FOUND,
        NOT_FOUND,
        NOT_FOUND,
        NOT_FOUND,
    ];
    /// Admin-only (the rate-limit editor, the audit log, the role change, the
    /// password reset).
    pub const ADMIN_ONLY: [StatusCode; 6] =
        [UNAUTHORIZED, FORBIDDEN, FORBIDDEN, FORBIDDEN, FORBIDDEN, OK];
    /// Admin + moderator (the Phase 18/27 admin-surface pair).
    pub const ADMIN_MOD: [StatusCode; 6] = [UNAUTHORIZED, FORBIDDEN, FORBIDDEN, FORBIDDEN, OK, OK];
    /// Curator + admin (the curation reviewer pair).
    pub const CURATOR_ADMIN: [StatusCode; 6] =
        [UNAUTHORIZED, FORBIDDEN, FORBIDDEN, OK, FORBIDDEN, OK];
    /// 401 anonymous + owner-only 200 (the owner-gated reads/mutations: 404
    /// for every non-owner — existence hidden; the owner 200).
    pub const OWNER_OK: [StatusCode; 6] =
        [UNAUTHORIZED, NOT_FOUND, OK, NOT_FOUND, NOT_FOUND, NOT_FOUND];
    /// 401 anonymous + owner-only 201 (create-style owner gates).
    pub const OWNER201: [StatusCode; 6] = [
        UNAUTHORIZED,
        NOT_FOUND,
        CREATED,
        NOT_FOUND,
        NOT_FOUND,
        NOT_FOUND,
    ];
    /// 401 anonymous + owner-only 204 (delete-style owner gates).
    pub const OWNER204: [StatusCode; 6] = [
        UNAUTHORIZED,
        NOT_FOUND,
        NO_CONTENT,
        NOT_FOUND,
        NOT_FOUND,
        NOT_FOUND,
    ];
    /// The owner column's success on a CLOSED statement (owner only; everyone
    /// else — admin included — 404s: the Phase 18 existence hiding).
    pub const OWNER_OK_CLOSED: [StatusCode; 6] =
        [NOT_FOUND, NOT_FOUND, OK, NOT_FOUND, NOT_FOUND, NOT_FOUND];
    /// The curation request's conversation scope: the reviewer pair OR the
    /// submitter (the owner column); strangers (user, moderator) 404.
    pub const CURATION_SCOPE: [StatusCode; 6] = [UNAUTHORIZED, NOT_FOUND, OK, OK, NOT_FOUND, OK];
    /// Approve/reject: require_reviewer fires FIRST — every non-reviewer
    /// (submitter included) gets 403, not 404.
    pub const REVIEWER_ONLY: [StatusCode; 6] =
        [UNAUTHORIZED, FORBIDDEN, FORBIDDEN, OK, FORBIDDEN, OK];
    /// The checklist save: the submitter is IN scope but not a reviewer →
    /// 403; strangers 404; the reviewer pair 200.
    pub const CHECKLIST: [StatusCode; 6] = [UNAUTHORIZED, NOT_FOUND, FORBIDDEN, OK, NOT_FOUND, OK];
    /// The revision/validation/lint reads: owner + curator + admin (the
    /// reviewer scope — the moderator is deliberately excluded).
    pub const OWNER_REVIEWER: [StatusCode; 6] = [UNAUTHORIZED, NOT_FOUND, OK, OK, NOT_FOUND, OK];
}

/// THE matrix — every endpoint of `src/lib.rs` exactly once per row (the
/// coverage test below enforces completeness). Grouped by surface; each
/// surface's rows run in order inside its test (the order comments document
/// the mutation sequencing).
const MATRIX: &[Row] = &[
    // ------------------------------------------------------------ core
    Row {
        surface: "core",
        method: "GET",
        path: "/health",
        body: None,
        expect: st::ALL200,
    },
    Row {
        surface: "core",
        method: "GET",
        path: "/health/ready",
        body: None,
        expect: st::ALL200,
    },
    // Register is PUBLIC (no auth at all) — every column registers a fresh
    // user ({new_email}/{new_handle} are runner-injected, unique per call).
    Row {
        surface: "core",
        method: "POST",
        path: "/api/auth/register",
        body: Some(
            r#"{"email": "{new_email}", "password": "matrix-pass-123", "handle": "{new_handle}"}"#,
        ),
        expect: st::PUB201,
    },
    // Login is PUBLIC — every column logs in with the USER column's
    // credentials ({login_email}/{login_password} are runner-injected).
    Row {
        surface: "core",
        method: "POST",
        path: "/api/auth/login",
        body: Some(r#"{"email": "{login_email}", "password": "{login_password}"}"#),
        expect: st::ALL200,
    },
    Row {
        surface: "core",
        method: "GET",
        path: "/api/me",
        body: None,
        expect: st::AUTH200,
    },
    // The empty payload changes nothing (every field optional) — the row
    // pins the access, not a mutation.
    Row {
        surface: "core",
        method: "PATCH",
        path: "/api/me",
        body: Some("{}"),
        expect: st::AUTH200,
    },
    // GET /api/users — admin + moderator (read-only oversight; the
    // handler's require_role pair is the contract).
    Row {
        surface: "core",
        method: "GET",
        path: "/api/users",
        body: None,
        expect: st::ADMIN_MOD,
    },
    // The public profile — no auth at all.
    Row {
        surface: "core",
        method: "GET",
        path: "/api/users/{profile_handle}/profile",
        body: None,
        expect: st::ALL200,
    },
    Row {
        surface: "core",
        method: "GET",
        path: "/api/users/{profile_missing}/profile",
        body: None,
        expect: st::ALL404,
    },
    // ------------------------------------------------------------ statements
    Row {
        surface: "statements",
        method: "GET",
        path: "/api/statements",
        body: None,
        expect: st::ALL200,
    },
    Row {
        surface: "statements",
        method: "GET",
        path: "/api/statements/{s1}",
        body: None,
        expect: st::ALL200,
    },
    // A draft is 404 publicly — the OWNER included (the author views ride
    // /api/author/statements/{slug}).
    Row {
        surface: "statements",
        method: "GET",
        path: "/api/statements/{s1_draft}",
        body: None,
        expect: st::ALL404,
    },
    // Closed: owner-only (admin included → 404; Phase 18 existence hiding).
    Row {
        surface: "statements",
        method: "GET",
        path: "/api/statements/{s1_closed}",
        body: None,
        expect: st::OWNER_OK_CLOSED,
    },
    Row {
        surface: "statements",
        method: "GET",
        path: "/api/statements/{s1_missing}",
        body: None,
        expect: st::ALL404,
    },
    // The reference-solution endpoint is PUBLIC by the documented Phase 5
    // design (the UI gates it behind the spoiler prompt) — published + open
    // only; draft/closed/missing 404.
    Row {
        surface: "statements",
        method: "GET",
        path: "/api/statements/{s1}/reference-solution",
        body: None,
        expect: st::ALL200,
    },
    Row {
        surface: "statements",
        method: "GET",
        path: "/api/statements/{s1_draft}/reference-solution",
        body: None,
        expect: st::ALL404,
    },
    // Authoring is open to every authenticated role (no role gate); the
    // title is per-role unique ({create_title} — the duplicate-title lint
    // vocabulary stays out of the way).
    Row {
        surface: "statements",
        method: "POST",
        path: "/api/statements",
        body: Some(NEW_STATEMENT_BODY),
        expect: st::ALL201,
    },
    Row {
        surface: "statements",
        method: "GET",
        path: "/api/author/statements",
        body: None,
        expect: st::AUTH200,
    },
    Row {
        surface: "statements",
        method: "GET",
        path: "/api/author/statements/{s1}",
        body: None,
        expect: st::OWNER_OK,
    },
    // PUT on the draft (supersedes — the edit policy); per-role unique title.
    Row {
        surface: "statements",
        method: "PUT",
        path: "/api/author/statements/{s1_draft}",
        body: Some(PUT_STATEMENT_BODY),
        expect: st::OWNER_OK,
    },
    // Publish the draft (the window-free lifecycle transition).
    Row {
        surface: "statements",
        method: "POST",
        path: "/api/author/statements/{s1_draft}/publish",
        body: None,
        expect: st::OWNER_OK,
    },
    // Delete the doomed draft (draft + zero submissions → 204).
    Row {
        surface: "statements",
        method: "DELETE",
        path: "/api/author/statements/{s1_doomed}",
        body: None,
        expect: st::OWNER204,
    },
    // Unpublish LAST — it flips {s1} to draft, so no row after it may rely
    // on {s1} being published.
    Row {
        surface: "statements",
        method: "POST",
        path: "/api/author/statements/{s1}/unpublish",
        body: None,
        expect: st::OWNER_OK,
    },
    // ------------------------------------------------------------ admin
    Row {
        surface: "admin",
        method: "GET",
        path: "/api/admin/stats",
        body: None,
        expect: st::ADMIN_MOD,
    },
    Row {
        surface: "admin",
        method: "GET",
        path: "/api/admin/rate-limit",
        body: None,
        expect: st::ADMIN_MOD,
    },
    Row {
        surface: "admin",
        method: "PUT",
        path: "/api/admin/rate-limit/{rl_key}",
        body: Some(r#"{"value": 10}"#),
        expect: st::ADMIN_ONLY,
    },
    Row {
        surface: "admin",
        method: "GET",
        path: "/api/admin/audit-events",
        body: None,
        expect: st::ADMIN_ONLY,
    },
    Row {
        surface: "admin",
        method: "PATCH",
        path: "/api/admin/users/{target_user}/role",
        body: Some(r#"{"role": "curator"}"#),
        expect: st::ADMIN_ONLY,
    },
    // The admin reset carries NO body (the server generates the temp
    // password) — Phase 10.
    Row {
        surface: "admin",
        method: "POST",
        path: "/api/admin/users/{target_user}/reset-password",
        body: None,
        expect: st::ADMIN_ONLY,
    },
    Row {
        surface: "admin",
        method: "GET",
        path: "/api/admin/statements",
        body: None,
        expect: st::ADMIN_MOD,
    },
    // Close/reopen: the moderator column works on {t1}, the admin column on
    // {t2} (per-role Six targets — each mutating column its own statement);
    // the failing columns' targets are irrelevant (the role gate fires
    // first) but must exist.
    Row {
        surface: "admin",
        method: "POST",
        path: "/api/admin/statements/{close_id}/close",
        body: Some(r#"{"reason": "phase 34 matrix takedown"}"#),
        expect: st::ADMIN_MOD,
    },
    Row {
        surface: "admin",
        method: "POST",
        path: "/api/admin/statements/{reopen_id}/reopen",
        body: None,
        expect: st::ADMIN_MOD,
    },
    // ------------------------------------------------------------ curation
    // Order: the conversation rows run on the PENDING request {req1} BEFORE
    // the approve/reject rows decide it.
    Row {
        surface: "curation",
        method: "POST",
        path: "/api/author/statements/{s1_e}/curation-requests",
        body: None,
        expect: st::OWNER201,
    },
    Row {
        surface: "curation",
        method: "GET",
        path: "/api/author/statements/{s1}/curation-requests",
        body: None,
        expect: st::OWNER_OK,
    },
    Row {
        surface: "curation",
        method: "GET",
        path: "/api/curation/requests",
        body: None,
        expect: st::CURATOR_ADMIN,
    },
    Row {
        surface: "curation",
        method: "GET",
        path: "/api/curation/requests/{req1}",
        body: None,
        expect: st::CURATION_SCOPE,
    },
    Row {
        surface: "curation",
        method: "PUT",
        path: "/api/curation/requests/{req1}/checklist",
        body: Some(CHECKLIST_ALL_PASSED),
        expect: st::CHECKLIST,
    },
    Row {
        surface: "curation",
        method: "GET",
        path: "/api/curation/requests/{req1}/comments",
        body: None,
        expect: st::CURATION_SCOPE,
    },
    Row {
        surface: "curation",
        method: "POST",
        path: "/api/curation/requests/{req1}/comments",
        body: Some(r#"{"body": "phase 34 matrix comment"}"#),
        expect: [
            StatusCode::UNAUTHORIZED,
            StatusCode::NOT_FOUND,
            StatusCode::CREATED,
            StatusCode::CREATED,
            StatusCode::NOT_FOUND,
            StatusCode::CREATED,
        ],
    },
    Row {
        surface: "curation",
        method: "POST",
        path: "/api/curation/requests/{req1}/comments/seen",
        body: None,
        expect: st::CURATION_SCOPE,
    },
    // Delete: the comment's AUTHOR or a reviewer. Per-role targets: the owner
    // column deletes its OWN comment; the curator/admin columns delete their
    // own; the user/moderator columns are OUT of scope (404 before the
    // comment even matters).
    Row {
        surface: "curation",
        method: "DELETE",
        path: "/api/curation/requests/{req1}/comments/{cmt_id}",
        body: None,
        expect: st::CURATION_SCOPE,
    },
    // Approve: the curator column approves {req1}, the admin column {req2}
    // (per-role Six targets; every non-reviewer — submitter included — 403).
    Row {
        surface: "curation",
        method: "POST",
        path: "/api/curation/requests/{approve_id}/approve",
        body: Some("{}"),
        expect: st::REVIEWER_ONLY,
    },
    // Reject: the curator column rejects {req3}, the admin column {req4}
    // (both seeded with a FAILED checklist item — an actionable reject).
    Row {
        surface: "curation",
        method: "POST",
        path: "/api/curation/requests/{reject_id}/reject",
        body: Some("{}"),
        expect: st::REVIEWER_ONLY,
    },
    // ------------------------------------------------------------ discussions
    Row {
        surface: "discussions",
        method: "GET",
        path: "/api/statements/{s1}/comments",
        body: None,
        expect: st::ALL200,
    },
    Row {
        surface: "discussions",
        method: "GET",
        path: "/api/statements/{s1_closed}/comments",
        body: None,
        expect: st::OWNER_OK_CLOSED,
    },
    Row {
        surface: "discussions",
        method: "GET",
        path: "/api/statements/{s1_draft}/comments",
        body: None,
        expect: st::ALL404,
    },
    Row {
        surface: "discussions",
        method: "POST",
        path: "/api/statements/{s1}/comments",
        body: Some(r#"{"body": "phase 34 matrix discussion comment"}"#),
        expect: st::ALL201,
    },
    // Soft-delete: the comment's AUTHOR or a moderator/admin. Per-role
    // targets: the user column deletes its OWN comment (200); the owner
    // column targets the CURATOR's comment (in scope, not the author, not a
    // moderator → 403); the curator column targets the USER's comment
    // (curators are NOT the moderation pair → 403); the moderator/admin
    // columns delete a user's live comment (200).
    Row {
        surface: "discussions",
        method: "DELETE",
        path: "/api/statements/{s1}/comments/{del_cmt}",
        body: None,
        expect: [
            StatusCode::UNAUTHORIZED,
            StatusCode::OK,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
            StatusCode::OK,
            StatusCode::OK,
        ],
    },
    // Report: every authenticated role (reporter ≠ author — per-role targets).
    Row {
        surface: "discussions",
        method: "POST",
        path: "/api/statements/{s1}/comments/{report_cmt}/report",
        body: Some(r#"{"reason": "phase 34 matrix report"}"#),
        expect: st::ALL201,
    },
    Row {
        surface: "discussions",
        method: "GET",
        path: "/api/admin/comment-reports",
        body: None,
        expect: st::ADMIN_MOD,
    },
    // Resolve: the moderator column upholds {rep1}, the admin column {rep2}
    // (per-role Six targets; both pending, seeded).
    Row {
        surface: "discussions",
        method: "POST",
        path: "/api/admin/comment-reports/{report_id}/resolve",
        body: Some(r#"{"action": "resolve"}"#),
        expect: st::ADMIN_MOD,
    },
    // ------------------------------------------------------------ collections
    Row {
        surface: "collections",
        method: "GET",
        path: "/api/collections",
        body: None,
        expect: st::ALL200,
    },
    // Create: per-role unique titles ({coll_title} — the auto-slug collision
    // vocabulary stays out of the way).
    Row {
        surface: "collections",
        method: "POST",
        path: "/api/collections",
        body: Some(r#"{"title": "{coll_title}"}"#),
        expect: st::ALL201,
    },
    Row {
        surface: "collections",
        method: "GET",
        path: "/api/collections/{coll_pub}",
        body: None,
        expect: st::ALL200,
    },
    // Private: owner-only (best-effort auth — non-owners, anonymous
    // included, 404).
    Row {
        surface: "collections",
        method: "GET",
        path: "/api/collections/{coll_priv}",
        body: None,
        expect: st::OWNER_OK_CLOSED,
    },
    // PATCH: non-owner on PUBLIC → 403 (existence is public); on PRIVATE →
    // 404 (existence hidden).
    Row {
        surface: "collections",
        method: "PATCH",
        path: "/api/collections/{coll_pub}",
        body: Some(r#"{"title": "phase 34 renamed"}"#),
        expect: [
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::OK,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
        ],
    },
    Row {
        surface: "collections",
        method: "PATCH",
        path: "/api/collections/{coll_priv}",
        body: Some(r#"{"title": "phase 34 renamed"}"#),
        expect: st::OWNER_OK,
    },
    // Items: add (the owner column adds {item_statement}), reorder (the exact
    // visible set), remove (204). Non-owner on public → 403 (the owner gate
    // fires before the item/state checks).
    Row {
        surface: "collections",
        method: "POST",
        path: "/api/collections/{coll_pub}/items",
        body: Some(r#"{"statement_id": "{item_statement_id}"}"#),
        expect: [
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::CREATED,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
        ],
    },
    Row {
        surface: "collections",
        method: "PUT",
        path: "/api/collections/{coll_pub}/items/order",
        body: Some(r#"{"statement_ids": ["{order_first}", "{order_second}"]}"#),
        expect: [
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::OK,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
        ],
    },
    Row {
        surface: "collections",
        method: "DELETE",
        path: "/api/collections/{coll_pub}/items/{item_statement_id}",
        body: None,
        expect: [
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::NO_CONTENT,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
        ],
    },
    // Collection delete — per-role targets (the owner column deletes
    // {coll_pub}; every other column gets its OWN public collection so the
    // 403 pins the gate, not a missing resource). LAST (it deletes
    // {coll_pub}).
    Row {
        surface: "collections",
        method: "DELETE",
        path: "/api/collections/{coll_delete}",
        body: None,
        expect: [
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::NO_CONTENT,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
        ],
    },
    // ------------------------------------------------------------ contests
    Row {
        surface: "contests",
        method: "GET",
        path: "/api/contests",
        body: None,
        expect: st::ALL200,
    },
    // Create: per-role unique titles + a future window ({win_start}/{win_end}).
    Row {
        surface: "contests",
        method: "POST",
        path: "/api/contests",
        body: Some(
            r#"{"title": "{contest_title}", "starts_at": "{win_start}", "ends_at": "{win_end}"}"#,
        ),
        expect: st::ALL201,
    },
    Row {
        surface: "contests",
        method: "GET",
        path: "/api/contests/{contest_pub}",
        body: None,
        expect: st::ALL200,
    },
    // Private: creator + admin only.
    Row {
        surface: "contests",
        method: "GET",
        path: "/api/contests/{contest_priv}",
        body: None,
        expect: [
            StatusCode::NOT_FOUND,
            StatusCode::NOT_FOUND,
            StatusCode::OK,
            StatusCode::NOT_FOUND,
            StatusCode::NOT_FOUND,
            StatusCode::OK,
        ],
    },
    Row {
        surface: "contests",
        method: "GET",
        path: "/api/contests/{contest_missing}",
        body: None,
        expect: st::ALL404,
    },
    // PATCH the draft (fully editable); non-managers on public → 403 —
    // ADMIN IS a manager (creator OR admin) → 200.
    Row {
        surface: "contests",
        method: "PATCH",
        path: "/api/contests/{contest_draft}",
        body: Some(r#"{"title": "phase 34 edited contest"}"#),
        expect: [
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::OK,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
            StatusCode::OK,
        ],
    },
    // Problems: add + remove on the draft (creator/admin; 204 on remove).
    // Per-role problem targets: the owner column adds/removes {s1}, the
    // admin column its OWN statement ({problem_statement_id} is a Six) — a
    // shared target would collide (the duplicate 409 / the missing 404).
    Row {
        surface: "contests",
        method: "POST",
        path: "/api/contests/{contest_draft}/problems",
        body: Some(r#"{"statement_id": "{problem_statement_id}"}"#),
        expect: [
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::CREATED,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
            StatusCode::CREATED,
        ],
    },
    Row {
        surface: "contests",
        method: "DELETE",
        path: "/api/contests/{contest_draft}/problems/{problem_statement_id}",
        body: None,
        expect: [
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::NO_CONTENT,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
            StatusCode::NO_CONTENT,
        ],
    },
    // Publish the draft (its window is in the future — the publish rule).
    // Per-role drafts: the owner column publishes {contest_draft}, the admin
    // column its OWN draft ({publish_slug} is a Six — a shared target would
    // hit the already-published 409).
    Row {
        surface: "contests",
        method: "POST",
        path: "/api/contests/{publish_slug}/publish",
        body: None,
        expect: [
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::OK,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
            StatusCode::OK,
        ],
    },
    // Finish/cancel: creator + admin — per-role targets (each mutating column
    // its own contest; {fin_owner}/{fin_admin}, {can_owner}/{can_admin}).
    Row {
        surface: "contests",
        method: "POST",
        path: "/api/contests/{fin_slug}/finish",
        body: None,
        expect: [
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::OK,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
            StatusCode::OK,
        ],
    },
    Row {
        surface: "contests",
        method: "POST",
        path: "/api/contests/{can_slug}/cancel",
        body: None,
        expect: [
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::OK,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
            StatusCode::OK,
        ],
    },
    // Standings: public contest → everyone; private → creator + admin.
    Row {
        surface: "contests",
        method: "GET",
        path: "/api/contests/{contest_pub}/standings",
        body: None,
        expect: st::ALL200,
    },
    Row {
        surface: "contests",
        method: "GET",
        path: "/api/contests/{contest_priv}/standings",
        body: None,
        expect: [
            StatusCode::NOT_FOUND,
            StatusCode::NOT_FOUND,
            StatusCode::OK,
            StatusCode::NOT_FOUND,
            StatusCode::NOT_FOUND,
            StatusCode::OK,
        ],
    },
    // The statement-scoped surface: published + open → everyone; draft → 404.
    Row {
        surface: "contests",
        method: "GET",
        path: "/api/statements/{s1}/contests",
        body: None,
        expect: st::ALL200,
    },
    Row {
        surface: "contests",
        method: "GET",
        path: "/api/statements/{s1_draft}/contests",
        body: None,
        expect: st::ALL404,
    },
    // ------------------------------------------------------------ leaderboards
    Row {
        surface: "leaderboards",
        method: "GET",
        path: "/api/statements/{s1}/leaderboard",
        body: None,
        expect: st::ALL200,
    },
    Row {
        surface: "leaderboards",
        method: "GET",
        path: "/api/statements/{s1_closed}/leaderboard",
        body: None,
        expect: st::OWNER_OK_CLOSED,
    },
    Row {
        surface: "leaderboards",
        method: "GET",
        path: "/api/statements/{s1_draft}/leaderboard",
        body: None,
        expect: st::ALL404,
    },
    Row {
        surface: "leaderboards",
        method: "GET",
        path: "/api/leaderboards",
        body: None,
        expect: st::ALL200,
    },
    Row {
        surface: "leaderboards",
        method: "GET",
        path: "/api/statements/{s1_missing}/leaderboard",
        body: None,
        expect: st::ALL404,
    },
    // ------------------------------------------------------------ practice
    // Order matters (the one-active-session rule): ABANDON first (the owner
    // abandons the fixture session {owner_session}), then START (every role
    // begins its own), then END/DETAIL on the owner's NEW session (the same
    // dynamic var — the owner's LATEST session), then the reads.
    Row {
        surface: "practice",
        method: "POST",
        path: "/api/practice/sessions/{owner_session}/abandon",
        body: None,
        expect: st::OWNER_OK,
    },
    Row {
        surface: "practice",
        method: "POST",
        path: "/api/practice/sessions",
        body: Some(r#"{"time_budget_minutes": 30, "statement_slugs": ["{practice_statement}"]}"#),
        expect: st::ALL201,
    },
    Row {
        surface: "practice",
        method: "POST",
        path: "/api/practice/sessions/{owner_session}/end",
        body: None,
        expect: st::OWNER_OK,
    },
    Row {
        surface: "practice",
        method: "GET",
        path: "/api/practice/sessions/{owner_session}",
        body: None,
        expect: st::OWNER_OK,
    },
    Row {
        surface: "practice",
        method: "GET",
        path: "/api/practice/sessions/current",
        body: None,
        expect: st::AUTH200,
    },
    Row {
        surface: "practice",
        method: "GET",
        path: "/api/practice/sessions",
        body: None,
        expect: st::AUTH200,
    },
    // ------------------------------------------------------------ submissions
    Row {
        surface: "submissions",
        method: "POST",
        path: "/api/statements/{s1}/submissions",
        body: None,
        expect: st::ALL201,
    },
    Row {
        surface: "submissions",
        method: "GET",
        path: "/api/submissions",
        body: None,
        expect: st::AUTH200,
    },
    // The owner-only detail + source ({owner_submission} = the owner's
    // latest, resolved per call — the fixture's submission or the row's own).
    Row {
        surface: "submissions",
        method: "GET",
        path: "/api/submissions/{owner_submission}",
        body: None,
        expect: st::OWNER_OK,
    },
    Row {
        surface: "submissions",
        method: "GET",
        path: "/api/submissions/{owner_submission}/source",
        body: None,
        expect: st::OWNER_OK,
    },
    Row {
        surface: "submissions",
        method: "GET",
        path: "/api/submissions/{missing_submission}",
        body: None,
        expect: st::AUTH404,
    },
    Row {
        surface: "submissions",
        method: "GET",
        path: "/api/submissions/{missing_submission}/source",
        body: None,
        expect: st::AUTH404,
    },
    // ------------------------------------------------------------ favourites & tags
    Row {
        surface: "favourites_tags",
        method: "POST",
        path: "/api/statements/{s1}/favourite",
        body: None,
        expect: st::AUTH200,
    },
    // Closed statement: owner-only toggle (the Phase 26 existence-oracle
    // fix — authenticated non-owners 404 even though the statement keeps
    // status published; anonymous 401s first — the toggle requires auth).
    Row {
        surface: "favourites_tags",
        method: "POST",
        path: "/api/statements/{s1_closed}/favourite",
        body: None,
        expect: st::OWNER_OK,
    },
    Row {
        surface: "favourites_tags",
        method: "GET",
        path: "/api/me/favourites",
        body: None,
        expect: st::AUTH200,
    },
    Row {
        surface: "favourites_tags",
        method: "GET",
        path: "/api/tags",
        body: None,
        expect: st::ALL200,
    },
    Row {
        surface: "favourites_tags",
        method: "GET",
        path: "/api/tags/{tag_slug}",
        body: None,
        expect: st::ALL200,
    },
    Row {
        surface: "favourites_tags",
        method: "GET",
        path: "/api/tags/{tag_missing}",
        body: None,
        expect: st::ALL404,
    },
    // ---------------------------------------------- revisions / validation / generation
    // The reviewer scope (owner + curator + admin; the moderator excluded):
    // the statement carries a pending curation request (the fixture).
    Row {
        surface: "revvalgen",
        method: "GET",
        path: "/api/author/statements/{s1}/revisions",
        body: None,
        expect: st::OWNER_REVIEWER,
    },
    Row {
        surface: "revvalgen",
        method: "GET",
        path: "/api/author/statements/{s1}/revisions/{revision_n}",
        body: None,
        expect: st::OWNER_REVIEWER,
    },
    // The owner-only mutation rows: validate on {s1}; generate + stress on
    // their OWN statements ({s1_generate}/{s1_stress} — the one-running
    // check would 409 a second run on the same statement).
    Row {
        surface: "revvalgen",
        method: "POST",
        path: "/api/author/statements/{s1}/validate",
        body: None,
        expect: st::OWNER201,
    },
    Row {
        surface: "revvalgen",
        method: "GET",
        path: "/api/author/statements/{s1}/validation",
        body: None,
        expect: st::OWNER_REVIEWER,
    },
    Row {
        surface: "revvalgen",
        method: "GET",
        path: "/api/author/statements/{s1}/lint",
        body: None,
        expect: st::OWNER_REVIEWER,
    },
    Row {
        surface: "revvalgen",
        method: "POST",
        path: "/api/author/statements/{s1_generate}/generate-tests",
        body: Some("{}"),
        expect: st::OWNER201,
    },
    Row {
        surface: "revvalgen",
        method: "POST",
        path: "/api/author/statements/{s1_stress}/stress-test",
        body: Some("{}"),
        expect: st::OWNER201,
    },
    // The polling endpoint: OWNER-only (no reviewer scope — the generation
    // rows carry the author's own data); the fixture seeded a terminal row.
    Row {
        surface: "revvalgen",
        method: "GET",
        path: "/api/author/statements/{s1}/generations/latest",
        body: None,
        expect: st::OWNER_OK,
    },
];

/// A minimal valid statement body (the repo's test vocabulary) with a
/// per-role unique title — the create matrix row.
const NEW_STATEMENT_BODY: &str = r#"{
    "title": "Phase 34 matrix statement {create_title}",
    "statement_md": "Read two integers and print their sum.",
    "language": "python",
    "io_mode": "stdin",
    "subtasks": [
        {"is_example": true, "input_text": "1 2\n", "expected_output": "3\n",
         "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256, "comparison": "exact"},
        {"is_example": false, "input_text": "5 7\n", "expected_output": "12\n",
         "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256, "comparison": "exact"}
    ]
}"#;

/// The PUT matrix row's body (the same shape; the supersede replaces the
/// draft's content).
const PUT_STATEMENT_BODY: &str = r#"{
    "title": "Phase 34 matrix statement (edited) {create_title}",
    "statement_md": "Read two integers and print their sum.",
    "language": "python",
    "io_mode": "stdin",
    "subtasks": [
        {"is_example": true, "input_text": "1 2\n", "expected_output": "3\n",
         "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256, "comparison": "exact"},
        {"is_example": false, "input_text": "5 7\n", "expected_output": "12\n",
         "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256, "comparison": "exact"}
    ]
}"#;

/// A fully-passing editorial checklist (the Phase 24 fixed-key vocabulary).
const CHECKLIST_ALL_PASSED: &str = r#"{
    "clarity": {"passed": true, "note": null},
    "example_quality": {"passed": true, "note": null},
    "scorer_correctness": {"passed": true, "note": null},
    "test_coverage": {"passed": true, "note": null},
    "difficulty_fit": {"passed": true, "note": null}
}"#;

// ---------------------------------------------------------------- fixture

/// The per-surface fixture: a throwaway DB, the app (built ONCE — the
/// in-memory throttles then behave like one production process for the whole
/// surface), the six role users (tokens + ids + handles + emails), and the
/// surface's placeholder variables.
struct Fixture {
    db: TestDb,
    app: Router,
    tokens: [Option<String>; 6],
    ids: [Uuid; 6],
    handles: [String; 6],
    emails: [String; 6],
    owner_id: Uuid,
    vars: HashMap<String, Var>,
}

impl Fixture {
    /// Build the fixture: DB + app + the six role users. `queue` namespaces
    /// the judge queue key (no worker consumes it; the enqueue paths of the
    /// curation/validate/generate rows need Redis reachable, never a queue
    /// collision with a parallel test).
    async fn new(queue: &str) -> Fixture {
        let db = TestDb::new()
            .await
            .expect("DATABASE_URL must be reachable for the authz matrix");
        let config = Config {
            database_url: db.url.clone(),
            api_host: "127.0.0.1".to_string(),
            api_port: 0,
            jwt_secret: TEST_SECRET.to_string(),
            jwt_access_ttl_secs: 900,
            harness_memory_max_mb: 2048,
            redis_url: std::env::var("REDIS_URL").unwrap_or_default(),
            redis_queue: format!(
                "prepass:judge:test-phase34-{queue}-{}",
                Uuid::new_v4().simple()
            ),
            storage_dir: std::env::temp_dir()
                .join(format!("prepass-phase34-{queue}-{}", Uuid::new_v4()))
                .to_string_lossy()
                .into_owned(),
            max_upload_bytes: 262_144,
            static_dir: None,
            environment: "test".to_string(),
            register_throttle_max: 5,
            register_throttle_window_secs: 3600,
        };
        let state = AppState::new(db.pool.clone(), config);
        let app = prepass_api::router(state);

        let mut tokens: [Option<String>; 6] = std::array::from_fn(|_| None);
        let mut ids = [Uuid::nil(); 6];
        let mut handles: [String; 6] = std::array::from_fn(|_| String::new());
        let mut emails: [String; 6] = std::array::from_fn(|_| String::new());
        for (col, label) in ROLE_LABELS.iter().enumerate() {
            let col = col + 1; // column 0 stays anonymous.
            let handle = format!("p34{label}{}", &Uuid::new_v4().simple().to_string()[..10]);
            let email = format!("{handle}@example.com");
            let (status, body) = request_json(
                &app,
                Method::POST,
                "/api/auth/register",
                None,
                Some(json!({"email": email, "password": PASSWORD, "handle": handle}).to_string()),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::CREATED,
                "fixture register failed: {body}"
            );
            let token = body["token"].as_str().expect("token").to_string();
            let id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
                .bind(&email)
                .fetch_one(&db.pool)
                .await
                .expect("user row");
            sqlx::query("UPDATE users SET role = $1::user_role WHERE id = $2")
                .bind(label)
                .bind(id)
                .execute(&db.pool)
                .await
                .expect("role promotion");
            tokens[col] = Some(token);
            ids[col] = id;
            handles[col] = handle;
            emails[col] = email;
        }

        let owner_id = ids[2];
        Fixture {
            db,
            app,
            tokens,
            ids,
            handles,
            emails,
            owner_id,
            vars: HashMap::new(),
        }
    }

    fn set(&mut self, key: &str, value: impl Into<String>) {
        self.vars.insert(key.to_string(), Var::One(value.into()));
    }

    fn set_six(&mut self, key: &str, values: [String; 6]) {
        self.vars.insert(key.to_string(), Var::Six(values));
    }

    fn set_six_uuids(&mut self, key: &str, values: [Uuid; 6]) {
        self.set_six(key, values.map(|v| v.to_string()));
    }

    fn set_owner_session(&mut self, key: &str) {
        self.vars.insert(key.to_string(), Var::OwnerLatestSession);
    }

    fn set_owner_submission(&mut self, key: &str) {
        self.vars
            .insert(key.to_string(), Var::OwnerLatestSubmission);
    }

    /// The placeholder map for ONE role column (the dynamic keys resolve per
    /// call; the fresh register credentials generate per call).
    async fn vars_for(&self, col: usize) -> HashMap<String, String> {
        let mut out = HashMap::new();
        for (key, var) in &self.vars {
            match var {
                Var::One(v) => {
                    out.insert(key.clone(), v.clone());
                }
                Var::Six(values) => {
                    out.insert(key.clone(), values[col].clone());
                }
                Var::OwnerLatestSession => {
                    let id: Uuid = sqlx::query_scalar(
                        "SELECT id FROM practice_sessions WHERE user_id = $1 \
                         ORDER BY created_at DESC, id DESC LIMIT 1",
                    )
                    .bind(self.owner_id)
                    .fetch_one(&self.db.pool)
                    .await
                    .expect("the fixture owns a session by now");
                    out.insert(key.clone(), id.to_string());
                }
                Var::OwnerLatestSubmission => {
                    let id: Uuid = sqlx::query_scalar(
                        "SELECT id FROM submissions WHERE user_id = $1 \
                         ORDER BY created_at DESC, id DESC LIMIT 1",
                    )
                    .bind(self.owner_id)
                    .fetch_one(&self.db.pool)
                    .await
                    .expect("the fixture owns a submission by now");
                    out.insert(key.clone(), id.to_string());
                }
            }
        }
        // Fresh registration credentials (the register row) — unique per call.
        let nonce = Uuid::new_v4().simple().to_string();
        out.insert(
            "new_email".to_string(),
            format!("p34reg{}@example.com", &nonce[..12]),
        );
        out.insert("new_handle".to_string(), format!("p34reg{}", &nonce[..12]));
        // The login row's credentials: the USER-column user (column 1).
        out.insert("login_email".to_string(), self.emails[1].clone());
        out.insert("login_password".to_string(), PASSWORD.to_string());
        out
    }

    async fn cleanup(self) {
        self.db.cleanup().await;
    }
}

// ---------------------------------------------------------------- request helpers

async fn request_json(
    app: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<String>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = match body {
        Some(body) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).to_string()))
    };
    (status, value)
}

/// The multipart body for the submission rows (the repo's test vocabulary —
/// a trivial Python program).
fn multipart_submission() -> (String, Vec<u8>) {
    let boundary = format!("----prepassp34-{:032x}", Uuid::new_v4().as_u128());
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"main.py\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(b"print('phase 34 matrix')\n");
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn request_multipart(app: &Router, uri: &str, token: Option<&str>) -> (StatusCode, Value) {
    let (ctype, bytes) = multipart_submission();
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::CONTENT_TYPE, ctype);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let response = app
        .clone()
        .oneshot(builder.body(Body::from(bytes)).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, value)
}

/// Substitute `{key}` placeholders in a template with the role column's var
/// map. The template may be JSON — only a `{...}` whose content is a bare
/// identifier (and a KNOWN var) is a placeholder; every other brace is JSON
/// syntax and passes through literally. A valid var name missing from the map
/// is a test-authoring bug — panic loudly.
fn subst(template: &str, vars: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('}') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let candidate = &rest[start + 1..start + end];
        let is_var_name = !candidate.is_empty()
            && candidate
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_');
        if is_var_name {
            let value = vars.get(candidate).unwrap_or_else(|| {
                panic!("matrix placeholder {{{candidate}}} has no var (template: {template})")
            });
            out.push_str(value);
            rest = &rest[start + end + 1..];
        } else {
            // JSON syntax (or prose) — the brace is literal.
            out.push('{');
            rest = &rest[start + 1..];
        }
    }
    out.push_str(rest);
    out
}

fn parse_method(m: &str) -> Method {
    match m {
        "GET" => Method::GET,
        "POST" => Method::POST,
        "PUT" => Method::PUT,
        "PATCH" => Method::PATCH,
        "DELETE" => Method::DELETE,
        other => panic!("unknown matrix method {other}"),
    }
}

/// Run one surface's matrix rows: every row × every role column, in table
/// order. All mismatches are collected and reported together (one assert —
/// a red run lists EVERY broken cell, not just the first).
async fn run_surface(fx: &Fixture, surface: &str) {
    let rows: Vec<&Row> = MATRIX.iter().filter(|r| r.surface == surface).collect();
    assert!(
        !rows.is_empty(),
        "surface {surface} has no matrix rows (authoring bug)"
    );
    let mut failures: Vec<String> = Vec::new();
    let mut cases = 0usize;

    for row in &rows {
        for (col, token) in fx.tokens.iter().enumerate() {
            cases += 1;
            let vars = fx.vars_for(col).await;
            let path = subst(row.path, &vars);

            // The multipart submission endpoint — the runner special-cases
            // it (a JSON body cannot express the upload).
            let (status, body) = if row.method == "POST" && path.ends_with("/submissions") {
                request_multipart(&fx.app, &path, token.as_deref()).await
            } else {
                let body = row.body.map(|b| subst(b, &vars));
                request_json(
                    &fx.app,
                    parse_method(row.method),
                    &path,
                    token.as_deref(),
                    body,
                )
                .await
            };

            let expected = row.expect[col];
            if status != expected {
                let excerpt: String = body.to_string().chars().take(160).collect();
                failures.push(format!(
                    "{} {} as {} → {} (expected {}) — {excerpt}",
                    row.method, path, ROLE_NAMES[col], status, expected
                ));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "the phase-34 authz matrix has {} failing cell(s) out of {cases}:\n{}",
        failures.len(),
        failures.join("\n")
    );
    eprintln!("authz matrix [{surface}]: {cases} cells green");
}

// ---------------------------------------------------------------- fixture seeding helpers

/// The standard statement body for the fixture seeds (example + one hidden
/// subtask + one reference solution).
fn seed_statement_body(title: &str, with_generator: bool) -> Value {
    let mut body = json!({
        "title": title,
        "statement_md": "Read two integers and print their sum.",
        "language": "python",
        "io_mode": "stdin",
        "reference_solutions": [
            {"language": "python", "source": "a, b = map(int, input().split())\nprint(a + b)\n"}
        ],
        "subtasks": [
            {"is_example": true, "input_text": "1 2\n", "expected_output": "3\n",
             "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256, "comparison": "exact"},
            {"is_example": false, "input_text": "5 7\n", "expected_output": "12\n",
             "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256, "comparison": "exact"}
        ]
    });
    if with_generator {
        body.as_object_mut().unwrap().insert(
            "generator_source".to_string(),
            json!("import sys\nseed = int(sys.argv[1])\nprint(seed, seed + 1)\n"),
        );
    }
    body
}

/// Create a statement as the given column; returns (slug, id). `published`
/// flips it live (the publish call included).
async fn seed_statement(fx: &Fixture, col: usize, suffix: &str, published: bool) -> (String, Uuid) {
    seed_statement_with(fx, col, suffix, published, false).await
}

/// The generator-carrying variant (the generate/stress rows' preconditions).
async fn seed_statement_with_generator(fx: &Fixture, col: usize, suffix: &str) -> (String, Uuid) {
    seed_statement_with(fx, col, suffix, true, true).await
}

async fn seed_statement_with(
    fx: &Fixture,
    col: usize,
    suffix: &str,
    published: bool,
    with_generator: bool,
) -> (String, Uuid) {
    let token = fx.tokens[col].as_ref().expect("column token");
    let title = format!("P34 {suffix} {}", &Uuid::new_v4().simple().to_string()[..8]);
    let (status, body) = request_json(
        &fx.app,
        Method::POST,
        "/api/statements",
        Some(token),
        Some(seed_statement_body(&title, with_generator).to_string()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "seed statement create failed: {body}"
    );
    let slug = body["slug"].as_str().expect("slug").to_string();
    let id: Uuid = body["id"].as_str().expect("id").parse().expect("uuid");
    if published {
        let (status, body) = request_json(
            &fx.app,
            Method::POST,
            &format!("/api/author/statements/{slug}/publish"),
            Some(token),
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "seed statement publish failed: {body}"
        );
    }
    (slug, id)
}

/// Close a statement directly in the DB (the fixture's takedown — the admin
/// close/reopen matrix rows own the API-close path on their own surface).
async fn close_statement_sql(fx: &Fixture, statement_id: Uuid) {
    sqlx::query(
        "UPDATE statements SET closed_at = now(), closed_reason = 'phase 34 matrix', closed_by = $2 \
         WHERE id = $1",
    )
    .bind(statement_id)
    .bind(fx.ids[4]) // the moderator resolved it
    .execute(&fx.db.pool)
    .await
    .expect("close statement");
}

/// Seed a pending curation request directly (the curation.rs test pattern —
/// no auto-check enqueue side effect). `failed_checklist` seeds a checklist
/// with a FAILED item (the actionable-reject precondition).
async fn seed_curation_request(
    fx: &Fixture,
    statement_id: Uuid,
    submitter_col: usize,
    passed: bool,
    failed_checklist: bool,
) -> Uuid {
    let checklist: Option<Value> = if failed_checklist {
        Some(json!({
            "clarity": {"passed": false, "note": "phase 34 matrix: the statement is unclear"},
            "example_quality": {"passed": true, "note": null},
            "scorer_correctness": {"passed": true, "note": null},
            "test_coverage": {"passed": true, "note": null},
            "difficulty_fit": {"passed": true, "note": null}
        }))
    } else {
        // SQL NULL (an Option bind) — NOT serde_json::Value::Null, which
        // sqlx would encode as the JSON literal 'null' and the typed DTO
        // decode would reject.
        None
    };
    let request_id: Uuid = sqlx::query_scalar(
        "INSERT INTO curation_requests (statement_id, submitter_id, decision, reference_solution_passed, checklist) \
         VALUES ($1, $2, 'pending', $3, $4) RETURNING id",
    )
    .bind(statement_id)
    .bind(fx.ids[submitter_col])
    .bind(passed)
    .bind(checklist)
    .fetch_one(&fx.db.pool)
    .await
    .expect("seed curation request");
    // The API submit path flips the statement to `pending` — the approve
    // path's guard reads the STATEMENT's curation_status, so the seed must
    // mirror it.
    sqlx::query("UPDATE statements SET curation_status = 'pending' WHERE id = $1")
        .bind(statement_id)
        .execute(&fx.db.pool)
        .await
        .expect("flip statement to pending");
    request_id
}

/// Seed a curation comment directly (bypasses the rate limiter).
async fn seed_curation_comment(
    fx: &Fixture,
    request_id: Uuid,
    author_col: usize,
    body: &str,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO curation_comments (request_id, author_id, body) \
         VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(request_id)
    .bind(fx.ids[author_col])
    .bind(body)
    .fetch_one(&fx.db.pool)
    .await
    .expect("seed curation comment")
}

/// Seed a discussion comment directly (bypasses the rate limiter — the
/// fixture's thread seeds; the matrix's POST row exercises the limiter).
async fn seed_discussion_comment(
    fx: &Fixture,
    statement_slug: &str,
    author_col: usize,
    body: &str,
) -> Uuid {
    let statement_id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(statement_slug)
        .fetch_one(&fx.db.pool)
        .await
        .expect("statement");
    sqlx::query_scalar(
        "INSERT INTO discussion_comments (statement_id, user_id, body) \
         VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(statement_id)
    .bind(fx.ids[author_col])
    .bind(body)
    .fetch_one(&fx.db.pool)
    .await
    .expect("seed discussion comment")
}

/// Seed a comment report directly (the report-queue fixture).
async fn seed_comment_report(fx: &Fixture, reporter_col: usize, comment_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO comment_reports (comment_id, reporter_id, reason) \
         VALUES ($1, $2, 'phase 34 matrix seed') RETURNING id",
    )
    .bind(comment_id)
    .bind(fx.ids[reporter_col])
    .fetch_one(&fx.db.pool)
    .await
    .expect("seed comment report")
}

/// Create a collection as the given column; returns the slug.
async fn create_collection(
    fx: &Fixture,
    col: usize,
    slug: &str,
    visibility: Option<&str>,
) -> String {
    let token = fx.tokens[col].as_ref().expect("column token");
    let mut body = json!({"title": slug, "slug": slug});
    if let Some(v) = visibility {
        body.as_object_mut()
            .unwrap()
            .insert("visibility".to_string(), json!(v));
    }
    let (status, body) = request_json(
        &fx.app,
        Method::POST,
        "/api/collections",
        Some(token),
        Some(body.to_string()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "seed collection failed: {body}"
    );
    body["slug"].as_str().expect("slug").to_string()
}

/// Add an item to a collection as the given column.
async fn add_collection_item(fx: &Fixture, col: usize, slug: &str, statement_id: Uuid) {
    let token = fx.tokens[col].as_ref().expect("column token");
    let (status, body) = request_json(
        &fx.app,
        Method::POST,
        &format!("/api/collections/{slug}/items"),
        Some(token),
        Some(json!({"statement_id": statement_id}).to_string()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "seed collection item failed: {body}"
    );
}

/// RFC3339 timestamp offset from now (the contest windows).
fn offset_rfc3339(offset_hours: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::hours(offset_hours)).to_rfc3339()
}

/// Create a contest as the given column; returns the slug.
async fn create_contest(
    fx: &Fixture,
    col: usize,
    start_h: i64,
    end_h: i64,
    visibility: Option<&str>,
) -> String {
    let token = fx.tokens[col].as_ref().expect("column token");
    let mut body = json!({
        "title": format!("P34 contest {}", &Uuid::new_v4().simple().to_string()[..8]),
        "starts_at": offset_rfc3339(start_h),
        "ends_at": offset_rfc3339(end_h),
    });
    if let Some(v) = visibility {
        body.as_object_mut()
            .unwrap()
            .insert("visibility".to_string(), json!(v));
    }
    let (status, body) = request_json(
        &fx.app,
        Method::POST,
        "/api/contests",
        Some(token),
        Some(body.to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "seed contest failed: {body}");
    body["slug"].as_str().expect("slug").to_string()
}

async fn add_contest_problem(fx: &Fixture, col: usize, slug: &str, statement_id: Uuid) {
    let token = fx.tokens[col].as_ref().expect("column token");
    let (status, body) = request_json(
        &fx.app,
        Method::POST,
        &format!("/api/contests/{slug}/problems"),
        Some(token),
        Some(json!({"statement_id": statement_id}).to_string()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "seed contest problem failed: {body}"
    );
}

async fn publish_contest(fx: &Fixture, col: usize, slug: &str) {
    let token = fx.tokens[col].as_ref().expect("column token");
    let (status, body) = request_json(
        &fx.app,
        Method::POST,
        &format!("/api/contests/{slug}/publish"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "seed contest publish failed: {body}"
    );
}

/// A per-role unique-title Six (the create rows' {create_title}/{coll_title}/
/// {contest_title} vocabulary).
fn role_titles(prefix: &str) -> [String; 6] {
    [
        String::new(), // anonymous never reaches the mutation
        format!("{prefix}-u"),
        format!("{prefix}-o"),
        format!("{prefix}-c"),
        format!("{prefix}-m"),
        format!("{prefix}-a"),
    ]
}

// ---------------------------------------------------------------- the surface tests

#[tokio::test]
async fn authz_matrix_core() {
    let mut fx = Fixture::new("core").await;
    fx.set("profile_handle", fx.handles[2].clone());
    fx.set("profile_missing", "no-such-handle-000");
    run_surface(&fx, "core").await;
    fx.cleanup().await;
}

#[tokio::test]
async fn authz_matrix_statements() {
    let mut fx = Fixture::new("statements").await;
    let (s1, _s1_id) = seed_statement(&fx, 2, "main", true).await;
    let (s1_draft, _draft_id) = seed_statement(&fx, 2, "draft", false).await;
    let (s1_doomed, _doomed_id) = seed_statement(&fx, 2, "doomed", false).await;
    let (s1_closed, closed_id) = seed_statement(&fx, 2, "closed", true).await;
    close_statement_sql(&fx, closed_id).await;
    fx.set("s1", s1);
    fx.set("s1_draft", s1_draft);
    fx.set("s1_doomed", s1_doomed);
    fx.set("s1_closed", s1_closed);
    fx.set("s1_missing", "no-such-statement-000");
    fx.set_six("create_title", role_titles("p34-create"));
    run_surface(&fx, "statements").await;
    fx.cleanup().await;
}

#[tokio::test]
async fn authz_matrix_admin() {
    let mut fx = Fixture::new("admin").await;
    // Two throwaway published statements (the close row: the moderator column
    // closes one, the admin column the other — per-role targets).
    let (_t1, t1_id) = seed_statement(&fx, 1, "close-target-1", true).await;
    let (_t2, t2_id) = seed_statement(&fx, 1, "close-target-2", true).await;
    // The role-change / password-reset target: a throwaway user.
    let target: Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, handle, password_hash, role) \
         VALUES ($1, $2, 'not-a-real-hash', 'user') RETURNING id",
    )
    .bind(format!(
        "p34target-{}@example.com",
        &Uuid::new_v4().simple().to_string()[..10]
    ))
    .bind(format!(
        "p34target{}",
        &Uuid::new_v4().simple().to_string()[..10]
    ))
    .fetch_one(&fx.db.pool)
    .await
    .expect("target user");
    fx.set("rl_key", "statement_create_per_user_hour");
    fx.set("target_user", target.to_string());
    fx.set_six_uuids("close_id", [t1_id, t1_id, t1_id, t1_id, t1_id, t2_id]);
    fx.set_six_uuids("reopen_id", [t1_id, t1_id, t1_id, t1_id, t1_id, t2_id]);
    run_surface(&fx, "admin").await;
    fx.cleanup().await;
}

#[tokio::test]
async fn authz_matrix_curation() {
    let mut fx = Fixture::new("curation").await;
    // S1 — the review-payload fixture statement + its pending request R1.
    let (s1, s1_id) = seed_statement(&fx, 2, "curation-main", true).await;
    let req1 = seed_curation_request(&fx, s1_id, 2, true, false).await;
    // R2 — the admin approve target (its own statement).
    let (_s1b, s1b_id) = seed_statement(&fx, 2, "curation-admin-approve", true).await;
    let req2 = seed_curation_request(&fx, s1b_id, 2, true, false).await;
    // R3/R4 — the reject targets (failed checklists → an actionable reject).
    let (_s1c, s1c_id) = seed_statement(&fx, 2, "curation-curator-reject", true).await;
    let req3 = seed_curation_request(&fx, s1c_id, 2, true, true).await;
    let (_s1d, s1d_id) = seed_statement(&fx, 2, "curation-admin-reject", true).await;
    let req4 = seed_curation_request(&fx, s1d_id, 2, true, true).await;
    // S1e — the POST-curation-request row's target.
    let (s1_e, _s1e_id) = seed_statement(&fx, 2, "curation-submit", true).await;
    // The thread seeds on R1: the owner's comment (the owner column's delete
    // target), the curator's + the admin's comments (their delete targets),
    // and a second owner comment (the user/moderator columns' out-of-scope
    // targets — the scope gate 404s before the comment matters).
    let c_owner = seed_curation_comment(&fx, req1, 2, "phase 34 owner comment").await;
    let c_curator = seed_curation_comment(&fx, req1, 3, "phase 34 curator comment").await;
    let c_admin = seed_curation_comment(&fx, req1, 5, "phase 34 admin comment").await;
    let c_owner2 = seed_curation_comment(&fx, req1, 2, "phase 34 owner comment 2").await;

    fx.set("s1", s1);
    fx.set("s1_e", s1_e);
    fx.set("req1", req1.to_string());
    // Approve: the curator column approves R1, the admin column R2 (the
    // failing columns' targets are irrelevant — the role gate fires first).
    fx.set_six_uuids("approve_id", [req1, req1, req1, req1, req1, req2]);
    fx.set_six_uuids("reject_id", [req3, req3, req3, req3, req3, req4]);
    fx.set_six_uuids(
        "cmt_id",
        [c_owner2, c_owner2, c_owner, c_curator, c_owner2, c_admin],
    );
    run_surface(&fx, "curation").await;
    fx.cleanup().await;
}

#[tokio::test]
async fn authz_matrix_discussions() {
    let mut fx = Fixture::new("discussions").await;
    let (s1, _s1_id) = seed_statement(&fx, 2, "discussion-main", true).await;
    let (s1_closed, closed_id) = seed_statement(&fx, 2, "discussion-closed", true).await;
    close_statement_sql(&fx, closed_id).await;
    let (s1_draft, _draft_id) = seed_statement(&fx, 2, "discussion-draft", false).await;

    // The delete row's per-role targets (documented on the row).
    let d_user = seed_discussion_comment(&fx, &s1, 1, "phase 34 user comment").await;
    // The curator column's target: ANOTHER user comment — the user column
    // (which runs earlier) deletes d_user, so the curator column needs a
    // target that survives it.
    let d_user2 = seed_discussion_comment(&fx, &s1, 1, "phase 34 user comment 2").await;
    let d_curator = seed_discussion_comment(&fx, &s1, 3, "phase 34 curator comment").await;
    let d_mod_target = seed_discussion_comment(&fx, &s1, 1, "phase 34 mod target").await;
    let d_admin_target = seed_discussion_comment(&fx, &s1, 1, "phase 34 admin target").await;
    // The report row's targets (reporter ≠ author).
    let r_target_user = seed_discussion_comment(&fx, &s1, 1, "phase 34 report target (user)").await;
    let r_target_owner =
        seed_discussion_comment(&fx, &s1, 2, "phase 34 report target (owner)").await;
    // The queue fixture: two pending reports (the moderator column upholds
    // one, the admin column the other — per-role targets).
    let rep1 = seed_comment_report(&fx, 1, r_target_user).await;
    let rep2 = seed_comment_report(&fx, 2, r_target_owner).await;

    fx.set("s1", s1);
    fx.set("s1_closed", s1_closed);
    fx.set("s1_draft", s1_draft);
    fx.set_six_uuids(
        "del_cmt",
        [
            d_user,
            d_user,
            d_curator,
            d_user2,
            d_mod_target,
            d_admin_target,
        ],
    );
    fx.set_six_uuids(
        "report_cmt",
        [
            r_target_owner,
            r_target_owner,
            r_target_user,
            r_target_owner,
            r_target_owner,
            r_target_owner,
        ],
    );
    fx.set_six_uuids("report_id", [rep1, rep1, rep1, rep1, rep1, rep2]);
    run_surface(&fx, "discussions").await;
    fx.cleanup().await;
}

#[tokio::test]
async fn authz_matrix_collections() {
    let mut fx = Fixture::new("collections").await;
    let (s1, s1_id) = seed_statement(&fx, 2, "collection-main", true).await;
    let (_s_add, s_add_id) = seed_statement(&fx, 2, "collection-item", true).await;

    // The collections the rows exercise (all owned by the OWNER column).
    let coll_pub = create_collection(&fx, 2, "p34-coll-pub", None).await;
    let coll_priv = create_collection(&fx, 2, "p34-coll-priv", Some("private")).await;
    // Add the first item so the reorder row's exact-set match holds.
    add_collection_item(&fx, 2, &coll_pub, s1_id).await;

    // The delete row's per-role targets: every non-owner column gets its OWN
    // public collection (the 403 then pins the gate, not a missing resource).
    let del_b = create_collection(&fx, 2, "p34-coll-del-b", None).await;
    let del_c = create_collection(&fx, 2, "p34-coll-del-c", None).await;
    let del_d = create_collection(&fx, 2, "p34-coll-del-d", None).await;
    let del_e = create_collection(&fx, 2, "p34-coll-del-e", None).await;

    fx.set("coll_pub", coll_pub.clone());
    fx.set("coll_priv", coll_priv);
    fx.set("item_statement_id", s_add_id.to_string());
    fx.set("order_first", s1_id.to_string());
    fx.set("order_second", s_add_id.to_string());
    fx.set_six("coll_title", role_titles("p34-coll"));
    fx.set_six(
        "coll_delete",
        [del_b.clone(), del_b, coll_pub, del_c, del_d, del_e],
    );
    let _ = s1;
    run_surface(&fx, "collections").await;
    fx.cleanup().await;
}

#[tokio::test]
async fn authz_matrix_contests() {
    let mut fx = Fixture::new("contests").await;
    let (s1, s1_id) = seed_statement(&fx, 2, "contest-main", true).await;
    let (s1_draft, _draft_id) = seed_statement(&fx, 2, "contest-draft-stmt", false).await;

    // The fixture contests (all created by the OWNER column):
    //   C_pub — public, published, window OPEN, problem S1.
    //   C_priv — private, published, window open.
    //   C_draft — draft, future window (the patch/problems/publish rows).
    //   C_fin_o / C_fin_a — published (the finish row's per-role targets).
    //   C_can_o / C_can_a — drafts (the cancel row's per-role targets).
    let c_pub = create_contest(&fx, 2, -2, 2, None).await;
    add_contest_problem(&fx, 2, &c_pub, s1_id).await;
    publish_contest(&fx, 2, &c_pub).await;
    let c_priv = create_contest(&fx, 2, -2, 2, Some("private")).await;
    publish_contest(&fx, 2, &c_priv).await;
    let c_draft = create_contest(&fx, 2, 1, 3, None).await;
    // The admin column's OWN draft (the publish row's per-role target — the
    // owner column publishes {contest_draft}, the admin {contest_draft_admin}).
    let c_draft_admin = create_contest(&fx, 2, 1, 3, None).await;
    let c_fin_o = create_contest(&fx, 2, -1, 1, None).await;
    publish_contest(&fx, 2, &c_fin_o).await;
    let c_fin_a = create_contest(&fx, 2, -1, 1, None).await;
    publish_contest(&fx, 2, &c_fin_a).await;
    let c_can_o = create_contest(&fx, 2, 1, 3, None).await;
    let c_can_a = create_contest(&fx, 2, 1, 3, None).await;

    // The admin column's problem target (its OWN statement — the owner
    // column's would collide on the duplicate check).
    let (s1_admin_problem, s1_admin_problem_id) =
        seed_statement(&fx, 2, "contest-admin-problem", true).await;

    fx.set("s1", s1);
    fx.set("s1_draft", s1_draft);
    fx.set_six(
        "problem_statement_id",
        [
            s1_id.to_string(),
            s1_id.to_string(),
            s1_id.to_string(),
            s1_id.to_string(),
            s1_id.to_string(),
            s1_admin_problem_id.to_string(),
        ],
    );
    fx.set("win_start", offset_rfc3339(1));
    fx.set("win_end", offset_rfc3339(3));
    fx.set("contest_pub", c_pub);
    fx.set("contest_priv", c_priv);
    fx.set("contest_draft", c_draft.clone());
    fx.set_six(
        "publish_slug",
        [
            c_draft.clone(),
            c_draft.clone(),
            c_draft.clone(),
            c_draft.clone(),
            c_draft.clone(),
            c_draft_admin,
        ],
    );
    fx.set("contest_missing", "no-such-contest-000");
    let _ = s1_admin_problem;
    fx.set_six("contest_title", role_titles("p34-contest"));
    fx.set_six(
        "fin_slug",
        [
            c_fin_o.clone(),
            c_fin_o.clone(),
            c_fin_o.clone(),
            c_fin_o.clone(),
            c_fin_o,
            c_fin_a,
        ],
    );
    fx.set_six(
        "can_slug",
        [
            c_can_o.clone(),
            c_can_o.clone(),
            c_can_o.clone(),
            c_can_o.clone(),
            c_can_o,
            c_can_a,
        ],
    );
    let _ = s1_id;
    run_surface(&fx, "contests").await;
    fx.cleanup().await;
}

#[tokio::test]
async fn authz_matrix_leaderboards() {
    let mut fx = Fixture::new("leaderboards").await;
    let (s1, s1_id) = seed_statement(&fx, 2, "board-main", true).await;
    let (s1_closed, closed_id) = seed_statement(&fx, 2, "board-closed", true).await;
    close_statement_sql(&fx, closed_id).await;
    let (s1_draft, _draft_id) = seed_statement(&fx, 2, "board-draft", false).await;

    // A scored entry by the USER column (the board's content) — seeded
    // directly (the phase29 pattern: the boards read the SCORES cache).
    sqlx::query(
        "INSERT INTO scores (user_id, statement_id, best_score, best_achieved_at, \
                              latest_score, latest_achieved_at) \
         VALUES ($1, $2, 87.5, now() - interval '1 hour', 87.5, now() - interval '1 hour')",
    )
    .bind(fx.ids[1])
    .bind(s1_id)
    .execute(&fx.db.pool)
    .await
    .expect("seed score");

    fx.set("s1", s1);
    fx.set("s1_closed", s1_closed);
    fx.set("s1_draft", s1_draft);
    fx.set("s1_missing", "no-such-statement-board");
    run_surface(&fx, "leaderboards").await;
    fx.cleanup().await;
}

#[tokio::test]
async fn authz_matrix_practice() {
    let mut fx = Fixture::new("practice").await;
    let (s1, _s1_id) = seed_statement(&fx, 2, "practice-main", true).await;
    fx.set("practice_statement", s1);

    // The fixture session: the OWNER's ACTIVE session (seeded directly — the
    // one-active rule is an API + partial-index invariant; the matrix's
    // abandon row is what frees the owner for its own start).
    let session_id: Uuid = sqlx::query_scalar(
        "INSERT INTO practice_sessions (user_id, time_budget_minutes, status) \
         VALUES ($1, 30, 'active') RETURNING id",
    )
    .bind(fx.owner_id)
    .fetch_one(&fx.db.pool)
    .await
    .expect("seed session");
    let statement_id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(fx.vars.get("practice_statement").and_then(|v| match v {
            Var::One(s) => Some(s.clone()),
            _ => None,
        }))
        .fetch_one(&fx.db.pool)
        .await
        .expect("practice statement");
    sqlx::query(
        "INSERT INTO practice_session_items (session_id, statement_id, position) \
         VALUES ($1, $2, 0)",
    )
    .bind(session_id)
    .bind(statement_id)
    .execute(&fx.db.pool)
    .await
    .expect("seed session item");
    // The {owner_session} placeholder resolves DYNAMICALLY (the owner's
    // latest session — the abandon row hits the fixture session; the end/
    // detail rows hit the session the start row created).
    fx.set_owner_session("owner_session");
    run_surface(&fx, "practice").await;
    fx.cleanup().await;
}

#[tokio::test]
async fn authz_matrix_submissions() {
    let mut fx = Fixture::new("submissions").await;
    let (s1, _s1_id) = seed_statement(&fx, 2, "submission-main", true).await;
    fx.set("s1", s1.clone());

    // The owner's fixture submission (via the API — the storage file lands
    // with it, so the source row has something to read).
    let token = fx.tokens[2].as_ref().expect("owner token");
    let (status, body) = request_multipart(
        &fx.app,
        &format!("/api/statements/{s1}/submissions"),
        Some(token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "fixture submission failed: {body}"
    );

    fx.set_owner_submission("owner_submission");
    fx.set("missing_submission", Uuid::new_v4().to_string());
    run_surface(&fx, "submissions").await;
    fx.cleanup().await;
}

#[tokio::test]
async fn authz_matrix_favourites_tags() {
    let mut fx = Fixture::new("favourites-tags").await;
    // The tagged statement: created with a tag via the API (the
    // assign-or-create path), then published.
    let token = fx.tokens[2].as_ref().expect("owner token");
    let title = format!("P34 tagged {}", &Uuid::new_v4().simple().to_string()[..8]);
    let mut body = seed_statement_body(&title, false);
    body.as_object_mut()
        .unwrap()
        .insert("tags".to_string(), json!(["matrixtag"]));
    let (status, body) = request_json(
        &fx.app,
        Method::POST,
        "/api/statements",
        Some(token),
        Some(body.to_string()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "tagged statement create failed: {body}"
    );
    let s1 = body["slug"].as_str().expect("slug").to_string();
    let (status, body) = request_json(
        &fx.app,
        Method::POST,
        &format!("/api/author/statements/{s1}/publish"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "tagged statement publish failed: {body}"
    );

    let (s1_closed, closed_id) = seed_statement(&fx, 2, "favourites-closed", true).await;
    close_statement_sql(&fx, closed_id).await;

    fx.set("s1", s1);
    fx.set("s1_closed", s1_closed);
    fx.set("tag_slug", "matrixtag");
    fx.set("tag_missing", "no-such-tag");
    run_surface(&fx, "favourites_tags").await;
    fx.cleanup().await;
}

#[tokio::test]
async fn authz_matrix_revisions_validation_generation() {
    let mut fx = Fixture::new("revvalgen").await;
    // S1 — the statement under review: published, WITH a reference solution +
    // a generator source (the create body carries both), a pending curation
    // request (the reviewer scope for the revision/validation/lint reads), a
    // validation row + a generation row (the polling endpoints' content).
    let (s1, s1_id) = seed_statement_with_generator(&fx, 2, "revvalgen-main").await;
    seed_curation_request(&fx, s1_id, 2, true, false).await;
    sqlx::query(
        "INSERT INTO statement_validations (statement_id, status, passed, requested_by) \
         VALUES ($1, 'passed', true, $2)",
    )
    .bind(s1_id)
    .bind(fx.owner_id)
    .execute(&fx.db.pool)
    .await
    .expect("seed validation");
    sqlx::query(
        "INSERT INTO statement_generations (statement_id, kind, status, seed_count, requested_by) \
         VALUES ($1, 'generate', 'failed', 1, $2)",
    )
    .bind(s1_id)
    .bind(fx.owner_id)
    .execute(&fx.db.pool)
    .await
    .expect("seed generation");

    // The generate/stress rows need their OWN statements (the one-running
    // check would 409 a second run on the same statement).
    let (s1_generate, _s1g_id) = seed_statement_with_generator(&fx, 2, "generate-target").await;
    let (s1_stress, _s1s_id) = seed_statement_with_generator(&fx, 2, "stress-target").await;

    fx.set("s1", s1);
    fx.set("s1_generate", s1_generate);
    fx.set("s1_stress", s1_stress);
    fx.set("revision_n", "1");
    run_surface(&fx, "revvalgen").await;
    fx.cleanup().await;
}

// ---------------------------------------------------------------- the coverage pin

/// Normalize a path template: every `{...}` segment becomes `*` (the
/// placeholder NAMES are fixture wiring, not endpoint identity).
fn normalize_path(path: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('}') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        out.push('*');
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out
}

/// Parse the `.route(...)` registrations out of `src/lib.rs`: every
/// (path, methods) pair the router serves. The catch-all `/api/{*rest}` is
/// EXCLUDED (it IS the JSON 404, not an endpoint).
fn parse_router_routes(src: &str) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0;
    while let Some(rel) = src[i..].find(".route(") {
        // The path literal follows the opening paren — possibly on the next
        // line (the multi-line registrations dominate lib.rs).
        let mut q = i + rel + ".route(".len();
        while q < bytes.len() && bytes[q].is_ascii_whitespace() {
            q += 1;
        }
        if bytes.get(q) != Some(&b'"') {
            // Not a string-path registration — skip past it.
            i = q;
            continue;
        }
        let path_start = q + 1;
        // The path literal (no escapes in the repo's route paths).
        let Some(path_end_rel) = src[path_start..].find('"') else {
            break;
        };
        let path = src[path_start..path_start + path_end_rel].to_string();
        i = path_start + path_end_rel + 1;

        // Scan the balanced parens of the .route( call, collecting the
        // method verbs (get/post/put/patch/delete/any); string literals
        // inside are skipped (there are none in the method args).
        let mut depth = 1i32; // we are inside .route(
        let mut region = String::new();
        let mut j = i;
        while j < bytes.len() && depth > 0 {
            match src[j..].chars().next().unwrap() {
                '(' => {
                    depth += 1;
                    region.push('(');
                }
                ')' => {
                    depth -= 1;
                    if depth > 0 {
                        region.push(')');
                    }
                }
                '"' => {
                    // Skip the string literal.
                    let Some(close) = src[j + 1..].find('"') else {
                        break;
                    };
                    j += close + 1;
                }
                c => {
                    region.push(c);
                }
            }
            j += 1;
        }
        i = j;

        // Collect the verbs: an identifier immediately followed by '('.
        let mut methods = Vec::new();
        let rbytes = region.as_bytes();
        let mut k = 0;
        while k < rbytes.len() {
            if rbytes[k] == b'(' && k > 0 {
                let mut m = k;
                while m > 0 && (rbytes[m - 1].is_ascii_alphanumeric() || rbytes[m - 1] == b'_') {
                    m -= 1;
                }
                let word = &region[m..k];
                if matches!(word, "get" | "post" | "put" | "patch" | "delete" | "any")
                    && !methods.iter().any(|x: &String| x == word)
                {
                    methods.push(word.to_string());
                }
            }
            k += 1;
        }
        if path == "/api/{*rest}" {
            continue; // the catch-all — not an endpoint.
        }
        out.push((path, methods));
    }
    out
}

#[test]
fn route_coverage_is_complete() {
    let src = include_str!("../src/lib.rs");
    let routes = parse_router_routes(src);
    assert!(
        routes.len() >= 70,
        "the router parse found suspiciously few routes: {}",
        routes.len()
    );

    // 1. Every router (path, method) has a matrix row.
    let mut missing: Vec<String> = Vec::new();
    for (path, methods) in &routes {
        let norm = normalize_path(path);
        for method in methods {
            let covered = MATRIX.iter().any(|row| {
                row.method.eq_ignore_ascii_case(method) && normalize_path(row.path) == norm
            });
            if !covered {
                missing.push(format!("{method} {path}"));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "the authz matrix is MISSING router endpoints: {}",
        missing.join(", ")
    );

    // 2. No matrix row points at an endpoint the router does not serve.
    let mut stale: Vec<String> = Vec::new();
    for row in MATRIX {
        let norm = normalize_path(row.path);
        let served = routes.iter().any(|(p, ms)| {
            normalize_path(p) == norm && ms.iter().any(|m| m.eq_ignore_ascii_case(row.method))
        });
        if !served {
            stale.push(format!("{} {}", row.method, row.path));
        }
    }
    assert!(
        stale.is_empty(),
        "the authz matrix references endpoints the router does not serve: {}",
        stale.join(", ")
    );

    eprintln!(
        "route coverage: {} router method-endpoints — the matrix covers them all ({} matrix rows)",
        routes.iter().map(|(_, ms)| ms.len()).sum::<usize>(),
        MATRIX.len()
    );
}
