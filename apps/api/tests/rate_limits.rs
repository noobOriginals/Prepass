//! Phase 10 generalized per-user rate limiter: budgets live in
//! `rate_limit_configs` (admin-editable), enforcement is an in-memory
//! sliding window keyed (user_id, action). These tests cover statement
//! creation and curation submission; the limit is read per check, so an
//! admin edit takes effect on the very next attempt.

mod common;

use common::TestDb;

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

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
        redis_queue: "prepass:judge".to_string(),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-api-test-{}", uuid::Uuid::new_v4()))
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
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, value)
}

async fn make_user(db: &TestDb, handle: &str) -> (String, Uuid) {
    let email = format!("user-{}@example.com", Uuid::new_v4());
    let app = app(db);
    let (status, body) = request(
        &app,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": &email, "password": "password123", "handle": handle })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    let token = body["token"].as_str().unwrap().to_string();
    let id = body["user"]["id"]
        .as_str()
        .unwrap()
        .parse::<Uuid>()
        .unwrap();
    (token, id)
}

async fn make_admin(db: &TestDb, handle: &str) -> String {
    let (token, id) = make_user(db, handle).await;
    sqlx::query("UPDATE users SET role = 'admin' WHERE id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap();
    token
}

/// A valid minimal statement payload (one example + one hidden subtask).
fn statement_payload(title: &str) -> Value {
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

#[tokio::test]
async fn statement_create_is_limited_per_user() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let admin_token = make_admin(&db, "root").await;
    let (user_token, _) = make_user(&db, "alice").await;

    // One shared app instance — the sliding window is per-process.
    let app = app(&db);

    // Tighten the seeded default (10) to 1 through the admin API.
    let (status, _) = request(
        &app,
        Method::PUT,
        "/api/admin/rate-limit/statement_create_per_user_hour",
        Some(json!({ "value": 1 })),
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // First creation passes…
    let (status, body) = request(
        &app,
        Method::POST,
        "/api/statements",
        Some(statement_payload("First")),
        Some(&user_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");

    // …the second is throttled with the rate_limited code.
    let (status, body) = request(
        &app,
        Method::POST,
        "/api/statements",
        Some(statement_payload("Second")),
        Some(&user_token),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "body: {body}");
    assert_eq!(body["error"]["code"], "rate_limited");

    // Another user has their own window.
    let (other_token, _) = make_user(&db, "bob").await;
    let (status, _) = request(
        &app,
        Method::POST,
        "/api/statements",
        Some(statement_payload("Bob's first")),
        Some(&other_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    db.cleanup().await;
}

#[tokio::test]
async fn rate_limit_edits_take_effect_on_the_next_check() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let admin_token = make_admin(&db, "root").await;
    let (user_token, _) = make_user(&db, "alice").await;
    let app = app(&db);

    let (status, _) = request(
        &app,
        Method::PUT,
        "/api/admin/rate-limit/statement_create_per_user_hour",
        Some(json!({ "value": 2 })),
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    for i in 0..2 {
        let (status, _) = request(
            &app,
            Method::POST,
            "/api/statements",
            Some(statement_payload(&format!("Stmt {i}"))),
            Some(&user_token),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "creation {i}");
    }
    let (status, _) = request(
        &app,
        Method::POST,
        "/api/statements",
        Some(statement_payload("Stmt 3")),
        Some(&user_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "3rd creation over budget"
    );

    // The limit is read from rate_limit_configs on every check: raising it
    // lets the next attempt through immediately.
    let (status, _) = request(
        &app,
        Method::PUT,
        "/api/admin/rate-limit/statement_create_per_user_hour",
        Some(json!({ "value": 4 })),
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = request(
        &app,
        Method::POST,
        "/api/statements",
        Some(statement_payload("Stmt 3 (retry)")),
        Some(&user_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "after the edit the attempt fits"
    );

    let (status, _) = request(
        &app,
        Method::POST,
        "/api/statements",
        Some(statement_payload("Stmt 4")),
        Some(&user_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, _) = request(
        &app,
        Method::POST,
        "/api/statements",
        Some(statement_payload("Stmt 5")),
        Some(&user_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "budget of 4 exhausted"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn curation_submit_is_limited_per_user() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let admin_token = make_admin(&db, "root").await;
    let (user_token, _) = make_user(&db, "alice").await;
    let app = app(&db);

    let (status, _) = request(
        &app,
        Method::PUT,
        "/api/admin/rate-limit/curation_submit_per_user_hour",
        Some(json!({ "value": 1 })),
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // A published statement with a reference solution — submittable.
    let mut payload = statement_payload("Curation target");
    payload["reference_solutions"] = json!([
        { "language": "python", "source": "a, b = map(int, input().split())\nprint(a + b)\n" }
    ]);
    let (status, body) = request(
        &app,
        Method::POST,
        "/api/statements",
        Some(payload),
        Some(&user_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    let slug = body["slug"].as_str().unwrap().to_string();

    let (status, _) = request(
        &app,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(&user_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // First curation submission: the rate limit passes, the request is
    // created, and the enqueue fails (no Redis in this harness) → 503 with
    // rollback. The attempt still consumed the hourly budget — same
    // semantics as the Phase 5 submission limiter, where a failed submission
    // row is persisted and counted.
    let (status, body) = request(
        &app,
        Method::POST,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&user_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "expected the queue-unavailable 503, body: {body}"
    );

    // Second submission: throttled before any work.
    let (status, body) = request(
        &app,
        Method::POST,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&user_token),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "body: {body}");
    assert_eq!(body["error"]["code"], "rate_limited");

    db.cleanup().await;
}
