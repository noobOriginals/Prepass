//! Phase 18 — moderation & statement lifecycle integration tests.
//!
//! Covers: the author unpublish lever (published → draft, curation
//! untouched, republish), the admin/moderator statement tooling (list with
//! escaped title search + lifecycle filter, close/reopen with audit events),
//! the closed visibility rules (browse, public detail owner-only, new
//! submissions 409, reference solutions hidden, owner results access kept),
//! the approve-on-unpublished/closed 409s (reject stays open), and the
//! Phase 17 demote-rule revisit for the new draft+curated+approved state.
//!
//! Reviewer additions (kept in-tree): the publish closed-guard ORDER
//! ("moderator must reopen", not "already published"), close/reopen on a
//! DRAFT restoring the prior state, and the best-effort auth on the public
//! detail (malformed/stale tokens 404 closed statements — never 401).
//!
//! Closed representation under test: closed = `closed_at IS NOT NULL`; the
//! statement KEEPS `status = 'published'` (no new enum value, no migration).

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
        // No Redis in these tests: the close/approve/reject paths never
        // enqueue, and the submit-closed test 409s before any enqueue.
        redis_url: String::new(),
        redis_queue: "prepass:judge".to_string(),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-moderation-test-{}", Uuid::new_v4()))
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
    app: Router,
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
    let response = app.oneshot(request).await.unwrap();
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

