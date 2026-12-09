//! Phase 27 REVIEWER round-1 pins (kept in-tree, the Phase 10/24/26 pattern).
//!
//! Coverage gaps found during the Phase 27 review, each pinned here:
//!
//!   1. `delete_wrong_statement_path_404s_for_a_live_comment` — the
//!      wrong-statement probe in `comment_soft_delete_rules` reuses a comment
//!      that was ALREADY soft-deleted earlier in that test, so it cannot
//!      distinguish the statement-MISMATCH 404 from the already-DELETED 404
//!      (both answer 404). This test pins the mismatch branch with a LIVE
//!      comment (the in-scope stranger 403 on a live comment is re-pinned for
//!      completeness — it is the other half of the same matrix).
//!   2. `moderator_cannot_soft_delete_on_a_closed_statement_but_the_queue_works`
//!      — the documented Phase 27 stance: a closed statement's statement-scoped
//!      surface is OWNER-only, so a moderator's DELETE through the statement
//!      path is the 404 (visibility gate), and the moderator's path for a
//!      closed statement is the REPORT QUEUE (role-gated only). Pinned so the
//!      divergence is not accidentally "fixed" away.
//!   3. `report_queue_pagination_binds_correctly` — the queue's filtered and
//!      unfiltered branches bind LIMIT/OFFSET at DIFFERENT positions
//!      ($2/$3 vs $1/$2 — the Phase 26 positional-bind lesson); a misaligned
//!      bind would 500 or miscount. Also pins the report-reason cap boundary
//!      (exactly 2000 chars passes; 2001 is pinned in phase27.rs).
//!   4. `posting_on_a_draft_statement_404s` — the visibility gate runs BEFORE
//!      the closed/body/parent checks and the rate limits, so a post to a
//!      draft is the same 404 as a missing statement (GET-on-draft is pinned
//!      in phase27.rs; the POST branch through the same gate is pinned here).
//!
//! These endpoints enqueue NOTHING (no worker interaction), so the harness
//! needs no Redis — the router is built directly (the phase27/curation_v2
//! stance).

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

mod common;
use common::TestDb;

use prepass_api::config::Config;
use prepass_api::state::AppState;

const TEST_SECRET: &str = "test-secret-key-for-only-this-test";

fn app(db: &TestDb) -> Router {
    let config = Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: TEST_SECRET.to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        redis_url: String::new(),
        redis_queue: "prepass:judge:test-discussions-review".to_string(),
        storage_dir: std::env::temp_dir()
            .join(format!(
                "prepass-discussions-review-test-{}",
                Uuid::new_v4()
            ))
            .to_string_lossy()
            .into_owned(),
        max_upload_bytes: 262_144,
        static_dir: None,
        environment: "test".to_string(),
        register_throttle_max: 5,
        register_throttle_window_secs: 3600,
    };
    let state = AppState::new(db.pool.clone(), config);
    prepass_api::router(state)
}

