//! Curation workflow integration tests (Phase 6; rejection feedback
//! restructured in Phase 24).
//!
//! Exercises the submit-for-curation flow, the auto-check recording hooks,
//! and the curator approve/reject pipeline end to end. The auto-check itself
//! runs in the worker (Docker) and is covered by the worker's own tests;
//! these tests cover the API contract: visibility rules, one-pending-per-
//! statement (including the concurrent-submission race backstop — R-phase 3,
//! migration 0019), approve flips the statement to Curated, rejection
//! requires at least one FAILED editorial-checklist item (Phase 24 — the
//! free-text note is optional; the failed items are the structured author
//! feedback), and the submit path rolls back when the queue is unavailable.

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

/// The test harness: the router + the DEDICATED per-harness queue key it
/// enqueues onto (Phase 17 pattern, as submissions.rs/phase22.rs). NEVER a
/// shared `prepass:judge:test` key: cargo runs the API test BINARIES
/// concurrently (and libtest runs the tests within a binary concurrently),
/// so another suite's queue DEL can land between a POST and its LRANGE —
/// a per-harness unique key kills that race class permanently.
struct TestHarness {
    router: Router,
    redis_queue: String,
}

fn app(db: &TestDb, redis_url: &str) -> TestHarness {
    // A dedicated per-harness test queue (Phase 17 pattern) — never the real
    // dev queue (prepass:judge), never another suite's test key.
    let redis_queue = format!(
        "prepass:judge:test-curation-{}",
        uuid::Uuid::new_v4().simple()
    );
    let config = Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: TEST_SECRET.to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        redis_url: redis_url.to_string(),
        redis_queue: redis_queue.clone(),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-curation-test-{}", Uuid::new_v4()))
            .to_string_lossy()
            .into_owned(),
        max_upload_bytes: 262_144,
        static_dir: None,
        environment: "test".to_string(),
        register_throttle_max: 5,
        register_throttle_window_secs: 3600,
    };
    let state = AppState::new(db.pool.clone(), config);
    TestHarness {
        router: prepass_api::router(state),
        redis_queue,
    }
}

fn app_no_redis(db: &TestDb) -> TestHarness {
    app(db, "")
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

/// Register a fresh user and return (token, handle).
async fn register_user(db: &TestDb) -> (String, String) {
    let handle = unique_handle();
    let (status, body) = request(
        app_no_redis(db).router,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": unique_email(), "password": "password123", "handle": handle })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "register failed: {body}");
    (body["token"].as_str().unwrap().to_string(), handle)
}

/// Register a user and promote them to curator (direct SQL — the role
/// endpoint is Phase 7).
async fn register_curator(db: &TestDb) -> (String, String) {
    let (token, handle) = register_user(db).await;
    sqlx::query("UPDATE users SET role = 'curator' WHERE handle = $1")
        .bind(&handle)
        .execute(&db.pool)
        .await
        .unwrap();
    (token, handle)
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
    create_published_statement_with_body(db, token, statement_body()).await
}

/// Like `create_published_statement`, but with an explicit body (Phase 21:
/// the files-mode variant needs its own subtask shape).
async fn create_published_statement_with_body(
    db: &TestDb,
    token: &str,
    body: Value,
) -> (String, Uuid) {
    let (status, resp) = request(
        app_no_redis(db).router,
        Method::POST,
        "/api/statements",
        Some(body),
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {resp}");
    let slug = resp["slug"].as_str().unwrap().to_string();

    let (status, _) = request(
        app_no_redis(db).router,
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

/// A valid FILES-mode statement (Phase 21): example + one hidden, each with
/// input/expected files. Standard base64 contents (the API wire format).
fn files_statement_body() -> Value {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let b64 = |s: &str| STANDARD.encode(s);
    json!({
        "title": "File copy",
        "statement_md": "Read the input file and write it to the output file.",
        "language": "python",
        "io_mode": "files",
        "subtasks": [
            {
                "is_example": true,
                "input_files": [{ "path": "in/data.txt", "content_b64": b64("example-in") }],
                "expected_files": [{ "path": "out/data.txt", "content_b64": b64("example-out") }],
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "file_diff"
            },
            {
                "is_example": false,
                "input_files": [{ "path": "in/data.txt", "content_b64": b64("hidden-in") }],
                "expected_files": [{ "path": "out/data.txt", "content_b64": b64("hidden-out") }],
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "file_diff"
            }
        ]
    })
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

// ---------------------------------------------------------------- submit

#[tokio::test]
async fn submit_requires_auth() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        "/api/author/statements/does-not-exist/curation-requests",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    db.cleanup().await;
}

#[tokio::test]
async fn submit_forbidden_for_non_owner() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &token).await;

    let (other_token, _other) = register_user(&db).await;
    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&other_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "non-owners get 404 (existence not leaked)"
    );
    db.cleanup().await;
}

#[tokio::test]
async fn submit_404_for_unknown_statement() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::POST,
        "/api/author/statements/nope/curation-requests",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    db.cleanup().await;
}

#[tokio::test]
async fn submit_rejects_draft_statement() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        "/api/statements",
        Some(statement_body()),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = body["slug"].as_str().unwrap();

    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "expected draft rejection");
    db.cleanup().await;
}

