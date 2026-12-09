//! Phase 27 integration tests: the per-statement discussion thread (post /
//! reply / two-level rule / visibility / pagination / soft-delete), the
//! cooldown + daily-cap rate limits (the Phase 27 keys on the Phase 10
//! limiter), the report/flag flow, and the moderator/admin queue
//! (resolve = soft-delete + audit / dismiss = stays + audit).
//!
//! These endpoints enqueue NOTHING (no worker interaction), so the harness
//! needs no Redis — the router is built directly (the curation_v2 stance).
//! Rate-limit tests share ONE router across their posts (the limiter state
//! is in-memory per AppState — the rate_limits.rs stance).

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
    // No queue involved in any Phase 27 endpoint — an empty redis_url keeps
    // the config valid; nothing enqueues.
    let config = Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: TEST_SECRET.to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        redis_url: String::new(),
        redis_queue: "prepass:judge:test-discussions".to_string(),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-discussions-test-{}", Uuid::new_v4()))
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

// ---------------------------------------------------------------- helpers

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

/// Register a user and promote them to curator (direct SQL).
async fn register_curator(db: &TestDb) -> (String, String) {
    let (token, handle, _) = register_user(db).await;
    sqlx::query("UPDATE users SET role = 'curator' WHERE handle = $1")
        .bind(&handle)
        .execute(&db.pool)
        .await
        .unwrap();
    (token, handle)
}

/// Register a user and promote them to moderator (direct SQL). Returns the
/// handle (the token is re-fetched via `token_for` where needed).
async fn register_moderator(db: &TestDb) -> String {
    let (_token, handle, _) = register_user(db).await;
    sqlx::query("UPDATE users SET role = 'moderator' WHERE handle = $1")
        .bind(&handle)
        .execute(&db.pool)
        .await
        .unwrap();
    handle
}

/// Register a user and promote them to admin (direct SQL). Returns the
/// handle (the token is re-fetched via `token_for` where needed).
async fn register_admin(db: &TestDb) -> String {
    let (_token, handle, _) = register_user(db).await;
    sqlx::query("UPDATE users SET role = 'admin' WHERE handle = $1")
        .bind(&handle)
        .execute(&db.pool)
        .await
        .unwrap();
    handle
}

/// A minimal valid stdin-mode statement body (one example + one hidden
/// subtask — no reference solutions needed: discussions never touch them).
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

/// Create + publish a statement; returns (slug, statement row id).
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

/// Post a comment; asserts 201 and returns the comment id + body.
async fn post_comment(app: &Router, slug: &str, token: &str, body: Value) -> (String, Value) {
    let (status, resp) = request(
        app,
        Method::POST,
        &format!("/api/statements/{slug}/comments"),
        Some(body),
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "post failed: {resp}");
    let id = resp["id"].as_str().unwrap().to_string();
    (id, resp)
}

/// Close a statement (direct SQL — the moderator close endpoint needs the
/// admin surface; the lifecycle fields are what the visibility gate reads).
async fn close_statement(db: &TestDb, statement_id: Uuid) {
    sqlx::query("UPDATE statements SET closed_at = now(), closed_reason = 'test' WHERE id = $1")
        .bind(statement_id)
        .execute(&db.pool)
        .await
        .unwrap();
}

/// Set one rate-limit config value (direct SQL — the limiter reads the
/// table per check, the Phase 10 mechanism).
async fn set_rate_limit(db: &TestDb, key: &str, value: i32) {
    sqlx::query("UPDATE rate_limit_configs SET value = $2 WHERE key = $1")
        .bind(key)
        .bind(value)
        .execute(&db.pool)
        .await
        .unwrap();
}

// ---------------------------------------------------------------- thread: post / reply / read