/// Register a fresh user and return (token, handle).
async fn register_user(db: &TestDb) -> (String, String) {
    let handle = unique_handle();
    let (status, body) = request(
        app(db),
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": unique_email(), "password": "password123", "handle": handle })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "register failed: {body}");
    (body["token"].as_str().unwrap().to_string(), handle)
}

/// Register a user directly in a given role (mirrors tests/admin.rs).
async fn register_user_with_role(db: &TestDb, role: &str) -> (String, String) {
    let (token, handle) = register_user(db).await;
    let id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE handle = $1")
        .bind(&handle)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE users SET role = $1::user_role WHERE id = $2")
        .bind(role)
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap();
    (token, handle)
}

/// A minimal valid stdin-mode statement body with one example + one hidden subtask.
/// The title carries a unique suffix — Phase 20's quality lint BLOCKS
/// publishing a statement whose title duplicates an existing one
/// (case-insensitive), and several tests publish two statements in one DB.
fn valid_statement_body() -> Value {
    json!({
        "title": format!(
            "Add two numbers-{}",
            &Uuid::new_v4().simple().to_string()[..8]
        ),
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

async fn create_statement(db: &TestDb, token: &str, body: Value) -> (StatusCode, Value) {
    request(
        app(db),
        Method::POST,
        "/api/statements",
        Some(body),
        Some(token),
    )
    .await
}

async fn publish_statement(db: &TestDb, token: &str, slug: &str) -> (StatusCode, Value) {
    request(
        app(db),
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(token),
    )
    .await
}

async fn unpublish_statement(db: &TestDb, token: &str, slug: &str) -> (StatusCode, Value) {
    request(
        app(db),
        Method::POST,
        &format!("/api/author/statements/{slug}/unpublish"),
        None,
        Some(token),
    )
    .await
}

async fn put_statement(db: &TestDb, token: &str, slug: &str, body: Value) -> (StatusCode, Value) {
    request(
        app(db),
        Method::PUT,
        &format!("/api/author/statements/{slug}"),
        Some(body),
        Some(token),
    )
    .await
}

/// Create + publish a statement; returns (slug, statement row id).
async fn create_published_statement(db: &TestDb, token: &str) -> (String, Uuid) {
    let (status, body) = create_statement(db, token, valid_statement_body()).await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let slug = body["slug"].as_str().unwrap().to_string();
    let (status, _) = publish_statement(db, token, &slug).await;
    assert_eq!(status, StatusCode::OK, "publish failed");
    let id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    (slug, id)
}

/// Insert a pending curation request directly (bypassing the queue — the
/// worker owns the auto-check; mirrors tests/curation.rs) and flip the
/// statement to pending.
async fn seed_pending_request(db: &TestDb, statement_id: Uuid, passed: Option<bool>) -> Uuid {
    let submitter_id: Uuid = sqlx::query_scalar("SELECT author_id FROM statements WHERE id = $1")
        .bind(statement_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let request_id: Uuid = sqlx::query_scalar(
        "INSERT INTO curation_requests (statement_id, submitter_id, decision, reference_solution_passed) \
         VALUES ($1, $2, 'pending', $3) RETURNING id",
    )
    .bind(statement_id)
    .bind(submitter_id)
    .bind(passed)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE statements SET curation_status = 'pending' WHERE id = $1")
        .bind(statement_id)
        .execute(&db.pool)
        .await
        .unwrap();
    request_id
}

async fn close_statement(db: &TestDb, token: &str, id: Uuid, reason: Value) -> (StatusCode, Value) {
    request(
        app(db),
        Method::POST,
        &format!("/api/admin/statements/{id}/close"),
        Some(reason),
        Some(token),
    )
    .await
}

async fn reopen_statement(db: &TestDb, token: &str, id: Uuid) -> (StatusCode, Value) {
    request(
        app(db),
        Method::POST,
        &format!("/api/admin/statements/{id}/reopen"),
        None,
        Some(token),
    )
    .await
}

/// A multipart body carrying the single field `file` (mirrors
/// tests/submissions.rs — the closed-submit 409 fires before parsing, but
/// the extractor still needs a well-formed body).
fn multipart_file(filename: &str, content: &[u8]) -> (String, Vec<u8>) {
    let boundary = format!("----prepasstest-{:032x}", Uuid::new_v4().as_u128());
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(content);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn submit_multipart(
    db: &TestDb,
    slug: &str,
    token: &str,
    filename: &str,
    content: &[u8],
) -> (StatusCode, Value) {
    let (content_type, body) = multipart_file(filename, content);
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/statements/{slug}/submissions"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .unwrap();
    let response = app(db).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

/// Row shape of the statement_closed audit-event query.
type AuditCloseRow = (Option<Uuid>, String, Option<String>, Option<Uuid>, Value);

/// (status, curation_status, category) of a statement row.
async fn statement_curation(db: &TestDb, slug: &str) -> (String, String, String) {
    sqlx::query_as::<_, (String, String, String)>(
        "SELECT status::text, curation_status::text, category::text FROM statements WHERE slug = $1",
    )
    .bind(slug)
    .fetch_one(&db.pool)
    .await
    .unwrap()
}

// ---------------------------------------------------------------- authz matrix

#[tokio::test]
async fn moderator_can_list_close_and_reopen_statements() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _author) = register_user(&db).await;
    let (mod_token, mod_handle) = register_user_with_role(&db, "moderator").await;

    let (slug, id) = create_published_statement(&db, &author_token).await;

    // List: the statement is visible to the moderator.
    let (status, list) = request(
        app(&db),
        Method::GET,
        "/api/admin/statements",
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "list failed: {list}");
    assert_eq!(list["total"], 1);
    let row = &list["items"][0];
    assert_eq!(row["id"], id.to_string());
    assert_eq!(row["slug"], slug);
    assert_eq!(row["status"], "published");
    assert_eq!(row["closed_at"], Value::Null);
    assert_eq!(row["submission_count"], 0);

    // Close: fields + response shape.
    let (status, closed) =
        close_statement(&db, &mod_token, id, json!({ "reason": "test takedown" })).await;
    assert_eq!(status, StatusCode::OK, "close failed: {closed}");
    assert_eq!(closed["closed_reason"], "test takedown");
    assert_eq!(closed["closed_by_handle"], mod_handle);
    assert!(!closed["closed_at"].is_null());

    // Reopen: fields cleared.
    let (status, reopened) = reopen_statement(&db, &mod_token, id).await;
    assert_eq!(status, StatusCode::OK, "reopen failed: {reopened}");
    assert_eq!(reopened["closed_at"], Value::Null);
    assert_eq!(reopened["closed_reason"], Value::Null);
    assert_eq!(reopened["closed_by_handle"], Value::Null);

    db.cleanup().await;
}

#[tokio::test]
async fn plain_user_is_forbidden_on_all_statement_tools() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _author) = register_user(&db).await;
    let (_slug, _id) = create_published_statement(&db, &author_token).await;
    let (user_token, _user) = register_user_with_role(&db, "user").await;

    let (status, _) = request(
        app(&db),
        Method::GET,
        "/api/admin/statements",
        None,
        Some(&user_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Close/reopen authz fires before the existence check — a random id is
    // still a 403 for a plain user (and the real one would be too).
    let (status, _) =
        close_statement(&db, &user_token, Uuid::new_v4(), json!({ "reason": "x" })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = reopen_statement(&db, &user_token, Uuid::new_v4()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // And no token at all: 401 on every one.
    let (status, _) = request(app(&db), Method::GET, "/api/admin/statements", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    db.cleanup().await;
}

#[tokio::test]
async fn curators_do_not_get_the_statement_tools() {
    // "Moderator gets exactly these tools + nothing else new" — the flip
    // side: curators are NOT in the allow set (oversight stays with
    // admins/moderators; curators keep the curation inbox).
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _author) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let (curator_token, _curator) = register_user_with_role(&db, "curator").await;

    let (status, _) = request(
        app(&db),
        Method::GET,
        "/api/admin/statements",
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = close_statement(&db, &curator_token, id, json!({ "reason": "x" })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = reopen_statement(&db, &curator_token, id).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    db.cleanup().await;
}

#[tokio::test]
async fn unpublish_is_owner_only() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (owner_token, _owner) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &owner_token).await;
    let (other_token, _other) = register_user(&db).await;

    // Non-owner: 404 — the same existence-hiding convention as every other
    // author endpoint (publish/delete/edit/get all 404 for non-owners).
    let (status, _) = unpublish_statement(&db, &other_token, &slug).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Owner: fine.
    let (status, body) = unpublish_statement(&db, &owner_token, &slug).await;
    assert_eq!(status, StatusCode::OK, "owner unpublish failed: {body}");
    assert_eq!(body["status"], "draft");

    db.cleanup().await;
}

// ---------------------------------------------------------------- unpublish

#[tokio::test]
async fn unpublish_moves_published_to_draft_and_keeps_pending_curation() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &token).await;
    let request_id = seed_pending_request(&db, id, None).await;

    let (status, body) = unpublish_statement(&db, &token, &slug).await;
    assert_eq!(status, StatusCode::OK, "unpublish failed: {body}");
    assert_eq!(body["status"], "draft");
    // Curation untouched: the statement stays pending ...
    assert_eq!(body["curation_status"], "pending");

    let (db_status, db_curation, _category) = statement_curation(&db, &slug).await;
    assert_eq!(db_status, "draft");
    assert_eq!(db_curation, "pending");

    // ... and the pending request survives (decision still pending).
    let decision: String =
        sqlx::query_scalar("SELECT decision::text FROM curation_requests WHERE id = $1")
            .bind(request_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(decision, "pending");

    db.cleanup().await;
}

#[tokio::test]
async fn unpublish_keeps_curated_approved_curation_fields() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &token).await;
    // Simulate a curator approval (the approve flow sets both fields).
    sqlx::query(
        "UPDATE statements SET category = 'curated', curation_status = 'approved' WHERE id = $1",
    )
    .bind(id)
    .execute(&db.pool)
    .await
    .unwrap();

    let (status, body) = unpublish_statement(&db, &token, &slug).await;
    assert_eq!(status, StatusCode::OK, "unpublish failed: {body}");
    assert_eq!(body["status"], "draft");
    assert_eq!(body["category"], "curated");
    assert_eq!(body["curation_status"], "approved");

    let (db_status, db_curation, db_category) = statement_curation(&db, &slug).await;
    assert_eq!(db_status, "draft");
    assert_eq!(db_curation, "approved");
    assert_eq!(db_category, "curated");

    db.cleanup().await;
}

#[tokio::test]
async fn unpublish_conflicts_on_draft_and_closed() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _author) = register_user(&db).await;
    let (admin_token, _admin) = register_user_with_role(&db, "admin").await;

    // Already a draft: nothing to unpublish.
    let (status, created) = create_statement(&db, &author_token, valid_statement_body()).await;
    assert_eq!(status, StatusCode::CREATED);
    let draft_slug = created["slug"].as_str().unwrap().to_string();
    let (status, body) = unpublish_statement(&db, &author_token, &draft_slug).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("not published"));

    // Closed: a moderator decision — the author cannot unpublish it.
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let (status, _) = close_statement(&db, &admin_token, id, json!({ "reason": "takedown" })).await;
    assert_eq!(status, StatusCode::OK);
    // The closed statement's slug:
    let closed_slug: String = sqlx::query_scalar("SELECT slug FROM statements WHERE id = $1")
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let (status, body) = unpublish_statement(&db, &author_token, &closed_slug).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("closed"));

    db.cleanup().await;
}