#[tokio::test]
async fn submit_rejects_when_no_reference_solutions() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let mut body = statement_body();
    body["reference_solutions"] = json!([]);
    request(
        app_no_redis(&db).router,
        Method::POST,
        "/api/statements",
        Some(body),
        Some(&token),
    )
    .await;
    let slug: String =
        sqlx::query_scalar("SELECT slug FROM statements ORDER BY created_at DESC LIMIT 1")
            .fetch_one(&db.pool)
            .await
            .unwrap();

    request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(&token),
    )
    .await;

    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "expected missing-reference-solutions rejection"
    );
    db.cleanup().await;
}

#[tokio::test]
async fn submit_rejects_language_mismatched_reference_solution() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let mut body = statement_body();
    body["reference_solutions"] = json!([
        { "language": "cpp", "source": "int main() {}\n" }
    ]);
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        "/api/statements",
        Some(body),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    let slug = body["slug"].as_str().unwrap().to_string();
    request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(&token),
    )
    .await;

    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "expected language-mismatch rejection"
    );
    db.cleanup().await;
}

#[tokio::test]
async fn submit_rolls_back_when_queue_unavailable() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &token).await;

    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&token),
    )
    .await;
    // Redis is unavailable in this test — the handler must roll back and 503.
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

    // No dangling request row; statement is back in None (none).
    let request_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM curation_requests WHERE statement_id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(request_count, 0);

    let status: (String,) =
        sqlx::query_as("SELECT curation_status::text FROM statements WHERE id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(status.0, "none");

    db.cleanup().await;
}

#[tokio::test]
async fn submit_happy_path_enqueues_pending_request() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let Some(redis_url) = std::env::var("REDIS_URL").ok().filter(|s| !s.is_empty()) else {
        eprintln!("skipping: REDIS_URL is not set");
        return;
    };

    let (token, _) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &token).await;

    // Start from a clean dedicated queue (the harness's per-run unique key).
    let h = app(&db, &redis_url);
    let client = redis::Client::open(redis_url.clone()).unwrap();
    let mut conn = client.get_multiplexed_async_connection().await.unwrap();
    {
        use redis::AsyncCommands;
        let _: () = conn.del(&h.redis_queue).await.unwrap();
    }

    let (status, body) = request(
        h.router.clone(),
        Method::POST,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    assert_eq!(body["decision"], "pending");
    let submitter: Uuid = sqlx::query_scalar("SELECT author_id FROM statements WHERE id = $1")
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(body["submitter_id"], submitter.to_string());

    let status: (String,) =
        sqlx::query_as("SELECT curation_status::text FROM statements WHERE id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(status.0, "pending");

    // The job landed on the queue with the right shape.
    let payloads: Vec<String> = {
        use redis::AsyncCommands;
        conn.lrange(&h.redis_queue, 0, -1).await.unwrap()
    };
    let matches: Vec<&String> = payloads
        .iter()
        .filter(|p| p.contains(&body["id"].as_str().unwrap().to_string()))
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "expected the curation-check job on the queue: {payloads:?}"
    );
    assert!(matches[0].contains("curation_request_id"));

    // Re-submitting while pending conflicts.
    let (status, _body) = request(
        h.router,
        Method::POST,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Clean the dedicated test queue so it cannot pile up.
    {
        use redis::AsyncCommands;
        let _: () = conn.del(&h.redis_queue).await.unwrap();
    }

    db.cleanup().await;
}

#[tokio::test]
async fn submit_409_when_one_pending_request_exists() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &token).await;

    let submitter = submitter_id(&db, id).await;
    insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;

    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    db.cleanup().await;
}