async fn request(
    app: &Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
    token: Option<&str>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = match body {
        Some(body) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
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

fn unique_email() -> String {
    format!("user-{}@example.com", Uuid::new_v4())
}

fn unique_handle() -> String {
    format!("user{}", &Uuid::new_v4().simple().to_string()[..12])
}

/// Register a fresh user and return (token, handle, user id).
async fn register_user(db: &TestDb) -> (String, String, Uuid) {
    let handle = unique_handle();
    let (status, body) = request(
        &app(db),
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": unique_email(), "password": "password123", "handle": handle })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "register failed: {body}");
    let id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE handle = $1")
        .bind(&handle)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    (body["token"].as_str().unwrap().to_string(), handle, id)
}

/// Register a user and promote them to moderator (direct SQL); log in fresh
/// so the returned token carries the promoted role.
async fn register_moderator(db: &TestDb) -> (String, String) {
    let (_token, handle, _) = register_user(db).await;
    sqlx::query("UPDATE users SET role = 'moderator' WHERE handle = $1")
        .bind(&handle)
        .execute(&db.pool)
        .await
        .unwrap();
    let email: String = sqlx::query_scalar("SELECT email FROM users WHERE handle = $1")
        .bind(&handle)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let (status, body) = request(
        &app(db),
        Method::POST,
        "/api/auth/login",
        Some(json!({ "email": email, "password": "password123" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "moderator login failed");
    (body["token"].as_str().unwrap().to_string(), handle)
}

fn statement_body(title: &str) -> Value {
    json!({
        "title": title,
        "statement_md": "Read two integers and print their sum.",
        "language": "python",
        "io_mode": "stdin",
        "subtasks": [
            {
                "is_example": true,
                "input_text": "1 2\n",
                "expected_output": "3\n",
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "exact"
            },
            {
                "is_example": false,
                "input_text": "5 7\n",
                "expected_output": "12\n",
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "exact"
            }
        ]
    })
}

/// Create + publish a statement; returns (slug, row id).
async fn create_published_statement(db: &TestDb, token: &str, title: &str) -> (String, Uuid) {
    let (status, resp) = request(
        &app(db),
        Method::POST,
        "/api/statements",
        Some(statement_body(title)),
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {resp}");
    let slug = resp["slug"].as_str().unwrap().to_string();

    let (status, resp) = request(
        &app(db),
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "publish failed: {resp}");

    let id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    (slug, id)
}

/// Post a comment; asserts 201 and returns the comment id.
async fn post_comment(app: &Router, slug: &str, token: &str, body: Value) -> String {
    let (status, resp) = request(
        app,
        Method::POST,
        &format!("/api/statements/{slug}/comments"),
        Some(body),
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "post failed: {resp}");
    resp["id"].as_str().unwrap().to_string()
}

/// Close a statement (direct SQL — the lifecycle fields are what the
/// visibility gate reads).
async fn close_statement(db: &TestDb, statement_id: Uuid) {
    sqlx::query("UPDATE statements SET closed_at = now(), closed_reason = 'test' WHERE id = $1")
        .bind(statement_id)
        .execute(&db.pool)
        .await
        .unwrap();
}

// ---------------------------------------------------------------- 1. delete mismatch (live comment)

#[tokio::test]
async fn delete_wrong_statement_path_404s_for_a_live_comment() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (author_token, _, _) = register_user(&db).await;
    let (other_token, _, _) = register_user(&db).await;
    let (stranger_token, _, _) = register_user(&db).await;
    let (slug_a, _id_a) = create_published_statement(&db, &author_token, "Mismatch A").await;
    let (slug_b, _id_b) = create_published_statement(&db, &other_token, "Mismatch B").await;

    // A LIVE top-level comment on statement A.
    let c_live = post_comment(&router, &slug_a, &author_token, json!({ "body": "live" })).await;

    // The statement-MISMATCH branch: the comment is addressed through
    // statement B's path — the comment exists and is NOT deleted, so the 404
    // can only come from the mismatch check (the phase27.rs probe reused an
    // already-deleted comment, which both branches answer 404 for).
    let (status, _body) = request(
        &router,
        Method::DELETE,
        &format!("/api/statements/{slug_b}/comments/{c_live}"),
        None,
        Some(&other_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a live comment from another statement must 404 via this statement's path"
    );

    // The comment is untouched (the mismatch answered 404 WITHOUT deleting).
    let (status, body) = request(
        &router,
        Method::GET,
        &format!("/api/statements/{slug_a}/comments"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"][0]["comment"]["id"], c_live);
    assert_eq!(
        body["items"][0]["comment"]["body"], "live",
        "the body stays"
    );

    // The other half of the matrix on the SAME live comment: an in-scope
    // stranger (the thread is visible to them) without the right → 403.
    let (status, _body) = request(
        &router,
        Method::DELETE,
        &format!("/api/statements/{slug_a}/comments/{c_live}"),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "in-scope not-allowed → 403");

    // And the author CAN delete it (the affordance still works).
    let (status, _body) = request(
        &router,
        Method::DELETE,
        &format!("/api/statements/{slug_a}/comments/{c_live}"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    db.cleanup().await;
}

// ---------------------------------------------------------------- 2. moderator path on closed

#[tokio::test]
async fn moderator_cannot_soft_delete_on_a_closed_statement_but_the_queue_works() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (owner_token, _, _) = register_user(&db).await;
    let (commenter_token, _, _) = register_user(&db).await;
    let (moderator_token, _mod_handle) = register_moderator(&db).await;
    let (slug, id) = create_published_statement(&db, &owner_token, "Closed moderator path").await;

    let c1 = post_comment(
        &router,
        &slug,
        &commenter_token,
        json!({ "body": "before the takedown" }),
    )
    .await;
    close_statement(&db, id).await;

    // The documented stance (discussions.rs module docs): a closed statement's
    // statement-scoped surface is OWNER-only — a moderator's DELETE through
    // the statement path is the visibility-gate 404, NOT a delete. (The
    // moderator's path for a closed statement is the report queue below.)
    let (status, _body) = request(
        &router,
        Method::DELETE,
        &format!("/api/statements/{slug}/comments/{c1}"),
        None,
        Some(&moderator_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a moderator is not the owner — the closed statement's thread is invisible to them"
    );

    // The comment is untouched.
    let (status, body) = request(
        &router,
        Method::GET,
        &format!("/api/statements/{slug}/comments"),
        None,
        Some(&owner_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the owner keeps the discussion");
    assert_eq!(body["items"][0]["comment"]["body"], "before the takedown");

    // The owner (the only non-moderator who can see a closed discussion)
    // reports the comment...
    let (_, report) = request(
        &router,
        Method::POST,
        &format!("/api/statements/{slug}/comments/{c1}/report"),
        Some(json!({ "reason": "abuse before the takedown" })),
        Some(&owner_token),
    )
    .await;
    let report_id = report["id"].as_str().unwrap().to_string();

    // ...and the moderator actions it through the QUEUE (role-gated only —
    // the documented moderator path for closed statements): resolve = upheld
    // → the comment is soft-deleted even though the statement is closed.
    let (status, body) = request(
        &router,
        Method::POST,
        &format!("/api/admin/comment-reports/{report_id}/resolve"),
        Some(json!({ "action": "resolve" })),
        Some(&moderator_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "queue resolve on a closed statement: {body}"
    );
    assert_eq!(body["status"], "resolved");

    let (status, body) = request(
        &router,
        Method::GET,
        &format!("/api/statements/{slug}/comments"),
        None,
        Some(&owner_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["items"][0]["comment"]["body"],
        Value::Null,
        "the queue's resolve retracted the comment on the closed statement"
    );

    db.cleanup().await;
}

// ---------------------------------------------------------------- 3. queue pagination + reason cap

#[tokio::test]
async fn report_queue_pagination_binds_correctly() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (author_token, _, _) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &author_token, "Queue pagination").await;
    let c1 = post_comment(&router, &slug, &author_token, json!({ "body": "q1" })).await;

    // THREE distinct reporters on the SAME comment (UNIQUE is per user — one
    // report each; reports are not rate-limited). One reason sits exactly AT
    // the 2000-char cap (the boundary; 2001 is pinned in phase27.rs).
    let mut report_ids = Vec::new();
    for i in 0..3 {
        let (r_token, _, _) = register_user(&db).await;
        let reason = if i == 0 {
            "r".repeat(2000)
        } else {
            format!("reason {i}")
        };
        let (status, body) = request(
            &router,
            Method::POST,
            &format!("/api/statements/{slug}/comments/{c1}/report"),
            Some(json!({ "reason": reason })),
            Some(&r_token),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "report {i}: {body}");
        report_ids.push(body["id"].as_str().unwrap().to_string());
    }

    let (moderator_token, _) = register_moderator(&db).await;

    // The FILTERED branch binds status=$1, LIMIT=$2, OFFSET=$3 — page 1 of 2.
    let (status, body) = request(
        &router,
        Method::GET,
        "/api/admin/comment-reports?status=pending&page=1&per_page=2",
        None,
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "queue page 1: {body}");
    assert_eq!(body["total"], 3, "the COUNT binds must match the row query");
    assert_eq!(body["items"].as_array().unwrap().len(), 2, "per_page=2");

    // Page 2 — the remaining report (the offset bind).
    let (status, body) = request(
        &router,
        Method::GET,
        "/api/admin/comment-reports?status=pending&page=2&per_page=2",
        None,
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["items"].as_array().unwrap().len(),
        1,
        "per_page=2, page 2"
    );

    // The UNFILTERED branch binds LIMIT=$1, OFFSET=$2 (no status param) —
    // the different positions are the Phase 26 positional-bind trap.
    let (status, body) = request(
        &router,
        Method::GET,
        "/api/admin/comment-reports?status=all&page=1&per_page=2",
        None,
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "queue all-filter page 1: {body}");
    assert_eq!(body["total"], 3);
    assert_eq!(body["items"].as_array().unwrap().len(), 2);

    db.cleanup().await;
}

// ---------------------------------------------------------------- 4. draft post gate

#[tokio::test]
async fn posting_on_a_draft_statement_404s() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (owner_token, _, _) = register_user(&db).await;

    // A DRAFT (created, never published) — the gate answers the same 404 as a
    // missing statement for EVERY caller, the owner included (the documented
    // draft rule; the GET branch is pinned in phase27.rs).
    let (status, resp) = request(
        &router,
        Method::POST,
        "/api/statements",
        Some(statement_body("Draft post gate")),
        Some(&owner_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{resp}");
    let draft_slug = resp["slug"].as_str().unwrap().to_string();

    // The OWNER posting to their own draft: 404 — the visibility gate runs
    // before the closed/body/parent checks AND the rate limits (a 404 costs
    // no budget).
    let (status, _body) = request(
        &router,
        Method::POST,
        &format!("/api/statements/{draft_slug}/comments"),
        Some(json!({ "body": "should not land" })),
        Some(&owner_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a draft takes no comments — not even from its owner"
    );

    // A stranger too (same gate).
    let (stranger_token, _, _) = register_user(&db).await;
    let (status, _body) = request(
        &router,
        Method::POST,
        &format!("/api/statements/{draft_slug}/comments"),
        Some(json!({ "body": "nope" })),
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a stranger on a draft: 404");

    // No row landed.
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM discussion_comments")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(count, 0, "the draft post must not create a row");

    db.cleanup().await;
}