#[tokio::test]
async fn republish_after_unpublish_restores_published() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &token).await;

    let (status, _) = unpublish_statement(&db, &token, &slug).await;
    assert_eq!(status, StatusCode::OK);

    // Gone from browse while unpublished ...
    let (status, browse) = request(app(&db), Method::GET, "/api/statements", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(browse["total"], 0);

    // ... and the existing publish endpoint republishes it (draft → published).
    let (status, body) = publish_statement(&db, &token, &slug).await;
    assert_eq!(status, StatusCode::OK, "republish failed: {body}");
    assert_eq!(body["status"], "published");

    let (status, browse) = request(app(&db), Method::GET, "/api/statements", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(browse["total"], 1);
    assert_eq!(browse["items"][0]["slug"], slug);

    db.cleanup().await;
}

// ---------------------------------------------------------------- close / reopen

#[tokio::test]
async fn close_sets_fields_and_reopen_clears_them_with_audit_events() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _author) = register_user(&db).await;
    let (mod_token, mod_handle) = register_user_with_role(&db, "moderator").await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;

    let mod_id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE handle = $1")
        .bind(&mod_handle)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    // Close — the statement KEEPS status = 'published' (closed is
    // represented by closed_at, not by a status transition).
    let (status, closed) = close_statement(
        &db,
        &mod_token,
        id,
        json!({ "reason": "  violates the content policy  " }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "close failed: {closed}");
    assert_eq!(closed["status"], "published");
    // The reason is trimmed before it is stored.
    assert_eq!(closed["closed_reason"], "violates the content policy");
    assert!(!closed["closed_at"].is_null());

    let (db_status, closed_at, closed_reason, closed_by): (
        String,
        Option<chrono::DateTime<chrono::Utc>>,
        Option<String>,
        Option<Uuid>,
    ) = sqlx::query_as(
        "SELECT status::text, closed_at, closed_reason, closed_by FROM statements WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(db_status, "published");
    assert!(closed_at.is_some());
    assert_eq!(
        closed_reason.as_deref(),
        Some("violates the content policy")
    );
    assert_eq!(closed_by, Some(mod_id));

    // Audit event: actor, action, target, detail (Phase 10 pattern).
    let audit: Option<AuditCloseRow> = sqlx::query_as(
        "SELECT actor_id, action, target_type, target_id, detail FROM audit_events \
         WHERE target_id = $1 AND action = 'statement_closed'",
    )
    .bind(id)
    .fetch_optional(&db.pool)
    .await
    .unwrap();
    let (actor_id, action, target_type, target_id, detail) = audit.expect("close audit event");
    assert_eq!(actor_id, Some(mod_id));
    assert_eq!(action, "statement_closed");
    assert_eq!(target_type.as_deref(), Some("statement"));
    assert_eq!(target_id, Some(id));
    assert_eq!(detail["reason"], "violates the content policy");

    // Reopen — fields cleared, audit records the reason that was cleared.
    let (status, reopened) = reopen_statement(&db, &mod_token, id).await;
    assert_eq!(status, StatusCode::OK, "reopen failed: {reopened}");
    assert!(reopened["closed_at"].is_null());
    assert!(reopened["closed_reason"].is_null());
    assert_eq!(reopened["status"], "published");

    let (db_status, closed_at, closed_reason, closed_by): (
        String,
        Option<chrono::DateTime<chrono::Utc>>,
        Option<String>,
        Option<Uuid>,
    ) = sqlx::query_as(
        "SELECT status::text, closed_at, closed_reason, closed_by FROM statements WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(db_status, "published");
    assert!(closed_at.is_none());
    assert!(closed_reason.is_none());
    assert!(closed_by.is_none());

    let audit: Option<(Option<Uuid>, Value)> = sqlx::query_as(
        "SELECT actor_id, detail FROM audit_events WHERE target_id = $1 AND action = 'statement_reopened'",
    )
    .bind(id)
    .fetch_optional(&db.pool)
    .await
    .unwrap();
    let (actor_id, detail) = audit.expect("reopen audit event");
    assert_eq!(actor_id, Some(mod_id));
    assert_eq!(detail["closed_reason"], "violates the content policy");

    db.cleanup().await;
}

#[tokio::test]
async fn close_requires_a_non_empty_bounded_reason() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _author) = register_user(&db).await;
    let (admin_token, _admin) = register_user_with_role(&db, "admin").await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;

    // Missing / null / empty / whitespace-only reasons → 400.
    for body in [
        json!({}),
        json!({ "reason": null }),
        json!({ "reason": "" }),
        json!({ "reason": "   " }),
    ] {
        let debug = body.to_string();
        let (status, _) = close_statement(&db, &admin_token, id, body).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "body {debug} should be rejected"
        );
    }
    // Over the cap → 400.
    let long = "x".repeat(501);
    let (status, _) = close_statement(&db, &admin_token, id, json!({ "reason": long })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Exactly at the cap is fine (500 chars).
    let ok = "x".repeat(500);
    let (status, _) = close_statement(&db, &admin_token, id, json!({ "reason": ok })).await;
    assert_eq!(status, StatusCode::OK);

    db.cleanup().await;
}