/// R-phase 3 (review M1): the CONCURRENT race the sequential tests cannot
/// reach — two curation submissions for one statement fire simultaneously
/// (a double-click past the pre-check). The partial unique index
/// (migration 0019) makes the outcome strict: exactly ONE 201 + ONE 409
/// (the loser loses on the index or re-reads the pending row — either way a
/// 409), exactly ONE pending row (no zombie), and — the point of the fix —
/// after a decision the approve/reject paths still work and the author can
/// resubmit (the pre-fix handler locked the statement out permanently).
#[tokio::test]
async fn submit_concurrent_race_yields_exactly_one_pending_request() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let Some(redis_url) = std::env::var("REDIS_URL").ok().filter(|s| !s.is_empty()) else {
        eprintln!("skipping: REDIS_URL is not set");
        return;
    };

    let (token, _) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &token).await;

    // Start from a clean dedicated queue (the happy-path test's pattern).
    let h = app(&db, &redis_url);
    let client = redis::Client::open(redis_url.clone()).unwrap();
    let mut conn = client.get_multiplexed_async_connection().await.unwrap();
    {
        use redis::AsyncCommands;
        let _: () = conn.del(&h.redis_queue).await.unwrap();
    }

    // Fire both submissions CONCURRENTLY (one router, cloned per call —
    // shared state/pool, exactly like two real requests; the phase25
    // double-publish pattern).
    let url = format!("/api/author/statements/{slug}/curation-requests");
    let (first, second) = tokio::join!(
        request(h.router.clone(), Method::POST, &url, None, Some(&token)),
        request(h.router.clone(), Method::POST, &url, None, Some(&token)),
    );
    let statuses = [first.0, second.0];
    eprintln!("race outcomes: {} / {}", first.0, second.0);

    // The outcome is STRICT with the index: one 201, one 409. Two 201s is
    // the M1 race itself; anything else is a bug.
    assert_eq!(
        statuses
            .iter()
            .filter(|s| **s == StatusCode::CREATED)
            .count(),
        1,
        "exactly one submission must win the race: {statuses:?}"
    );
    let loser = if first.0 == StatusCode::CREATED {
        &second
    } else {
        &first
    };
    assert_eq!(
        loser.0,
        StatusCode::CONFLICT,
        "the loser must 409: {statuses:?}"
    );
    // The race 409 reuses the pre-check's message (both 409 paths — the
    // pre-check and the 23505 mapping — carry the same wording).
    let message = loser.1["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.contains("already pending"),
        "the race 409 must reuse the pre-check message: {loser:?}"
    );

    // No zombie: exactly ONE pending row for the statement.
    let pending_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM curation_requests \
         WHERE statement_id = $1 AND decision = 'pending'",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        pending_count, 1,
        "the race must not leave a zombie pending request"
    );

    // The lockout is gone end to end — decide the winning request through
    // the real endpoints, then prove resubmission works.
    let winning_request_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM curation_requests \
         WHERE statement_id = $1 AND decision = 'pending'",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .unwrap();

    // Reject (Phase 24: a rejection needs ≥1 failed checklist item).
    let (curator_token, _) = register_curator(&db).await;
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/curation/requests/{winning_request_id}/reject"),
        Some(json!({
            "note": "hidden subtask is too easy — tighten it up",
            "checklist": {
                "clarity": { "passed": true, "note": null },
                "example_quality": { "passed": false, "note": "the example does not show the negative case" },
                "scorer_correctness": { "passed": null, "note": null },
                "test_coverage": { "passed": null, "note": null },
                "difficulty_fit": { "passed": null, "note": null }
            }
        })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["request"]["decision"], "rejected");

    let (category, curation_status): (String, String) = sqlx::query_as(
        "SELECT category::text, curation_status::text FROM statements WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(category, "user_uploaded");
    assert_eq!(curation_status, "rejected");

    // The AUTHOR resubmits — the pre-fix handler 409'd here forever (the
    // stuck zombie request). A fresh pending request must come back.
    let (status, body) = request(h.router.clone(), Method::POST, &url, None, Some(&token)).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "resubmission after a decision must work: {body}"
    );
    let resubmitted_request_id: Uuid = body["id"].as_str().unwrap().parse().unwrap();

    // The approve side still works too: seed the auto-check outcome (the
    // worker's job in production) and approve as the curator.
    sqlx::query("UPDATE curation_requests SET reference_solution_passed = TRUE WHERE id = $1")
        .bind(resubmitted_request_id)
        .execute(&db.pool)
        .await
        .unwrap();
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/curation/requests/{resubmitted_request_id}/approve"),
        Some(json!({ "note": "well-formed and fair" })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["request"]["decision"], "approved");

    // Final state: the statement is curated, no request is pending anymore.
    let (category, curation_status): (String, String) = sqlx::query_as(
        "SELECT category::text, curation_status::text FROM statements WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(category, "curated");
    assert_eq!(curation_status, "approved");
    let pending_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM curation_requests \
         WHERE statement_id = $1 AND decision = 'pending'",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(pending_count, 0);

    // Clean the dedicated test queue (the resubmission enqueued one more
    // job) so it cannot pile up.
    {
        use redis::AsyncCommands;
        let _: () = conn.del(&h.redis_queue).await.unwrap();
    }

    db.cleanup().await;
}