#[tokio::test]
async fn thread_post_reply_and_anonymous_read() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (author_token, author_handle, _) = register_user(&db).await;
    let (replier_token, replier_handle, _) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &author_token, "Discuss me").await;

    // The author posts a top-level comment...
    let (top_id, top) = post_comment(
        &router,
        &slug,
        &author_token,
        json!({ "body": "**top level** comment" }),
    )
    .await;
    assert_eq!(top["parent_id"], Value::Null);
    assert_eq!(top["author_handle"], author_handle);
    assert_eq!(top["body"], "**top level** comment");

    // ...and a second user replies to it.
    let (reply_id, reply) = post_comment(
        &router,
        &slug,
        &replier_token,
        json!({ "body": "a reply", "parent_id": top_id }),
    )
    .await;
    assert_eq!(reply["parent_id"], top_id);
    assert_eq!(reply["author_handle"], replier_handle);
    assert_ne!(reply_id, top_id);

    // ANONYMOUS readers see the thread (the public surface) — the top-level
    // comment carries its reply; ordering is chronological.
    let (status, body) = request(
        &router,
        Method::GET,
        &format!("/api/statements/{slug}/comments"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "anonymous read failed: {body}");
    assert_eq!(body["total"], 1, "one top-level comment");
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["comment"]["id"], top_id);
    assert_eq!(items[0]["replies"].as_array().unwrap().len(), 1);
    assert_eq!(items[0]["replies"][0]["id"], reply_id);

    // The authenticated read matches (same shape).
    let (status, body) = request(
        &router,
        Method::GET,
        &format!("/api/statements/{slug}/comments"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"].as_array().unwrap().len(), 1);

    db.cleanup().await;
}

#[tokio::test]
async fn thread_pagination_and_empty() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);

    // An empty thread is a valid empty page (not an error).
    let (author_token, _, _) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &author_token, "Empty thread").await;
    let (status, body) = request(
        &router,
        Method::GET,
        &format!("/api/statements/{slug}/comments?per_page=20"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "empty thread: {body}");
    assert_eq!(body["total"], 0);
    assert_eq!(body["items"].as_array().unwrap().len(), 0);

    // Three top-level comments + one reply, each post from a DISTINCT user
    // (the per-user cooldown is not under test here — it has its own tests —
    // and distinct posters keep every post inside everyone's window).
    // per_page=1 pages over the TOP-LEVEL comments; the replies ride their
    // parent.
    let (t1, _, _) = register_user(&db).await;
    let (t2, _, _) = register_user(&db).await;
    let (t3, _, _) = register_user(&db).await;
    let (t4, _, _) = register_user(&db).await;
    let (_c1, _) = post_comment(&router, &slug, &t1, json!({ "body": "first" })).await;
    let (c2, _) = post_comment(&router, &slug, &t2, json!({ "body": "second" })).await;
    let (_c3, _) = post_comment(&router, &slug, &t3, json!({ "body": "third" })).await;
    post_comment(
        &router,
        &slug,
        &t4,
        json!({ "body": "reply to second", "parent_id": c2 }),
    )
    .await;

    let (status, body) = request(
        &router,
        Method::GET,
        &format!("/api/statements/{slug}/comments?per_page=1&page=1"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 3, "three top-level comments");
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "per_page=1");
    assert_eq!(items[0]["comment"]["body"], "first");

    let (status, body) = request(
        &router,
        Method::GET,
        &format!("/api/statements/{slug}/comments?per_page=1&page=2"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["comment"]["body"], "second");
    assert_eq!(
        items[0]["replies"].as_array().unwrap().len(),
        1,
        "the reply rides its parent across pages"
    );

    // Invalid pagination → 400 (the repo's Pagination contract).
    let (status, _body) = request(
        &router,
        Method::GET,
        &format!("/api/statements/{slug}/comments?page=0"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    db.cleanup().await;
}

// ---------------------------------------------------------------- two-level rule

#[tokio::test]
async fn two_level_threading_rules() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (author_token, _, _) = register_user(&db).await;
    let (other_token, _, _) = register_user(&db).await;
    // Distinct posters for the remaining 201-posts (the per-user cooldown is
    // not under test here — it has its own tests — so every successful post
    // comes from a user who has not posted yet). The 400/404 depth probes
    // below consume no budget (validation runs before the limiter).
    let (third_token, _, _) = register_user(&db).await;
    let (fourth_token, _, _) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &author_token, "Threading").await;
    let (_slug2, _id2) = create_published_statement(&db, &other_token, "Other").await;

    let (top_id, _) = post_comment(
        &router,
        &slug,
        &author_token,
        json!({ "body": "top level" }),
    )
    .await;
    let (reply_id, _) = post_comment(
        &router,
        &slug,
        &other_token,
        json!({ "body": "reply", "parent_id": top_id }),
    )
    .await;

    // A reply CANNOT have replies — 400 (the two-level rule).
    let (status, body) = request(
        &router,
        Method::POST,
        &format!("/api/statements/{slug}/comments"),
        Some(json!({ "body": "reply to a reply", "parent_id": reply_id })),
        Some(&other_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "reply-to-reply must 400: {body}"
    );

    // A parent from ANOTHER statement → 404 (existence is not leaked): post
    // a top-level comment on the OTHER statement, then try to reply to it
    // through THIS statement's path.
    let (other_top, _) = post_comment(
        &router,
        &_slug2,
        &third_token,
        json!({ "body": "other statement top" }),
    )
    .await;
    let (status, _body) = request(
        &router,
        Method::POST,
        &format!("/api/statements/{slug}/comments"),
        Some(json!({ "body": "cross-statement parent", "parent_id": other_top })),
        Some(&author_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a cross-statement parent must 404"
    );

    // A NON-EXISTENT parent → 404.
    let (status, _body) = request(
        &router,
        Method::POST,
        &format!("/api/statements/{slug}/comments"),
        Some(json!({ "body": "orphan", "parent_id": Uuid::new_v4() })),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a missing parent must 404");

    // A reply to a SOFT-DELETED top-level comment is allowed (the
    // "[deleted]" placeholder keeps the thread's shape — documented).
    let (status, _body) = request(
        &router,
        Method::DELETE,
        &format!("/api/statements/{slug}/comments/{top_id}"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _body) = request(
        &router,
        Method::POST,
        &format!("/api/statements/{slug}/comments"),
        Some(json!({ "body": "reply under a deleted comment", "parent_id": top_id })),
        Some(&fourth_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "replies to deleted comments stay allowed"
    );

    db.cleanup().await;
}

// ---------------------------------------------------------------- visibility

#[tokio::test]
async fn statement_visibility_gates_the_discussion() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (owner_token, _, _) = register_user(&db).await;
    let (stranger_token, _, _) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &owner_token, "Visibility").await;

    // A DRAFT statement's discussion is invisible (404 — the public-detail
    // rule). Create a draft (no publish) and probe it.
    let (status, resp) = request(
        &router,
        Method::POST,
        "/api/statements",
        Some(statement_body("Draft discussion")),
        Some(&owner_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{resp}");
    let draft_slug = resp["slug"].as_str().unwrap().to_string();
    let (status, _body) = request(
        &router,
        Method::GET,
        &format!("/api/statements/{draft_slug}/comments"),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a draft has no public discussion"
    );

    // A comment exists on the published statement...
    post_comment(&router, &slug, &owner_token, json!({ "body": "visible" })).await;

    // ...published + open: anonymous reads fine (pinned above in the thread
    // test). CLOSE the statement: the owner still reads; a stranger and an
    // anonymous caller get the same 404 as a missing statement (Phase 18).
    close_statement(&db, id).await;

    let (status, _body) = request(
        &router,
        Method::GET,
        &format!("/api/statements/{slug}/comments"),
        None,
        Some(&owner_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the owner keeps the discussion");

    let (status, _body) = request(
        &router,
        Method::GET,
        &format!("/api/statements/{slug}/comments"),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a stranger must not see a closed statement's discussion"
    );

    let (status, _body) = request(
        &router,
        Method::GET,
        &format!("/api/statements/{slug}/comments"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "anonymous on closed → 404");

    // Posting on a closed statement → 409 (the owner sees the thread
    // read-only — the submission stance).
    let (status, body) = request(
        &router,
        Method::POST,
        &format!("/api/statements/{slug}/comments"),
        Some(json!({ "body": "too late" })),
        Some(&owner_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a closed statement takes no new comments: {body}"
    );

    db.cleanup().await;
}

// ---------------------------------------------------------------- body validation

#[tokio::test]
async fn comment_body_validation() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (author_token, _, _) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &author_token, "Bodies").await;
    let uri = format!("/api/statements/{slug}/comments");

    // Empty / whitespace-only → 400 (and — pinned in the rate-limit tests —
    // these consume no budget).
    for bad in ["", "   ", "\n\t "] {
        let (status, _body) = request(
            &router,
            Method::POST,
            &uri,
            Some(json!({ "body": bad })),
            Some(&author_token),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "body {bad:?} must 400");
    }

    // Unauthenticated → 401.
    let (status, _body) = request(
        &router,
        Method::POST,
        &uri,
        Some(json!({ "body": "anonymous" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Over the 10 000-char cap → 400; exactly at the cap → 201.
    let over = "x".repeat(10_001);
    let (status, _body) = request(
        &router,
        Method::POST,
        &uri,
        Some(json!({ "body": over })),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "10 001 chars must 400");

    let at_cap = "y".repeat(10_000);
    let (status, _body) = request(
        &router,
        Method::POST,
        &uri,
        Some(json!({ "body": at_cap })),
        Some(&author_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "exactly 10 000 chars must pass"
    );

    db.cleanup().await;
}

// ---------------------------------------------------------------- soft delete

#[tokio::test]
async fn comment_soft_delete_rules() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (author_token, author_handle, _) = register_user(&db).await;
    let (other_token, _other_handle, _) = register_user(&db).await;
    let (stranger_token, _, _) = register_user(&db).await;
    let (_curator_token, _curator_handle) = register_curator(&db).await;
    let moderator_handle = register_moderator(&db).await;
    let admin_handle = register_admin(&db).await;
    let (slug, _id) = create_published_statement(&db, &author_token, "Delete me").await;

    // moderator/admin tokens (the handles above identify them).
    let moderator_token = token_for(&db, &moderator_handle).await;
    let admin_token = token_for(&db, &admin_handle).await;
    let curator_token = token_for(&db, &_curator_handle).await;

    // Comments for the delete matrix: c1 (author), c2 (other), c3 (stranger —
    // the admin-delete probe); the wrong-statement probe posts its own LIVE
    // comment (c_live) further down (a fresh user — the per-user cooldown is
    // not under test here).
    let (c1, _) = post_comment(&router, &slug, &author_token, json!({ "body": "c1" })).await;
    let (c2, _) = post_comment(&router, &slug, &other_token, json!({ "body": "c2" })).await;

    // The AUTHOR soft-deletes their own comment: 200, body retracted,
    // deleted_by = the author.
    let (status, body) = request(
        &router,
        Method::DELETE,
        &format!("/api/statements/{slug}/comments/{c1}"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "author delete: {body}");
    assert_eq!(body["body"], Value::Null, "the body is retracted");
    assert!(!body["deleted_at"].is_null());
    assert_eq!(body["deleted_by_handle"], author_handle);

    // The row STAYS (soft delete — the audit trail).
    let deleted_at: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT deleted_at FROM discussion_comments WHERE id = $1")
            .bind(Uuid::parse_str(&c1).unwrap())
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert!(deleted_at.is_some(), "the row must stay");

    // Already deleted → 404.
    let (status, _body) = request(
        &router,
        Method::DELETE,
        &format!("/api/statements/{slug}/comments/{c1}"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // An IN-SCOPE stranger (can see the thread) without the right → 403.
    let (status, _body) = request(
        &router,
        Method::DELETE,
        &format!("/api/statements/{slug}/comments/{c2}"),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "in-scope not-allowed → 403");

    // CURATORS are NOT moderators on the public surface (the documented
    // divergence from the curation thread) → 403.
    let (status, _body) = request(
        &router,
        Method::DELETE,
        &format!("/api/statements/{slug}/comments/{c2}"),
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "curator is not a moderator here"
    );

    // A MODERATOR deletes someone else's comment → 200 (deleted_by = them).
    let (status, body) = request(
        &router,
        Method::DELETE,
        &format!("/api/statements/{slug}/comments/{c2}"),
        None,
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "moderator delete: {body}");
    assert_eq!(body["body"], Value::Null);
    assert_eq!(body["deleted_by_handle"], moderator_handle);

    // The wrong statement in the path → 404 (never a cross-statement leak).
    // The probe comment must be LIVE so the 404 unambiguously pins the
    // statement-MISMATCH branch (reviewer round-1 finding 1: reusing the
    // already-deleted c1 could not distinguish the mismatch 404 from the
    // already-DELETED 404 — both answer 404). A fresh user posts it (one post
    // — the per-user cooldown is not under test here). phase27_review.rs pins
    // the same branch independently.
    let (_slug2, _id2) = create_published_statement(&db, &other_token, "Second").await;
    let (probe_token, _, _) = register_user(&db).await;
    let (c_probe, _) = post_comment(
        &router,
        &slug,
        &probe_token,
        json!({ "body": "live probe" }),
    )
    .await;
    let (status, _body) = request(
        &router,
        Method::DELETE,
        &format!("/api/statements/{_slug2}/comments/{c_probe}"),
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a LIVE comment from another statement must 404 (the mismatch branch)"
    );

    // An ADMIN deletes → 200 (a fresh comment for this probe).
    let (c3, _) = post_comment(&router, &slug, &stranger_token, json!({ "body": "c3" })).await;
    let (status, body) = request(
        &router,
        Method::DELETE,
        &format!("/api/statements/{slug}/comments/{c3}"),
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "admin delete: {body}");
    assert_eq!(body["deleted_by_handle"], admin_handle);

    // Unauthenticated → 401.
    let (status, _body) = request(
        &router,
        Method::DELETE,
        &format!("/api/statements/{slug}/comments/{c1}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    db.cleanup().await;
}

/// Log in as an existing user (by handle) to obtain a fresh token — the
/// role-promotion helpers only return tokens for their own registrations.
async fn token_for(db: &TestDb, handle: &str) -> String {
    let email: String = sqlx::query_scalar("SELECT email FROM users WHERE handle = $1")
        .bind(handle)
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
    assert_eq!(status, StatusCode::OK, "login for {handle} failed");
    body["token"].as_str().unwrap().to_string()
}

// ---------------------------------------------------------------- rate limits

#[tokio::test]
async fn discussion_cooldown_enforced() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (token, _, _) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &token, "Cooldown").await;
    let uri = format!("/api/statements/{slug}/comments");

    // The seeded cooldown (30 s) is active: the first post passes...
    let (status, _body) = request(
        &router,
        Method::POST,
        &uri,
        Some(json!({ "body": "first" })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // ...an INVALID post inside the window still 400s (validation before
    // budget — the Phase 24 ordering; a 400 costs nothing).
    let (status, _body) = request(
        &router,
        Method::POST,
        &uri,
        Some(json!({ "body": "  " })),
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "validation runs before the budget"
    );

    // ...the second VALID post inside the window is 429 (rate_limited).
    let (status, body) = request(
        &router,
        Method::POST,
        &uri,
        Some(json!({ "body": "second" })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "body: {body}");
    assert_eq!(body["error"]["code"], "rate_limited");

    db.cleanup().await;
}

#[tokio::test]
async fn discussion_cooldown_window_is_the_config_value() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    // The cooldown key's VALUE is its window (seconds) — the limiter reads
    // it per check. Set it to 1 s: a post, a wait past the window, then
    // another post must pass (the sliding window IS the cooldown).
    set_rate_limit(&db, "discussion_comment_cooldown_sec", 1).await;
    let router = app(&db);
    let (token, _, _) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &token, "Cooldown window").await;
    let uri = format!("/api/statements/{slug}/comments");

    let (status, _body) = request(
        &router,
        Method::POST,
        &uri,
        Some(json!({ "body": "first" })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;

    let (status, _body) = request(
        &router,
        Method::POST,
        &uri,
        Some(json!({ "body": "after the window" })),
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "the cooldown window elapsed — the post passes"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn discussion_daily_cap_enforced() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    // Isolate the daily cap: the cooldown sits at its minimum (1 s — the
    // Phase 1 CHECK enforces value > 0) so its window elapses quickly
    // between posts; the daily cap is 2. Each post waits out the cooldown so
    // the final 429 is the DAILY cap, not the cooldown.
    set_rate_limit(&db, "discussion_comment_cooldown_sec", 1).await;
    set_rate_limit(&db, "discussion_comment_per_day", 2).await;
    let router = app(&db);
    let (token, _, _) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &token, "Daily cap").await;
    let uri = format!("/api/statements/{slug}/comments");

    for i in 0..2 {
        let (status, _body) = request(
            &router,
            Method::POST,
            &uri,
            Some(json!({ "body": format!("comment {i}") })),
            Some(&token),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "post {i} within budget");
        // Let the 1 s cooldown window elapse so the NEXT post is judged by
        // the daily cap alone.
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    }

    let (status, body) = request(
        &router,
        Method::POST,
        &uri,
        Some(json!({ "body": "one too many" })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "body: {body}");
    assert_eq!(body["error"]["code"], "rate_limited");

    db.cleanup().await;
}

#[tokio::test]
async fn discussion_validation_before_budget() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    // Cap = 2, cooldown at its minimum (1 s). Sequence: one valid post
    // (budget 1/2), an INVALID post (must 400 — not 429: validation runs
    // before the budget, and it consumes nothing), then a second valid post
    // after the cooldown window (must be 201 — budget 2/2; if the invalid
    // post had consumed budget, this would be a 429).
    set_rate_limit(&db, "discussion_comment_cooldown_sec", 1).await;
    set_rate_limit(&db, "discussion_comment_per_day", 2).await;
    let router = app(&db);
    let (token, _, _) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &token, "Ordering").await;
    let uri = format!("/api/statements/{slug}/comments");

    let (status, _body) = request(
        &router,
        Method::POST,
        &uri,
        Some(json!({ "body": "valid" })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // Immediately (inside the cooldown window) an invalid post: the 400 must
    // win over any rate-limit answer.
    let (status, _body) = request(
        &router,
        Method::POST,
        &uri,
        Some(json!({ "body": "" })),
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the 400 must win over the rate limit"
    );

    // Let the cooldown window elapse, then a valid post — it must pass (the
    // invalid post consumed no budget).
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let (status, _body) = request(
        &router,
        Method::POST,
        &uri,
        Some(json!({ "body": "valid again" })),
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "the 400 consumed no budget — this post lands at 2/2"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn discussion_rate_limit_keys_are_seeded() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let cooldown: Option<i32> = sqlx::query_scalar(
        "SELECT value FROM rate_limit_configs WHERE key = 'discussion_comment_cooldown_sec'",
    )
    .fetch_optional(&db.pool)
    .await
    .unwrap();
    let per_day: Option<i32> = sqlx::query_scalar(
        "SELECT value FROM rate_limit_configs WHERE key = 'discussion_comment_per_day'",
    )
    .fetch_optional(&db.pool)
    .await
    .unwrap();
    assert_eq!(cooldown, Some(30), "the cooldown key seeds 30 s");
    assert_eq!(per_day, Some(50), "the daily-cap key seeds 50");

    db.cleanup().await;
}

// ---------------------------------------------------------------- reports

#[tokio::test]
async fn report_flow_rules() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (author_token, author_handle, _) = register_user(&db).await;
    let (reporter_token, _, _) = register_user(&db).await;
    let (other_token, _, _) = register_user(&db).await;
    // A distinct poster for the deleted-comment probe (the per-user cooldown
    // is not under test here — it has its own tests — so every successful
    // post comes from a user who has not posted yet).
    let (deleter_token, _, _) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &author_token, "Reports").await;
    let (_slug2, _id2) = create_published_statement(&db, &other_token, "Other").await;

    let (c1, _) = post_comment(
        &router,
        &slug,
        &author_token,
        json!({ "body": "report me" }),
    )
    .await;
    let report_uri = |comment: &str| format!("/api/statements/{slug}/comments/{comment}/report");

    // A report (auth; reason) → 201.
    let (status, body) = request(
        &router,
        Method::POST,
        &report_uri(&c1),
        Some(json!({ "reason": "spam" })),
        Some(&reporter_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "report: {body}");
    assert_eq!(body["status"], "pending");
    assert_eq!(body["reason"], "spam");
    assert_eq!(
        body["comment_author_handle"], author_handle,
        "the queue payload names the comment's author"
    );

    // UNIQUE per (comment, reporter): a duplicate → 409.
    let (status, body) = request(
        &router,
        Method::POST,
        &report_uri(&c1),
        Some(json!({ "reason": "spam again" })),
        Some(&reporter_token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "duplicate report: {body}");

    // Self-report → 400.
    let (status, body) = request(
        &router,
        Method::POST,
        &report_uri(&c1),
        Some(json!({ "reason": "my own" })),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "self-report: {body}");

    // Empty / over-cap reasons → 400.
    let (status, _body) = request(
        &router,
        Method::POST,
        &report_uri(&c1),
        Some(json!({ "reason": "   " })),
        Some(&other_token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "empty reason must 400");

    let over = "x".repeat(2001);
    let (status, _body) = request(
        &router,
        Method::POST,
        &report_uri(&c1),
        Some(json!({ "reason": over })),
        Some(&other_token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "2001 chars must 400");

    // Unauthenticated → 401.
    let (status, _body) = request(
        &router,
        Method::POST,
        &report_uri(&c1),
        Some(json!({ "reason": "anon" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Non-existent comment → 404.
    let (status, _body) = request(
        &router,
        Method::POST,
        &format!("/api/statements/{slug}/comments/{}/report", Uuid::new_v4()),
        Some(json!({ "reason": "ghost" })),
        Some(&reporter_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A comment from ANOTHER statement → 404 (via this statement's path).
    let (c_other, _) = post_comment(
        &router,
        &_slug2,
        &other_token,
        json!({ "body": "elsewhere" }),
    )
    .await;
    let (status, _body) = request(
        &router,
        Method::POST,
        &report_uri(&c_other),
        Some(json!({ "reason": "cross" })),
        Some(&reporter_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a cross-statement comment must 404"
    );

    // Reporting a SOFT-DELETED comment → 400 (nothing to report).
    let (c_del, _) =
        post_comment(&router, &slug, &deleter_token, json!({ "body": "doomed" })).await;
    let (status, _body) = request(
        &router,
        Method::DELETE,
        &format!("/api/statements/{slug}/comments/{c_del}"),
        None,
        Some(&deleter_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = request(
        &router,
        Method::POST,
        &report_uri(&c_del),
        Some(json!({ "reason": "late" })),
        Some(&reporter_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a deleted comment has nothing to report: {body}"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn report_on_closed_statement_follows_visibility() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (owner_token, _, _) = register_user(&db).await;
    let (commenter_token, _, _) = register_user(&db).await;
    let (stranger_token, _, _) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &owner_token, "Closed reports").await;

    let (c1, _) = post_comment(
        &router,
        &slug,
        &commenter_token,
        json!({ "body": "before the takedown" }),
    )
    .await;
    close_statement(&db, id).await;

    // The OWNER can still report on their closed statement's discussion.
    let (status, _body) = request(
        &router,
        Method::POST,
        &format!("/api/statements/{slug}/comments/{c1}/report"),
        Some(json!({ "reason": "abuse" })),
        Some(&owner_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "owner reports on closed");

    // A STRANGER gets the 404 (the discussion is invisible to them).
    let (status, _body) = request(
        &router,
        Method::POST,
        &format!("/api/statements/{slug}/comments/{c1}/report"),
        Some(json!({ "reason": "abuse" })),
        Some(&stranger_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a stranger cannot report an invisible discussion"
    );

    db.cleanup().await;
}

// ---------------------------------------------------------------- admin queue

#[tokio::test]
async fn queue_authz_and_filters() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (author_token, _, _) = register_user(&db).await;
    let (reporter_token, _, _) = register_user(&db).await;
    // A distinct poster for the second comment (the per-user cooldown is not
    // under test here — it has its own tests).
    let (second_commenter_token, _, _) = register_user(&db).await;
    let moderator_handle = register_moderator(&db).await;
    let moderator_token = token_for(&db, &moderator_handle).await;
    let (slug, _id) = create_published_statement(&db, &author_token, "Queue").await;
    let (c1, _) = post_comment(&router, &slug, &author_token, json!({ "body": "q1" })).await;
    let (c2, _) = post_comment(
        &router,
        &slug,
        &second_commenter_token,
        json!({ "body": "q2" }),
    )
    .await;

    // Two pending reports (two reporters — UNIQUE per user).
    let (r1_token, _, _) = register_user(&db).await;
    let (r2_token, _, _) = register_user(&db).await;
    request(
        &router,
        Method::POST,
        &format!("/api/statements/{slug}/comments/{c1}/report"),
        Some(json!({ "reason": "first" })),
        Some(&r1_token),
    )
    .await;
    request(
        &router,
        Method::POST,
        &format!("/api/statements/{slug}/comments/{c2}/report"),
        Some(json!({ "reason": "second" })),
        Some(&r2_token),
    )
    .await;

    // Unauthenticated → 401; a plain user → 403 (the Phase 18 role gate).
    let (status, _body) = request(
        &router,
        Method::GET,
        "/api/admin/comment-reports",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _body) = request(
        &router,
        Method::GET,
        "/api/admin/comment-reports",
        None,
        Some(&reporter_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a plain user must 403");

    // Moderator + admin → 200; the default filter is pending.
    let (status, body) = request(
        &router,
        Method::GET,
        "/api/admin/comment-reports",
        None,
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "moderator queue: {body}");
    assert_eq!(body["total"], 2);
    let items = body["items"].as_array().unwrap();
    // Oldest first (the FIFO queue — documented). RFC3339 timestamps sort
    // lexicographically.
    let first_at = items[0]["created_at"].as_str().unwrap();
    let second_at = items[1]["created_at"].as_str().unwrap();
    assert!(first_at <= second_at, "the queue is oldest-first");
    // The queue carries the comment + reporter + reason + statement.
    assert_eq!(items[0]["comment_body"], "q1");
    assert_eq!(items[0]["reason"], "first");
    assert_eq!(items[0]["statement_slug"], slug);
    assert!(!items[0]["reporter_handle"].as_str().unwrap().is_empty());

    let (status, body) = request(
        &router,
        Method::GET,
        "/api/admin/comment-reports?status=all",
        None,
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 2);

    // An invalid status → 400 naming the vocabulary.
    let (status, _body) = request(
        &router,
        Method::GET,
        "/api/admin/comment-reports?status=bogus",
        None,
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Action one report (resolve) → the pending count drops, resolved shows it.
    let report_id = items[0]["id"].as_str().unwrap().to_string();
    let (status, _body) = request(
        &router,
        Method::POST,
        &format!("/api/admin/comment-reports/{report_id}/resolve"),
        Some(json!({ "action": "resolve" })),
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = request(
        &router,
        Method::GET,
        "/api/admin/comment-reports",
        None,
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 1, "one pending left");
    let (status, body) = request(
        &router,
        Method::GET,
        "/api/admin/comment-reports?status=resolved",
        None,
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 1);
    assert_eq!(body["items"][0]["status"], "resolved");

    db.cleanup().await;
}

#[tokio::test]
async fn resolve_upholds_the_comment_and_audits() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (author_token, _, _) = register_user(&db).await;
    let (reporter_token, _, _) = register_user(&db).await;
    // A distinct poster for the second comment (the invalid-action probe —
    // the per-user cooldown is not under test here; it has its own tests).
    let (second_commenter_token, _, _) = register_user(&db).await;
    let moderator_handle = register_moderator(&db).await;
    let moderator_token = token_for(&db, &moderator_handle).await;
    let (slug, _id) = create_published_statement(&db, &author_token, "Resolve").await;
    let (c1, _) = post_comment(&router, &slug, &author_token, json!({ "body": "abusive" })).await;

    let (_, report) = request(
        &router,
        Method::POST,
        &format!("/api/statements/{slug}/comments/{c1}/report"),
        Some(json!({ "reason": "abuse" })),
        Some(&reporter_token),
    )
    .await;
    let report_id = report["id"].as_str().unwrap().to_string();

    // Resolve (upheld): the comment is soft-deleted + the report resolved.
    let (status, body) = request(
        &router,
        Method::POST,
        &format!("/api/admin/comment-reports/{report_id}/resolve"),
        Some(json!({ "action": "resolve" })),
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "resolve: {body}");
    assert_eq!(body["status"], "resolved");
    assert_eq!(body["resolved_by_handle"], moderator_handle);
    assert!(!body["resolved_at"].is_null());

    // The comment is retracted in the thread (body null, deleted_by = the
    // moderator) — and the row stays.
    let (status, body) = request(
        &router,
        Method::GET,
        &format!("/api/statements/{slug}/comments"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let item = &body["items"][0];
    assert_eq!(item["comment"]["body"], Value::Null);
    assert_eq!(item["comment"]["deleted_by_handle"], moderator_handle);

    // The audit event (the Phase 10/18 pattern).
    let audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_events WHERE action = 'comment_report_resolved' \
         AND target_type = 'comment_report' AND target_id = $1",
    )
    .bind(Uuid::parse_str(&report_id).unwrap())
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(audit_count, 1, "the resolve is audited");

    // Acting again → 409 (pending-only).
    let (status, _body) = request(
        &router,
        Method::POST,
        &format!("/api/admin/comment-reports/{report_id}/resolve"),
        Some(json!({ "action": "resolve" })),
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // An invalid action → 400 (a fresh comment + report for the probe — the
    // first one is resolved above).
    let (c2, _) = post_comment(
        &router,
        &slug,
        &second_commenter_token,
        json!({ "body": "more" }),
    )
    .await;
    let (_, report2) = request(
        &router,
        Method::POST,
        &format!("/api/statements/{slug}/comments/{c2}/report"),
        Some(json!({ "reason": "y" })),
        Some(&reporter_token),
    )
    .await;
    let report2_id = report2["id"].as_str().unwrap().to_string();
    let (status, body) = request(
        &router,
        Method::POST,
        &format!("/api/admin/comment-reports/{report2_id}/resolve"),
        Some(json!({ "action": "banana" })),
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "invalid action: {body}");

    db.cleanup().await;
}

#[tokio::test]
async fn dismiss_keeps_the_comment_and_audits() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (author_token, _, _) = register_user(&db).await;
    let (reporter_token, _, _) = register_user(&db).await;
    let admin_handle = register_admin(&db).await;
    let admin_token = token_for(&db, &admin_handle).await;
    let (slug, _id) = create_published_statement(&db, &author_token, "Dismiss").await;
    let (c1, _) = post_comment(&router, &slug, &author_token, json!({ "body": "innocent" })).await;

    let (_, report) = request(
        &router,
        Method::POST,
        &format!("/api/statements/{slug}/comments/{c1}/report"),
        Some(json!({ "reason": "false alarm" })),
        Some(&reporter_token),
    )
    .await;
    let report_id = report["id"].as_str().unwrap().to_string();

    // Dismiss (rejected): the comment STAYS, the report is dismissed.
    let (status, body) = request(
        &router,
        Method::POST,
        &format!("/api/admin/comment-reports/{report_id}/resolve"),
        Some(json!({ "action": "dismiss" })),
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "dismiss: {body}");
    assert_eq!(body["status"], "dismissed");
    assert_eq!(body["resolved_by_handle"], admin_handle);

    let (status, body) = request(
        &router,
        Method::GET,
        &format!("/api/statements/{slug}/comments"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["items"][0]["comment"]["body"], "innocent",
        "a dismissed report leaves the comment up"
    );

    let audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_events WHERE action = 'comment_report_dismissed' \
         AND target_type = 'comment_report' AND target_id = $1",
    )
    .bind(Uuid::parse_str(&report_id).unwrap())
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(audit_count, 1, "the dismiss is audited");

    db.cleanup().await;
}

#[tokio::test]
async fn resolve_tolerates_an_already_deleted_comment() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let router = app(&db);
    let (author_token, _, _) = register_user(&db).await;
    let (reporter_token, _, _) = register_user(&db).await;
    let moderator_token = token_for(&db, &register_moderator(&db).await).await;
    let (slug, _id) = create_published_statement(&db, &author_token, "Already gone").await;
    let (c1, _) = post_comment(
        &router,
        &slug,
        &author_token,
        json!({ "body": "retracted" }),
    )
    .await;

    let (_, report) = request(
        &router,
        Method::POST,
        &format!("/api/statements/{slug}/comments/{c1}/report"),
        Some(json!({ "reason": "spam" })),
        Some(&reporter_token),
    )
    .await;
    let report_id = report["id"].as_str().unwrap().to_string();

    // The author deletes their own comment AFTER the report...
    let (status, _body) = request(
        &router,
        Method::DELETE,
        &format!("/api/statements/{slug}/comments/{c1}"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // ...resolving still succeeds (the soft-delete is a no-op; the report
    // closes — documented).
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
        "resolve over a deleted comment: {body}"
    );
    assert_eq!(body["status"], "resolved");
    assert_eq!(body["comment_body"], Value::Null, "still retracted");

    db.cleanup().await;
}