#[tokio::test]
async fn close_reopen_conflicts_and_missing_statements() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _author) = register_user(&db).await;
    let (admin_token, _admin) = register_user_with_role(&db, "admin").await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;

    // Reopen on an open statement → 409.
    let (status, body) = reopen_statement(&db, &admin_token, id).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("not closed"));

    // Close twice → 409 the second time.
    let (status, _) = close_statement(&db, &admin_token, id, json!({ "reason": "first" })).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) =
        close_statement(&db, &admin_token, id, json!({ "reason": "second" })).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("already closed"));

    // Unknown statement → 404 (authz first, so a plain user would 403).
    let missing = Uuid::new_v4();
    let (status, _) = close_statement(&db, &admin_token, missing, json!({ "reason": "x" })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = reopen_statement(&db, &admin_token, missing).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

// ---------------------------------------------------------------- admin list

#[tokio::test]
async fn admin_list_searches_titles_with_escaped_ilike_and_filters_by_status() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let (mod_token, _mod_handle) = register_user_with_role(&db, "moderator").await;

    // Three statements exercising the search/filter surface: a title with
    // LIKE meta-characters, a plain published one, and a draft.
    let mut meta_body = valid_statement_body();
    meta_body["title"] = json!("100% correct_under_score");
    let (status, created) = create_statement(&db, &token, meta_body).await;
    assert_eq!(status, StatusCode::CREATED);
    let meta_slug = created["slug"].as_str().unwrap().to_string();

    let mut plain_body = valid_statement_body();
    plain_body["title"] = json!("Plain problem");
    let (status, created) = create_statement(&db, &token, plain_body).await;
    assert_eq!(status, StatusCode::CREATED);
    let plain_slug = created["slug"].as_str().unwrap().to_string();
    publish_statement(&db, &token, &plain_slug).await;

    let mut draft_body = valid_statement_body();
    draft_body["title"] = json!("Draft only");
    let (status, _created) = create_statement(&db, &token, draft_body).await;
    assert_eq!(status, StatusCode::CREATED);

    // Close the meta statement (published? it is a draft — close works on
    // any status; the close fields are status-independent).
    let meta_id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(&meta_slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let (status, _) =
        close_statement(&db, &mod_token, meta_id, json!({ "reason": "testing" })).await;
    assert_eq!(status, StatusCode::OK);

    // Unfiltered: all three.
    let (status, list) = request(
        app(&db),
        Method::GET,
        "/api/admin/statements",
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["total"], 3);

    // Case-insensitive title search.
    let (status, list) = request(
        app(&db),
        Method::GET,
        "/api/admin/statements?q=PLAIN",
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["total"], 1);
    assert_eq!(list["items"][0]["slug"], plain_slug);

    // Escaping: an unescaped `_` would be a single-char wildcard matching
    // every title; escaped it matches only the literal `_` title.
    let (status, list) = request(
        app(&db),
        Method::GET,
        "/api/admin/statements?q=_",
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["total"], 1);
    assert_eq!(list["items"][0]["slug"], meta_slug);

    // `%` is escaped too — a literal percent sign, not "match anything".
    let (status, list) = request(
        app(&db),
        Method::GET,
        "/api/admin/statements?q=100%25",
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["total"], 1);

    // Status filters (closed cuts across the status column).
    let (status, list) = request(
        app(&db),
        Method::GET,
        "/api/admin/statements?status=closed",
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["total"], 1);
    assert_eq!(list["items"][0]["slug"], meta_slug);
    assert!(!list["items"][0]["closed_at"].is_null());
    assert_eq!(list["items"][0]["closed_reason"], "testing");

    let (status, list) = request(
        app(&db),
        Method::GET,
        "/api/admin/statements?status=published",
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["total"], 1);
    assert_eq!(list["items"][0]["slug"], plain_slug);

    let (status, list) = request(
        app(&db),
        Method::GET,
        "/api/admin/statements?status=draft",
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["total"], 2); // the meta statement is a draft too (closed + draft)

    // Invalid filter → 400.
    let (status, _) = request(
        app(&db),
        Method::GET,
        "/api/admin/statements?status=banana",
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Pagination envelope.
    let (status, list) = request(
        app(&db),
        Method::GET,
        "/api/admin/statements?per_page=2&page=1",
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["total"], 3);
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    assert_eq!(list["page"], 1);
    assert_eq!(list["per_page"], 2);

    db.cleanup().await;
}

// ---------------------------------------------------------------- visibility

#[tokio::test]
async fn closed_statement_vanishes_from_browse_and_returns_on_reopen() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _author) = register_user(&db).await;
    let (admin_token, _admin) = register_user_with_role(&db, "admin").await;
    let (slug, id) = create_published_statement(&db, &author_token).await;

    let (status, browse) = request(app(&db), Method::GET, "/api/statements", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(browse["total"], 1);

    let (status, _) = close_statement(&db, &admin_token, id, json!({ "reason": "takedown" })).await;
    assert_eq!(status, StatusCode::OK);

    let (status, browse) = request(app(&db), Method::GET, "/api/statements", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(browse["total"], 0);

    // The author list still shows it — with the closed indication.
    let (status, mine) = request(
        app(&db),
        Method::GET,
        "/api/author/statements",
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(mine["total"], 1);
    assert!(!mine["items"][0]["closed_at"].is_null());

    let (status, _) = reopen_statement(&db, &admin_token, id).await;
    assert_eq!(status, StatusCode::OK);
    let (status, browse) = request(app(&db), Method::GET, "/api/statements", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(browse["total"], 1);
    assert_eq!(browse["items"][0]["slug"], slug);

    db.cleanup().await;
}

#[tokio::test]
async fn closed_public_detail_is_owner_only() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (owner_token, owner_handle) = register_user(&db).await;
    let (admin_token, _admin) = register_user_with_role(&db, "admin").await;
    let (slug, id) = create_published_statement(&db, &owner_token).await;
    let (other_token, _other) = register_user(&db).await;

    let (status, _) = close_statement(&db, &admin_token, id, json!({ "reason": "policy" })).await;
    assert_eq!(status, StatusCode::OK);

    // Anonymous: 404 (it vanished).
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Other user: 404 — existence is not leaked.
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        Some(&other_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Owner: 200 with the closed indication.
    let (status, detail) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        Some(&owner_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "owner detail failed: {detail}");
    // The title carries the valid_statement_body unique suffix — pin the
    // prefix, not the full string.
    assert!(detail["title"]
        .as_str()
        .unwrap()
        .starts_with("Add two numbers"));
    assert!(!detail["closed_at"].is_null());
    assert_eq!(detail["closed_reason"], "policy");
    assert_eq!(detail["author_handle"], owner_handle);

    // The owner's author view carries the same fields.
    let (status, mine) = request(
        app(&db),
        Method::GET,
        &format!("/api/author/statements/{slug}"),
        None,
        Some(&owner_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!mine["closed_at"].is_null());
    assert_eq!(mine["closed_reason"], "policy");

    db.cleanup().await;
}

#[tokio::test]
async fn closed_statement_rejects_new_submissions_with_409() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _author) = register_user(&db).await;
    let (admin_token, _admin) = register_user_with_role(&db, "admin").await;
    let (slug, id) = create_published_statement(&db, &author_token).await;

    let (status, _) = close_statement(&db, &admin_token, id, json!({ "reason": "takedown" })).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) =
        submit_multipart(&db, &slug, &author_token, "solution.py", b"print(1)\n").await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("statement is closed"));

    // No submission row was created.
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM submissions WHERE statement_id = $1")
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);

    db.cleanup().await;
}