/// R-phase 3 (review M1) drift guard: the statement is marked 'pending'
/// while NO pending request exists (data drift — e.g. a partial write from
/// the pre-fix handler). The submit path's guarded flip must FAIL SAFE:
/// 409, the INSERT rolls back with the tx (zero request rows for the
/// statement), and the statement stays 'pending'. Pins the new
/// `rows_affected()` guard directly.
#[tokio::test]
async fn submit_409_when_statement_pending_without_request() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &token).await;

    // The drift: statement 'pending', no request row at all.
    set_pending(&db, id).await;

    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // The INSERT rolled back with the tx: zero request rows for the
    // statement, and the statement is STILL pending (untouched).
    let request_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM curation_requests WHERE statement_id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(request_count, 0, "the flip guard must roll the INSERT back");

    let status: (String,) =
        sqlx::query_as("SELECT curation_status::text FROM statements WHERE id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(status.0, "pending");

    db.cleanup().await;
}

#[tokio::test]
async fn author_list_requires_owner_and_lists_own_requests() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;

    // Own list — sees the request.
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let items = body.as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], request_id.to_string());
    assert_eq!(items[0]["decision"], "pending");

    // Another user cannot see the list (existence not leaked).
    let (other_token, _) = register_user(&db).await;
    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&other_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

// ---------------------------------------------------------------- list/detail

#[tokio::test]
async fn curator_list_requires_curator_role() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await; // plain user
    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::GET,
        "/api/curation/requests",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    db.cleanup().await;
}

#[tokio::test]
async fn curator_list_filters_pending_by_default() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let pending_id = insert_pending_request(&db, id, submitter, Some(true)).await;

    let (curator_token, _) = register_curator(&db).await;

    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        "/api/curation/requests",
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 1);
    assert_eq!(body["items"][0]["id"], pending_id.to_string());
    assert_eq!(body["items"][0]["statement_slug"], slug);

    // ?decision=all returns everything.
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        "/api/curation/requests?decision=all",
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 1);

    // Pending filter hides decided requests.
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        "/api/curation/requests?decision=approved",
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 0);

    // Bad filter → 400.
    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::GET,
        "/api/curation/requests?decision=bogus",
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    db.cleanup().await;
}

