//! Curation v2 integration tests (Phase 24): the comment thread, the
//! editorial checklist + structured rejection, the in-app badge's seen/new
//! mechanism, and the quality panel's data reachability (validation + lint
//! + revision diff in the reviewer scope).
//!
//! These endpoints enqueue NOTHING (no worker interaction), so the harness
//! needs no Redis at all — the router is built directly. The auto-check
//! outcome is seeded with direct SQL (the worker's job is covered by the
//! worker's own tests), the same stance as curation.rs.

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
    // No queue involved in any Phase 24 endpoint — an empty redis_url keeps
    // the config valid; nothing enqueues.
    let config = Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: TEST_SECRET.to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        redis_url: String::new(),
        redis_queue: "prepass:judge:test-curation-v2".to_string(),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-curation-v2-test-{}", Uuid::new_v4()))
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
        app(db),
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

/// Register a user and promote them to curator (direct SQL — the role
/// endpoint is Phase 7).
async fn register_curator(db: &TestDb) -> (String, String) {
    let (token, handle, _) = register_user(db).await;
    sqlx::query("UPDATE users SET role = 'curator' WHERE handle = $1")
        .bind(&handle)
        .execute(&db.pool)
        .await
        .unwrap();
    (token, handle)
}

/// Register a user and promote them to moderator (direct SQL).
async fn register_moderator(db: &TestDb) -> String {
    let (token, handle, _) = register_user(db).await;
    sqlx::query("UPDATE users SET role = 'moderator' WHERE handle = $1")
        .bind(&handle)
        .execute(&db.pool)
        .await
        .unwrap();
    token
}