#[tokio::test]
async fn owner_keeps_results_access_while_closed() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (owner_token, _owner) = register_user(&db).await;
    let (admin_token, _admin) = register_user_with_role(&db, "admin").await;
    let (slug, id) = create_published_statement(&db, &owner_token).await;
    let owner_id: Uuid = sqlx::query_scalar("SELECT author_id FROM statements WHERE id = $1")
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    // A scored submission (seeded directly — judging itself is the worker's
    // contract, already covered elsewhere).
    let submission_id: Uuid = sqlx::query_scalar(
        "INSERT INTO submissions (statement_id, user_id, language, source_file, status) \
         VALUES ($1, $2, 'python', 'submissions/seed/source.py', 'scored') RETURNING id",
    )
    .bind(id)
    .bind(owner_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();

    let (status, _) = close_statement(&db, &admin_token, id, json!({ "reason": "takedown" })).await;
    assert_eq!(status, StatusCode::OK);

    // The owner's results endpoint keeps working — and carries the closed
    // fields so the results page can render its banner.
    let (status, detail) = request(
        app(&db),
        Method::GET,
        &format!("/api/submissions/{submission_id}"),
        None,
        Some(&owner_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "results failed: {detail}");
    assert!(!detail["statement"]["closed_at"].is_null());
    assert_eq!(detail["statement"]["closed_reason"], "takedown");
    assert_eq!(detail["statement"]["slug"], slug);

    // A stranger still cannot see the submission (owner-only).
    let (other_token, _other) = register_user(&db).await;
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/submissions/{submission_id}"),
        None,
        Some(&other_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

#[tokio::test]
async fn reference_solution_is_hidden_while_closed() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let (admin_token, _admin) = register_user_with_role(&db, "admin").await;

    let mut body = valid_statement_body();
    body["reference_solutions"] = json!([{ "language": "python", "source": "print(3)" }]);
    let (status, created) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = created["slug"].as_str().unwrap().to_string();
    publish_statement(&db, &token, &slug).await;

    let id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    // Open: the explicit-prompt endpoint answers.
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}/reference-solution"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = close_statement(&db, &admin_token, id, json!({ "reason": "takedown" })).await;
    assert_eq!(status, StatusCode::OK);

    // Closed: 404 — the takedown removes the public surface.
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}/reference-solution"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

// ---------------------------------------------------------------- curation interplay

#[tokio::test]
async fn approve_on_unpublished_statement_409s_then_works_after_republish() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _author) = register_user(&db).await;
    let (curator_token, _curator) = register_user_with_role(&db, "curator").await;
    let (slug, id) = create_published_statement(&db, &author_token).await;
    let request_id = seed_pending_request(&db, id, Some(true)).await;

    // The author unpublishes while the request is pending (curation is
    // deliberately untouched by unpublish).
    let (status, _) = unpublish_statement(&db, &author_token, &slug).await;
    assert_eq!(status, StatusCode::OK);

    // Approve → clear 409 naming the blocker.
    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({})),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("statement is unpublished"));
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("republish"));

    // The request is still pending and the statement untouched.
    let decision: String =
        sqlx::query_scalar("SELECT decision::text FROM curation_requests WHERE id = $1")
            .bind(request_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(decision, "pending");

    // Republish → the approve path opens again.
    let (status, _) = publish_statement(&db, &author_token, &slug).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({})),
        Some(&curator_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "approve after republish failed: {body}"
    );
    assert_eq!(body["statement"]["category"], "curated");
    assert_eq!(body["statement"]["curation_status"], "approved");

    db.cleanup().await;
}