#[tokio::test]
async fn curation_detail_visibility() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;

    // Owner sees the detail (and the hidden subtasks in it — the owner owns them).
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/curation/requests/{request_id}"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["statement"]["subtasks"][1]["input_text"], "5 7\n");

    // A stranger gets a 404 (existence is not leaked).
    let (stranger_token, _) = register_user(&db).await;
    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/curation/requests/{request_id}"),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A curator sees the detail (hidden subtasks for review — allowed).
    let (curator_token, _) = register_curator(&db).await;
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/curation/requests/{request_id}"),
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["statement"]["subtasks"][1]["input_text"], "5 7\n");

    db.cleanup().await;
}

#[tokio::test]
async fn curation_detail_includes_hidden_files() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _) = register_user(&db).await;
    let (_slug, id) =
        create_published_statement_with_body(&db, &author_token, files_statement_body()).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;

    use base64::{engine::general_purpose::STANDARD, Engine};
    let b64 = |s: &str| STANDARD.encode(s);

    // The curator's review payload carries the HIDDEN subtask's files —
    // reviewers need them (the payload is curator/owner-gated; the public
    // statement detail never carries them — pinned in statements.rs).
    let (curator_token, _) = register_curator(&db).await;
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/curation/requests/{request_id}"),
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["statement"]["io_mode"], "files");
    assert_eq!(
        body["statement"]["subtasks"][1]["input_files"][0]["content_b64"],
        b64("hidden-in")
    );
    assert_eq!(
        body["statement"]["subtasks"][1]["expected_files"][0]["content_b64"],
        b64("hidden-out")
    );
    // The example's files ride along too (public content).
    assert_eq!(
        body["statement"]["subtasks"][0]["input_files"][0]["content_b64"],
        b64("example-in")
    );

    // The owner sees the same (they own the files).
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/curation/requests/{request_id}"),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["statement"]["subtasks"][1]["input_files"][0]["content_b64"],
        b64("hidden-in")
    );

    // A stranger still gets a 404 — the review payload (files included)
    // stays behind the curator/owner gate.
    let (stranger_token, _) = register_user(&db).await;
    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/curation/requests/{request_id}"),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

// ---------------------------------------------------------------- approve

#[tokio::test]
async fn approve_forbidden_for_non_curator() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;

    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({ "note": "looks good" })),
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    db.cleanup().await;
}

#[tokio::test]
async fn approve_happy_path_flips_statement_to_curated() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;

    let (curator_token, _) = register_curator(&db).await;
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({ "note": "well-formed and fair" })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["request"]["decision"], "approved");
    assert_eq!(body["request"]["note"], "well-formed and fair");

    let (category, curation_status, _author_id, author_was_same): (String, String, Uuid, bool) =
        sqlx::query_as("SELECT category::text, curation_status::text, author_id, author_id = $2 FROM statements WHERE id = $1")
            .bind(id)
            .bind(submitter)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(category, "curated");
    assert_eq!(curation_status, "approved");
    assert!(author_was_same, "author must remain the original uploader");

    // The curation detail now exposes the curated statement as curated.
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/curation/requests/{request_id}"),
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["statement"]["category"], "curated");

    db.cleanup().await;
}

#[tokio::test]
async fn approve_409_when_auto_check_did_not_pass() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    // pending but auto-check failed (or hasn't run)
    let request_id = insert_pending_request(&db, id, submitter, Some(false)).await;
    set_pending(&db, id).await;

    let (curator_token, _) = register_curator(&db).await;
    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({ "note": null })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    db.cleanup().await;
}

#[tokio::test]
async fn approve_409_when_not_pending() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;

    // Flip to rejected directly, then try to approve → 409.
    sqlx::query(
        "UPDATE curation_requests SET decision = 'rejected', decided_at = now() WHERE id = $1",
    )
    .bind(request_id)
    .execute(&db.pool)
    .await
    .unwrap();

    let (curator_token, _) = register_curator(&db).await;
    let (status, _body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({ "note": "late" })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    db.cleanup().await;
}

// ---------------------------------------------------------------- reject