/// A minimal valid stdin-mode statement body with one example + one hidden
/// subtask and one Python reference solution.
fn statement_body() -> Value {
    json!({
        "title": "Add two numbers",
        "statement_md": "Read two integers and print their sum.",
        "language": "python",
        "io_mode": "stdin",
        "reference_solutions": [
            { "language": "python", "source": "a, b = map(int, input().split())\nprint(a + b)\n" }
        ],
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
async fn create_published_statement(db: &TestDb, token: &str) -> (String, Uuid) {
    let (status, resp) = request(
        app(db),
        Method::POST,
        "/api/statements",
        Some(statement_body()),
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {resp}");
    let slug = resp["slug"].as_str().unwrap().to_string();

    let (status, _) = request(
        app(db),
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "publish failed");

    let id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    (slug, id)
}

/// Insert a pending curation request directly (bypassing the queue, which
/// is the worker's job) and return its id.
async fn insert_pending_request(
    db: &TestDb,
    statement_id: Uuid,
    submitter_id: Uuid,
    passed: Option<bool>,
) -> Uuid {
    sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO curation_requests (statement_id, submitter_id, decision, reference_solution_passed) \
         VALUES ($1, $2, 'pending', $3) RETURNING id",
    )
    .bind(statement_id)
    .bind(submitter_id)
    .bind(passed)
    .fetch_one(&db.pool)
    .await
    .unwrap()
}

async fn set_pending(db: &TestDb, statement_id: Uuid) {
    sqlx::query("UPDATE statements SET curation_status = 'pending' WHERE id = $1")
        .bind(statement_id)
        .execute(&db.pool)
        .await
        .unwrap();
}

/// Submitter user id for a statement.
async fn submitter_id(db: &TestDb, statement_id: Uuid) -> Uuid {
    sqlx::query_scalar("SELECT author_id FROM statements WHERE id = $1")
        .bind(statement_id)
        .fetch_one(&db.pool)
        .await
        .unwrap()
}

/// A fully-marked checklist (all items passed) for payload reuse.
fn all_passed_checklist() -> Value {
    json!({
        "clarity": { "passed": true, "note": null },
        "example_quality": { "passed": true, "note": null },
        "scorer_correctness": { "passed": true, "note": null },
        "test_coverage": { "passed": true, "note": null },
        "difficulty_fit": { "passed": true, "note": null }
    })
}

// ---------------------------------------------------------------- comments: scope + thread

#[tokio::test]
async fn comment_thread_both_sides() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, author_handle, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;
    let (curator_token, curator_handle) = register_curator(&db).await;

    let comments_uri = format!("/api/curation/requests/{request_id}/comments");

    // The author posts...
    let (status, body) = request(
        app(&db),
        Method::POST,
        &comments_uri,
        Some(json!({ "body": "Could you **clarify** the input bounds?" })),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    assert_eq!(body["author_handle"], author_handle);
    assert_eq!(
        body["body"], "Could you **clarify** the input bounds?",
        "the body is stored verbatim (markdown — the renderer is the XSS boundary)"
    );
    assert!(body["deleted_at"].is_null());

    // ...and sees it in their own list...
    let (status, body) = request(
        app(&db),
        Method::GET,
        &comments_uri,
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["comments"].as_array().unwrap().len(), 1);
    // The author's OWN comment is never "new" to the author.
    assert_eq!(body["new_comment_count"], 0);

    // ...the curator sees the same thread (two-way conversation)...
    let (status, body) = request(
        app(&db),
        Method::GET,
        &comments_uri,
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["comments"].as_array().unwrap().len(), 1);
    assert_eq!(body["comments"][0]["author_handle"], author_handle);
    // The curator has never seen the thread → the author's comment counts
    // as new for the badge.
    assert_eq!(body["new_comment_count"], 1);

    // ...and the curator replies.
    let (status, _body) = request(
        app(&db),
        Method::POST,
        &comments_uri,
        Some(json!({ "body": "Bounds are 0..=1000 — added to the statement text." })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = request(
        app(&db),
        Method::GET,
        &comments_uri,
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let comments = body["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 2, "chronological order");
    assert_eq!(comments[1]["author_handle"], curator_handle);
    // The author hasn't seen the curator's reply yet → 1 new for them.
    assert_eq!(body["new_comment_count"], 1);

    // Strangers 404 on BOTH post and list (existence not leaked) — the same
    // 404 shape as a missing request.
    let (stranger_token, _, _) = register_user(&db).await;
    let (status, _) = request(
        app(&db),
        Method::GET,
        &comments_uri,
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = request(
        app(&db),
        Method::POST,
        &comments_uri,
        Some(json!({ "body": "sneaky" })),
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Anonymous → 401.
    let (status, _) = request(app(&db), Method::GET, &comments_uri, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    db.cleanup().await;
}

#[tokio::test]
async fn comment_body_validation_and_cap() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;
    let comments_uri = format!("/api/curation/requests/{request_id}/comments");

    // Empty / whitespace-only → 400.
    for bad in ["", "   ", "\n\t "] {
        let (status, _body) = request(
            app(&db),
            Method::POST,
            &comments_uri,
            Some(json!({ "body": bad })),
            Some(&author_token),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "body {bad:?} must 400");
    }

    // Over the 10 000-char cap → 400; exactly at the cap → 201.
    let over = "x".repeat(10_001);
    let (status, _body) = request(
        app(&db),
        Method::POST,
        &comments_uri,
        Some(json!({ "body": over })),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "10 001 chars must 400");

    let at_cap = "y".repeat(10_000);
    let (status, body) = request(
        app(&db),
        Method::POST,
        &comments_uri,
        Some(json!({ "body": at_cap })),
        Some(&author_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "exactly 10 000 chars must pass: {body}"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn comment_rate_limited() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;
    let comments_uri = format!("/api/curation/requests/{request_id}/comments");

    // Tighten the seeded budget (the limiter reads rate_limit_configs per
    // check — the Phase 10 mechanism, no caching). ONE router (one in-memory
    // window state) across all the posts below.
    sqlx::query(
        "UPDATE rate_limit_configs SET value = 2 WHERE key = 'curation_comment_per_user_hour'",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let router = app(&db);

    // An INVALID post (400) consumes no budget — the Phase 10 ordering
    // (validation first, throttle second).
    let (status, _) = request(
        router.clone(),
        Method::POST,
        &comments_uri,
        Some(json!({ "body": "" })),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Two valid posts consume the budget of 2...
    for i in 0..2 {
        let (status, _) = request(
            router.clone(),
            Method::POST,
            &comments_uri,
            Some(json!({ "body": format!("comment {i}") })),
            Some(&author_token),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "post {i} within budget");
    }

    // ...the third is 429 (rate_limited).
    let (status, body) = request(
        router.clone(),
        Method::POST,
        &comments_uri,
        Some(json!({ "body": "one too many" })),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "body: {body}");
    assert_eq!(body["error"]["code"], "rate_limited");

    db.cleanup().await;
}

// ---------------------------------------------------------------- comments: soft delete

#[tokio::test]
async fn comment_soft_delete_rules() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, author_handle, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;
    let (curator_token, curator_handle) = register_curator(&db).await;
    let comments_uri = format!("/api/curation/requests/{request_id}/comments");

    // The author posts two comments; the curator posts one.
    let (status, body) = request(
        app(&db),
        Method::POST,
        &comments_uri,
        Some(json!({ "body": "author comment 1" })),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let author_comment_1 = body["id"].as_str().unwrap().to_string();

    let (status, body) = request(
        app(&db),
        Method::POST,
        &comments_uri,
        Some(json!({ "body": "author comment 2" })),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let author_comment_2 = body["id"].as_str().unwrap().to_string();

    let (status, body) = request(
        app(&db),
        Method::POST,
        &comments_uri,
        Some(json!({ "body": "curator comment" })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let curator_comment = body["id"].as_str().unwrap().to_string();

    // The author soft-deletes their OWN comment → the row stays, the content
    // is retracted (body null), deleted_by is recorded.
    let (status, body) = request(
        app(&db),
        Method::DELETE,
        &format!("{comments_uri}/{author_comment_1}"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert!(
        body["body"].is_null(),
        "a deleted comment's body is retracted"
    );
    assert!(!body["deleted_at"].is_null());
    assert_eq!(body["deleted_by_handle"], author_handle);

    // The ROW still exists (soft delete — audit trail) and shows in the list
    // as a "[deleted]" placeholder payload (body null).
    let row_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM curation_comments")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(row_count, 3, "soft delete keeps the row");
    let (status, body) = request(
        app(&db),
        Method::GET,
        &comments_uri,
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let comments = body["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 3);
    let deleted = comments
        .iter()
        .find(|c| c["id"] == author_comment_1)
        .unwrap();
    assert!(deleted["body"].is_null());
    assert!(!deleted["deleted_at"].is_null());

    // A curator may soft-delete a comment in the request's scope (the
    // moderation rule) — the author's second comment goes, and the deletion
    // is attributed to the curator.
    let (status, body) = request(
        app(&db),
        Method::DELETE,
        &format!("{comments_uri}/{author_comment_2}"),
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert!(body["body"].is_null());
    assert_eq!(body["deleted_by_handle"], curator_handle);

    // Deleting an already-deleted comment → 404 (deleted comments are
    // invisible; the rule is idempotent-by-404).
    let (status, _) = request(
        app(&db),
        Method::DELETE,
        &format!("{comments_uri}/{author_comment_1}"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A stranger (out of the request scope) → 404 — even on a comment that
    // exists (existence not leaked).
    let (stranger_token, _, _) = register_user(&db).await;
    let (status, _) = request(
        app(&db),
        Method::DELETE,
        &format!("{comments_uri}/{curator_comment}"),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The AUTHOR (in scope) trying to delete the CURATOR's comment → 403 —
    // the comment is visible in their thread, so the denial is clear (not
    // an existence-hiding 404).
    let (status, _body) = request(
        app(&db),
        Method::DELETE,
        &format!("{comments_uri}/{curator_comment}"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // The curator's own comment is still live (untouched).
    let (status, body) = request(
        app(&db),
        Method::GET,
        &comments_uri,
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let comments = body["comments"].as_array().unwrap();
    let live = comments
        .iter()
        .find(|c| c["id"] == curator_comment)
        .unwrap();
    assert_eq!(live["body"], "curator comment");
    assert!(live["deleted_at"].is_null());

    db.cleanup().await;
}

// ---------------------------------------------------------------- comments: badge seen/new

#[tokio::test]
async fn comment_seen_marks_and_new_count() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;
    let (curator_token, _) = register_curator(&db).await;
    let comments_uri = format!("/api/curation/requests/{request_id}/comments");
    let seen_uri = format!("{comments_uri}/seen");

    // The author posts two comments.
    for body in ["first", "second"] {
        let (status, _) = request(
            app(&db),
            Method::POST,
            &comments_uri,
            Some(json!({ "body": body })),
            Some(&author_token),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }

    // The curator (never seen the thread) → both count as new.
    let (status, body) = request(
        app(&db),
        Method::GET,
        &comments_uri,
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["new_comment_count"], 2);

    // Marking seen clears the caller's "new" state (the badge mechanism).
    let (status, body) = request(
        app(&db),
        Method::POST,
        &seen_uri,
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["new_comment_count"], 0);
    assert_eq!(body["comments"].as_array().unwrap().len(), 2);

    // A NEW comment from the author → 1 new for the curator again.
    let (status, _) = request(
        app(&db),
        Method::POST,
        &comments_uri,
        Some(json!({ "body": "third" })),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = request(
        app(&db),
        Method::GET,
        &comments_uri,
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["new_comment_count"], 1);

    // The author's own comments never count as new FOR THE AUTHOR (the
    // exclusion), even before they ever mark seen.
    let (status, body) = request(
        app(&db),
        Method::GET,
        &comments_uri,
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["new_comment_count"], 0);

    // Strangers cannot mark seen (scope).
    let (stranger_token, _, _) = register_user(&db).await;
    let (status, _) = request(
        app(&db),
        Method::POST,
        &seen_uri,
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

// ---------------------------------------------------------------- checklist

#[tokio::test]
async fn checklist_put_rules() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;
    let (curator_token, _) = register_curator(&db).await;
    let checklist_uri = format!("/api/curation/requests/{request_id}/checklist");

    // The curator live-saves a partially-marked checklist.
    let partial = json!({
        "clarity": { "passed": true, "note": null },
        "example_quality": { "passed": false, "note": "missing the negative case" },
        "scorer_correctness": { "passed": null, "note": null },
        "test_coverage": { "passed": null, "note": null },
        "difficulty_fit": { "passed": null, "note": null }
    });
    let (status, body) = request(
        app(&db),
        Method::PUT,
        &checklist_uri,
        Some(partial.clone()),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["checklist"]["example_quality"]["passed"], false);
    assert_eq!(
        body["checklist"]["example_quality"]["note"],
        "missing the negative case"
    );
    assert!(body["checklist"]["clarity"]["passed"] == true);

    // The stored checklist is visible in the review payload (curator + owner
    // scope) — the author sees it once the decision lands (below); while
    // pending it is reviewer working state, but the DTO carries it in the
    // shared request shape (documented: the UI shows the author only the
    // failed items on rejection).
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/curation/requests/{request_id}"),
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["request"]["checklist"]["example_quality"]["passed"],
        false
    );

    // A note over the 2 000-char cap → 400.
    let long_note = "n".repeat(2_001);
    let over_note = json!({
        "clarity": { "passed": true, "note": null },
        "example_quality": { "passed": false, "note": long_note },
        "scorer_correctness": { "passed": null, "note": null },
        "test_coverage": { "passed": null, "note": null },
        "difficulty_fit": { "passed": null, "note": null }
    });
    let (status, _body) = request(
        app(&db),
        Method::PUT,
        &checklist_uri,
        Some(over_note),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "2 001-char note must 400");

    // The AUTHOR may not save the checklist (the curator's editorial tool).
    let (status, _body) = request(
        app(&db),
        Method::PUT,
        &checklist_uri,
        Some(partial.clone()),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // A stranger → 404 (existence not leaked).
    let (stranger_token, _, _) = register_user(&db).await;
    let (status, _body) = request(
        app(&db),
        Method::PUT,
        &checklist_uri,
        Some(partial.clone()),
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Decided requests are read-only (409) — flip to approved directly.
    sqlx::query(
        "UPDATE curation_requests SET decision = 'approved', decided_at = now() WHERE id = $1",
    )
    .bind(request_id)
    .execute(&db.pool)
    .await
    .unwrap();
    let (status, _body) = request(
        app(&db),
        Method::PUT,
        &checklist_uri,
        Some(partial),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    db.cleanup().await;
}

#[tokio::test]
async fn reject_uses_payload_checklist_over_stored() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;
    let (curator_token, _) = register_curator(&db).await;
    let reject_uri = format!("/api/curation/requests/{request_id}/reject");

    // Live-save a checklist WITH a failed item...
    let with_failure = json!({
        "clarity": { "passed": true, "note": null },
        "example_quality": { "passed": false, "note": "stored failure" },
        "scorer_correctness": { "passed": null, "note": null },
        "test_coverage": { "passed": null, "note": null },
        "difficulty_fit": { "passed": null, "note": null }
    });
    let (status, _) = request(
        app(&db),
        Method::PUT,
        &format!("/api/curation/requests/{request_id}/checklist"),
        Some(with_failure),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // ...but the DECISION payload carries an all-passed checklist → the
    // payload is the authoritative snapshot → zero failed → 400 (the stored
    // failure does not rescue it).
    let (status, _body) = request(
        app(&db),
        Method::POST,
        &reject_uri,
        Some(json!({ "checklist": all_passed_checklist() })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the payload checklist wins — zero failed items must 400"
    );

    // A payload WITHOUT a checklist falls back to the stored one (which has
    // a failed item) → 200, and the stored checklist is persisted with the
    // decision.
    let (status, body) = request(
        app(&db),
        Method::POST,
        &reject_uri,
        Some(json!({ "note": null })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["request"]["decision"], "rejected");
    assert_eq!(
        body["request"]["checklist"]["example_quality"]["passed"],
        false
    );
    assert_eq!(
        body["request"]["checklist"]["example_quality"]["note"],
        "stored failure"
    );
    assert!(body["request"]["note"].is_null(), "the note is optional");

    db.cleanup().await;
}

#[tokio::test]
async fn approve_does_not_require_checklist() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;
    let (curator_token, _) = register_curator(&db).await;

    // Approve with NO checklist at all → 200 (documented stance: the
    // checklist is the structured core of a REJECTION; approval stays
    // unblocked).
    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({ "note": "ship it" })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["request"]["decision"], "approved");
    assert!(body["request"]["checklist"].is_null());

    db.cleanup().await;
}

// ---------------------------------------------------------------- quality panel reachability

#[tokio::test]
async fn quality_panel_endpoints_reachable_in_review_scope() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _, author_id) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &author_token).await;

    // Edit the statement once (rev 2) so a cumulative pinned→current diff
    // exists (?from=1). The edit must happen BEFORE the request goes pending
    // (the Phase 17 pending lock).
    let mut edited = statement_body();
    edited["title"] = json!("Add two numbers (v2)");
    let (status, _) = request(
        app(&db),
        Method::PUT,
        &format!("/api/author/statements/{slug}"),
        Some(edited),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "edit failed");

    let submitter = submitter_id(&db, id).await;
    // The request exists so the statement is in the reviewer scope (the
    // validation/lint authz gate).
    insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;
    let (curator_token, _) = register_curator(&db).await;
    let moderator_token = register_moderator(&db).await;
    let (stranger_token, _, _) = register_user(&db).await;

    // Seed a PASSED validation row (the worker's shape — typed jsonb).
    sqlx::query(
        "INSERT INTO statement_validations (statement_id, status, passed, detail, per_subtask, requested_by) \
         VALUES ($1, 'passed', true, $2::jsonb, $3::jsonb, $4)",
    )
    .bind(id)
    .bind(json!({ "failures": [], "reason": null }))
    .bind(json!([
        {
            "position": 0,
            "is_example": true,
            "time_target_ms": 100,
            "results": [
                { "solution_index": 0, "language": "python", "verdict": "correct",
                  "time_ms": 12, "memory_kb": 1024, "exceeds_time_target": false }
            ]
        }
    ]))
    .bind(author_id)
    .execute(&db.pool)
    .await
    .unwrap();

    // The CURATOR (review scope: the statement carries a curation request)
    // reaches the validation + lint endpoints — the quality panel's data.
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/author/statements/{slug}/validation"),
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["status"], "passed");
    assert_eq!(body["per_subtask"][0]["results"][0]["time_ms"], 12);

    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/author/statements/{slug}/lint"),
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert!(body["findings"].is_array());

    // The revision diff (?from=) is reachable in the review scope too (the
    // Phase 19 authz — pinned here for the panel's deepened indicator).
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/author/statements/{slug}/revisions/2?from=1"),
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["compared_against"], 1);

    // The OWNER keeps their access (unchanged).
    let (status, _body) = request(
        app(&db),
        Method::GET,
        &format!("/api/author/statements/{slug}/validation"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Moderators are NOT in the reviewer scope (the Phase 19 stance — the
    // exposure class is hidden-subtask data); strangers 404 as always.
    let (status, _body) = request(
        app(&db),
        Method::GET,
        &format!("/api/author/statements/{slug}/validation"),
        None,
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _body) = request(
        app(&db),
        Method::GET,
        &format!("/api/author/statements/{slug}/lint"),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

/// The request DTO carries the Phase 24 fields on EVERY request endpoint
/// (submit response, author list, curator inbox, review payload) — the
/// badge's count must be consistent across them.
#[tokio::test]
async fn request_dto_carries_checklist_and_comment_count() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _, _) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;
    let (curator_token, _) = register_curator(&db).await;

    // One comment on the request.
    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/curation/requests/{request_id}/comments"),
        Some(json!({ "body": "hello" })),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // Review payload (curator)...
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/curation/requests/{request_id}"),
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["request"]["comment_count"], 1);
    assert!(body["request"]["checklist"].is_null());

    // ...the curator inbox...
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/curation/requests?decision=pending",
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let item = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == request_id.to_string())
        .unwrap();
    assert_eq!(item["comment_count"], 1);

    // ...and the author list.
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body[0]["comment_count"], 1);

    db.cleanup().await;
}

// ---------------------------------------------------------------- reviewer-added (Phase 24 review)

/// A comment posted on request A must NOT be deletable through request B's
/// path — even by a caller in scope for B (the author of both requests, or
/// a curator): the handler's comment-must-belong-to-the-path-request check
/// answers the same 404 as a missing comment (no cross-request leak, no
/// existence hint). Pins the "cross-request-404" delete rule.
#[tokio::test]
async fn comment_delete_cross_request_is_404() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _, _) = register_user(&db).await;
    let (_slug_a, id_a) = create_published_statement(&db, &author_token).await;

    // A SECOND statement for the same author — a unique title (the Phase 20
    // duplicate-title lint blocks publishing two statements with one title).
    let mut body_b = statement_body();
    body_b["title"] = json!("Add two numbers (review-test second)");
    let (status, resp) = request(
        app(&db),
        Method::POST,
        "/api/statements",
        Some(body_b),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create B failed: {resp}");
    let slug_b = resp["slug"].as_str().unwrap().to_string();
    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/author/statements/{slug_b}/publish"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "publish B failed");
    let id_b: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug_b)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    let submitter = submitter_id(&db, id_a).await;
    let request_a = insert_pending_request(&db, id_a, submitter, Some(true)).await;
    let request_b = insert_pending_request(&db, id_b, submitter, Some(true)).await;
    let (curator_token, _) = register_curator(&db).await;

    // A comment on request A...
    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/curation/requests/{request_a}/comments"),
        Some(json!({ "body": "belongs to request A" })),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let comment_id = body["id"].as_str().unwrap().to_string();

    // ...is NOT deletable through request B's path — by the author (in scope
    // for B) nor by the curator (in scope for B): the same 404 as a missing
    // comment.
    let (status, _body) = request(
        app(&db),
        Method::DELETE,
        &format!("/api/curation/requests/{request_b}/comments/{comment_id}"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "cross-request delete must 404 (author, in scope for B)"
    );
    let (status, _body) = request(
        app(&db),
        Method::DELETE,
        &format!("/api/curation/requests/{request_b}/comments/{comment_id}"),
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "cross-request delete must 404 (curator, in scope for B)"
    );

    // The comment is untouched — still live in request A's thread.
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/curation/requests/{request_a}/comments"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let comments = body["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 1);
    assert!(comments[0]["body"].is_string(), "the comment survived");
    assert!(comments[0]["deleted_at"].is_null());

    db.cleanup().await;
}

/// The seen-map decode is LENIENT (migration 0011): a malformed
/// `comment_seen_by` (reachable only via external tampering — the column is
/// written solely by the mark-seen endpoint, always well-formed) degrades to
/// "never seen" with a warning instead of 500ing the badge read, and the
/// mark-seen jsonb merge does not error on the corrupted value either.
#[tokio::test]
async fn comment_seen_by_malformed_map_degrades_gracefully() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    let (curator_token, _) = register_curator(&db).await;
    let comments_uri = format!("/api/curation/requests/{request_id}/comments");

    // The author posts one comment.
    let (status, _) = request(
        app(&db),
        Method::POST,
        &comments_uri,
        Some(json!({ "body": "hello" })),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // Corrupt the seen map: a JSON string where the {user_id: timestamp}
    // object belongs.
    sqlx::query(
        "UPDATE curation_requests SET comment_seen_by = '\"tampered\"'::jsonb WHERE id = $1",
    )
    .bind(request_id)
    .execute(&db.pool)
    .await
    .unwrap();

    // The list degrades to "never seen" (lenient decode + warning): 200, and
    // the author's comment counts as new for the curator.
    let (status, body) = request(
        app(&db),
        Method::GET,
        &comments_uri,
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a malformed seen map must not 500 the list: {body}"
    );
    assert_eq!(
        body["new_comment_count"], 1,
        "the corrupted map reads as never-seen"
    );

    // The mark-seen merge does not error on the corrupted value either.
    let (status, _body) = request(
        app(&db),
        Method::POST,
        &format!("{comments_uri}/seen"),
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "mark-seen must not 500 on a corrupted map"
    );

    // And the thread still lists afterwards.
    let (status, _body) = request(
        app(&db),
        Method::GET,
        &comments_uri,
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    db.cleanup().await;
}

/// Approval does NOT require a checklist — and a checklist-less approval
/// must not CLOBBER a checklist the curator live-saved earlier (the
/// `COALESCE($4::jsonb, checklist)` on the approve UPDATE: the payload
/// checklist, when present, is the authoritative snapshot; NULL keeps the
/// stored one).
#[tokio::test]
async fn approve_keeps_live_saved_checklist() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;
    let (curator_token, _) = register_curator(&db).await;

    // The curator live-saves a checklist while working...
    let saved = json!({
        "clarity": { "passed": true, "note": null },
        "example_quality": { "passed": true, "note": "covers the edge case" },
        "scorer_correctness": { "passed": null, "note": null },
        "test_coverage": { "passed": null, "note": null },
        "difficulty_fit": { "passed": null, "note": null }
    });
    let (status, _) = request(
        app(&db),
        Method::PUT,
        &format!("/api/curation/requests/{request_id}/checklist"),
        Some(saved.clone()),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // ...then approves WITHOUT a checklist in the payload → the stored
    // checklist survives the decision.
    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({ "note": null })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["request"]["decision"], "approved");
    assert_eq!(
        body["request"]["checklist"], saved,
        "the live-saved checklist must survive a checklist-less approval"
    );

    // A payload checklist STILL wins over the stored one when present (the
    // authoritative-snapshot rule, on the approve side too). A second
    // statement — unique title (the duplicate-title lint blocks two
    // statements with one title in the same database).
    let (author_token2, _, _) = register_user(&db).await;
    let mut body2 = statement_body();
    body2["title"] = json!("Add two numbers (review-test approve-two)");
    let (status, resp) = request(
        app(&db),
        Method::POST,
        "/api/statements",
        Some(body2),
        Some(&author_token2),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create 2 failed: {resp}");
    let slug2 = resp["slug"].as_str().unwrap().to_string();
    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/author/statements/{slug2}/publish"),
        None,
        Some(&author_token2),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "publish 2 failed");
    let id2: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug2)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let submitter2 = submitter_id(&db, id2).await;
    let request_id2 = insert_pending_request(&db, id2, submitter2, Some(true)).await;
    set_pending(&db, id2).await;
    let (status, _) = request(
        app(&db),
        Method::PUT,
        &format!("/api/curation/requests/{request_id2}/checklist"),
        Some(saved.clone()),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mut replaced = saved.clone();
    replaced["clarity"] = json!({ "passed": false, "note": "changed at decision time" });
    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/curation/requests/{request_id2}/approve"),
        Some(json!({ "checklist": replaced })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(
        body["request"]["checklist"]["clarity"]["passed"], false,
        "the payload checklist is the authoritative snapshot on approve too"
    );

    db.cleanup().await;
}