#[tokio::test]
async fn approve_on_closed_statement_409s() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _author) = register_user(&db).await;
    let (admin_token, _admin) = register_user_with_role(&db, "admin").await;
    let (curator_token, _curator) = register_user_with_role(&db, "curator").await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let request_id = seed_pending_request(&db, id, Some(true)).await;

    let (status, _) = close_statement(&db, &admin_token, id, json!({ "reason": "takedown" })).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({})),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("statement is closed"));

    db.cleanup().await;
}

#[tokio::test]
async fn reject_still_works_on_unpublished_statements() {
    // Documented Phase 18 choice: rejection is the feedback loop closing,
    // not a public act — it must not be blocked when the author unpublished
    // the statement mid-review. (Approval is the state-changing act and IS
    // guarded.)
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _author) = register_user(&db).await;
    let (curator_token, _curator) = register_user_with_role(&db, "curator").await;
    let (slug, id) = create_published_statement(&db, &author_token).await;
    let request_id = seed_pending_request(&db, id, Some(true)).await;

    let (status, _) = unpublish_statement(&db, &author_token, &slug).await;
    assert_eq!(status, StatusCode::OK);

    // Phase 24: a rejection carries at least one FAILED checklist item (the
    // structured author feedback — "rejections must be actionable"); the
    // free-text note is the optional extra. The Phase 18 behavior under test
    // here (rejection works on an UNPUBLISHED statement) is unchanged.
    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/curation/requests/{request_id}/reject"),
        Some(json!({
            "note": "needs a clearer example",
            "checklist": {
                "clarity": { "passed": true, "note": null },
                "example_quality": { "passed": false, "note": "needs a clearer example" },
                "scorer_correctness": { "passed": null, "note": null },
                "test_coverage": { "passed": null, "note": null },
                "difficulty_fit": { "passed": null, "note": null }
            }
        })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "reject failed: {body}");
    assert_eq!(body["request"]["decision"], "rejected");

    // The statement flipped to rejected and STAYS a draft (unpublish is not
    // undone by the decision).
    let (db_status, db_curation, _category) = statement_curation(&db, &slug).await;
    assert_eq!(db_status, "draft");
    assert_eq!(db_curation, "rejected");

    db.cleanup().await;
}