/// Phase 24: a rejection requires at least one FAILED checklist item —
/// "rejections must be actionable". No checklist at all, or one with zero
/// failed items (all passed / all untouched), is a 400. (The free-text note
/// is optional since Phase 24 — the failed items are the structured core.)
#[tokio::test]
async fn reject_requires_failed_checklist_items() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;

    let (curator_token, _) = register_curator(&db).await;
    let uri = format!("/api/curation/requests/{request_id}/reject");

    // No checklist anywhere (no payload, nothing stored) → 400.
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &uri,
        Some(json!({ "note": "looks fine to me" })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "reject without any checklist must 400: {body}"
    );
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("rejections must be actionable"));

    // A checklist with zero FAILED items (all passed) → 400.
    let all_passed = json!({
        "clarity": { "passed": true, "note": null },
        "example_quality": { "passed": true, "note": null },
        "scorer_correctness": { "passed": true, "note": null },
        "test_coverage": { "passed": true, "note": null },
        "difficulty_fit": { "passed": true, "note": null }
    });
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &uri,
        Some(json!({ "checklist": all_passed })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "reject with zero failed items must 400: {body}"
    );

    // An untouched checklist (all null) → also zero failed → 400 (an
    // untouched item must never read as a failure — tri-state passed).
    let untouched = json!({
        "clarity": { "passed": null, "note": null },
        "example_quality": { "passed": null, "note": null },
        "scorer_correctness": { "passed": null, "note": null },
        "test_coverage": { "passed": null, "note": null },
        "difficulty_fit": { "passed": null, "note": null }
    });
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &uri,
        Some(json!({ "checklist": untouched })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "reject with an untouched checklist must 400: {body}"
    );
    db.cleanup().await;
}

/// Phase 24: the happy rejection path — the payload carries a checklist with
/// a FAILED item (+ note); the rejection succeeds, the checklist is persisted
/// with the decision, and the AUTHOR sees the structured feedback (the
/// failed items + notes) via the request DTO. The free-text note remains as
/// an optional additional field.
#[tokio::test]
async fn reject_happy_path_returns_to_author_with_feedback() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (author_token, _) = register_user(&db).await;
    let (_slug, id) = create_published_statement(&db, &author_token).await;
    let submitter = submitter_id(&db, id).await;
    let request_id = insert_pending_request(&db, id, submitter, Some(true)).await;
    set_pending(&db, id).await;

    let (curator_token, _) = register_curator(&db).await;
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/curation/requests/{request_id}/reject"),
        Some(json!({
            "note": "hidden subtask 3 is too easy — tighten it up",
            "checklist": {
                "clarity": { "passed": true, "note": null },
                "example_quality": { "passed": false, "note": "the example does not show the negative case" },
                "scorer_correctness": { "passed": false, "note": null },
                "test_coverage": { "passed": null, "note": null },
                "difficulty_fit": { "passed": true, "note": null }
            }
        })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["request"]["decision"], "rejected");
    assert_eq!(
        body["request"]["note"],
        "hidden subtask 3 is too easy — tighten it up"
    );
    // The checklist is persisted with the decision (the structured core).
    assert_eq!(
        body["request"]["checklist"]["example_quality"]["passed"],
        false
    );
    assert_eq!(
        body["request"]["checklist"]["example_quality"]["note"],
        "the example does not show the negative case"
    );
    assert_eq!(
        body["request"]["checklist"]["scorer_correctness"]["passed"],
        false
    );
    assert_eq!(body["request"]["checklist"]["clarity"]["passed"], true);

    let (category, curation_status): (String, String) = sqlx::query_as(
        "SELECT category::text, curation_status::text FROM statements WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        category, "user_uploaded",
        "rejected statements stay user-uploaded"
    );
    assert_eq!(curation_status, "rejected");

    // The author sees the structured feedback via the author list: the note
    // AND the checklist (which items failed + why).
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!(
            "/api/author/statements/{}/curation-requests",
            body["statement"]["slug"].as_str().unwrap()
        ),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body[0]["decision"], "rejected");
    assert_eq!(
        body[0]["note"],
        "hidden subtask 3 is too easy — tighten it up"
    );
    assert_eq!(body[0]["checklist"]["example_quality"]["passed"], false);
    assert_eq!(
        body[0]["checklist"]["example_quality"]["note"],
        "the example does not show the negative case"
    );

    db.cleanup().await;
}