#[tokio::test]
async fn curation_submit_is_rejected_while_closed() {
    // Consistency guard: a closed statement must not enter the review
    // queue — reviewers should never see a closed statement.
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _author) = register_user(&db).await;
    let (admin_token, _admin) = register_user_with_role(&db, "admin").await;
    let (slug, id) = create_published_statement(&db, &author_token).await;

    let (status, _) = close_statement(&db, &admin_token, id, json!({ "reason": "takedown" })).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("statement is closed"));

    db.cleanup().await;
}

// ---------------------------------------------------------------- demote matrix revisit

#[tokio::test]
async fn edit_still_demotes_the_draft_curated_approved_state_created_by_unpublish() {
    // Phase 17 revisit: unpublish creates draft + curated + approved (the
    // demote rule is content-based, not status-based). Editing THAT state
    // must still demote — the edit invalidates the attestation. No rule
    // change expected (or made) in Phase 18.
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &token).await;
    sqlx::query(
        "UPDATE statements SET category = 'curated', curation_status = 'approved' WHERE id = $1",
    )
    .bind(id)
    .execute(&db.pool)
    .await
    .unwrap();

    // Unpublish → the new Phase 18 state: draft + curated + approved.
    let (status, body) = unpublish_statement(&db, &token, &slug).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "draft");
    assert_eq!(body["category"], "curated");
    assert_eq!(body["curation_status"], "approved");

    // Edit → demoted (content-based rule, status-independent).
    let mut edited = valid_statement_body();
    edited["title"] = json!("Add two numbers (v2)");
    edited["subtasks"][1]["expected_output"] = json!("13\n");
    let (status, updated) = put_statement(&db, &token, &slug, edited).await;
    assert_eq!(status, StatusCode::OK, "edit failed: {updated}");
    assert_eq!(updated["status"], "draft");
    assert_eq!(updated["category"], "user_uploaded");
    assert_eq!(updated["curation_status"], "none");

    db.cleanup().await;
}

// ---------------------------------------------------------------- reviewer additions (Phase 18 review)

#[tokio::test]
async fn publish_on_a_closed_statement_409s_with_the_reopen_message() {
    // Pins the guard ORDER in publish_my_statement: a closed statement keeps
    // `status = 'published'`, so if the already-published check ran first the
    // owner would get the misleading "already published" instead of the
    // actionable "a moderator must reopen it".
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _author) = register_user(&db).await;
    let (admin_token, _admin) = register_user_with_role(&db, "admin").await;
    let (slug, id) = create_published_statement(&db, &author_token).await;

    let (status, _) = close_statement(&db, &admin_token, id, json!({ "reason": "takedown" })).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = publish_statement(&db, &author_token, &slug).await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("moderator must reopen"),
        "expected the reopen message, got: {message}"
    );
    assert!(
        !message.contains("already published"),
        "the closed guard must fire BEFORE the already-published guard, got: {message}"
    );

    // The close survived the refused publish.
    let closed_at: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT closed_at FROM statements WHERE id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert!(closed_at.is_some());

    db.cleanup().await;
}

#[tokio::test]
async fn close_and_reopen_work_on_a_draft_and_restore_the_prior_state() {
    // "Close works on any status" + reopen restores EXACTLY the prior state:
    // a closed DRAFT reopens as a draft (not published), with all three close
    // fields cleared. While closed, the draft's publish/unpublish answers the
    // closed 409 (the closed check fires before the status checks).
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _author) = register_user(&db).await;
    let (admin_token, _admin) = register_user_with_role(&db, "admin").await;

    // A draft — never published.
    let (status, created) = create_statement(&db, &author_token, valid_statement_body()).await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {created}");
    let slug = created["slug"].as_str().unwrap().to_string();
    let id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    // Close on a draft → OK, the status stays draft.
    let (status, closed) = close_statement(
        &db,
        &admin_token,
        id,
        json!({ "reason": "pre-publication takedown" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "close on a draft failed: {closed}");
    assert_eq!(closed["status"], "draft");
    assert!(!closed["closed_at"].is_null());

    // While closed: publish AND unpublish both answer the closed 409 (the
    // closed check precedes the draft/status checks in both handlers).
    let (status, body) = publish_statement(&db, &author_token, &slug).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("moderator must reopen"));
    let (status, body) = unpublish_statement(&db, &author_token, &slug).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("closed"));

    // Reopen → back to EXACTLY the prior state: draft, fields cleared.
    let (status, reopened) = reopen_statement(&db, &admin_token, id).await;
    assert_eq!(status, StatusCode::OK, "reopen failed: {reopened}");
    assert_eq!(reopened["status"], "draft");
    assert!(reopened["closed_at"].is_null());
    assert!(reopened["closed_reason"].is_null());
    assert!(reopened["closed_by_handle"].is_null());

    let (db_status, closed_at): (String, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as("SELECT status::text, closed_at FROM statements WHERE id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(db_status, "draft");
    assert!(closed_at.is_none());

    db.cleanup().await;
}

#[tokio::test]
async fn closed_detail_best_effort_auth_never_401s_public_callers() {
    // The public detail endpoint authenticates best-effort: a missing,
    // MALFORMED, or STALE (auth_version bumped) token is simply anonymous —
    // the closed statement 404s (existence hidden), never a 401/session_expired
    // on a public page. An OPEN statement is served regardless of the token.
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (owner_token, _owner) = register_user(&db).await;
    let (admin_token, _admin) = register_user_with_role(&db, "admin").await;
    let (closed_slug, closed_id) = create_published_statement(&db, &owner_token).await;
    let (open_slug, _open_id) = create_published_statement(&db, &owner_token).await;

    let (status, _) =
        close_statement(&db, &admin_token, closed_id, json!({ "reason": "policy" })).await;
    assert_eq!(status, StatusCode::OK);

    // Malformed token on the closed statement → 404 (anonymous), NOT 401.
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{closed_slug}"),
        None,
        Some("not-a-real-jwt"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Stale token (owner's auth_version bumped — a password change happened)
    // on the closed statement → 404 (anonymous), NOT 401 session_expired.
    let owner_id: Uuid = sqlx::query_scalar("SELECT author_id FROM statements WHERE id = $1")
        .bind(closed_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE users SET auth_version = auth_version + 1 WHERE id = $1")
        .bind(owner_id)
        .execute(&db.pool)
        .await
        .unwrap();
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{closed_slug}"),
        None,
        Some(&owner_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a stale token must not 401 a public page"
    );

    // The same stale token on the OWNER-only author view still 401s (that
    // endpoint is not best-effort) — the additive change touched no other
    // endpoint.
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/author/statements/{closed_slug}"),
        None,
        Some(&owner_token),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // An OPEN statement with a malformed token → 200 (best-effort auth is
    // additive: the open path never consults the token at all).
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{open_slug}"),
        None,
        Some("not-a-real-jwt"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    db.cleanup().await;
}
