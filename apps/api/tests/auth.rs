//! Auth & API foundation integration tests (Phase 2).
//!
//! These tests build the full API router against a throwaway database and
//! exercise the register / login / me / users flows end-to-end, asserting the
//! authz contract: missing or bad credentials → 401, insufficient role → 403.
//!
//! They are skipped with a warning when `DATABASE_URL` is unset or unreachable.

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

/// Build the API router wired to the throwaway database.
fn app(db: &TestDb) -> Router {
    let config = Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: TEST_SECRET.to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        // Submission plumbing (Phase 5): no Redis in these tests, local storage.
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

/// Send a JSON request and return (status, parsed body).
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

// ------------------------------------------------------------------ register

#[tokio::test]
async fn register_returns_token_and_user() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let email = unique_email();

    let (status, body) = request(
        app(&db),
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": email, "password": "password123", "handle": "alice" })),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    assert!(body["token"].is_string(), "expected a token");
    assert_eq!(body["user"]["email"], email);
    assert_eq!(body["user"]["handle"], "alice");
    assert_eq!(body["user"]["role"], "user");

    // The password hash must never be exposed.
    let raw = body.to_string();
    assert!(
        !raw.contains("password_hash") && !raw.contains("$argon2"),
        "response leaked the password hash: {raw}"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn register_rejects_duplicate_email() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let email = unique_email();
    let body = json!({ "email": email, "password": "password123", "handle": "alice" });

    let (first_status, _) = request(
        app(&db),
        Method::POST,
        "/api/auth/register",
        Some(body.clone()),
        None,
    )
    .await;
    let (second_status, second_body) = request(
        app(&db),
        Method::POST,
        "/api/auth/register",
        Some(body),
        None,
    )
    .await;

    assert_eq!(first_status, StatusCode::CREATED);
    assert_eq!(second_status, StatusCode::CONFLICT);
    assert_eq!(second_body["error"]["code"], "conflict");

    db.cleanup().await;
}

#[tokio::test]
async fn register_rejects_short_password() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (status, body) = request(
        app(&db),
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": unique_email(), "password": "short", "handle": "alice" })),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], "bad_request");

    db.cleanup().await;
}

#[tokio::test]
async fn register_rejects_invalid_handle() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (status, _) = request(
        app(&db),
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": unique_email(), "password": "password123", "handle": "ab" })),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);

    db.cleanup().await;
}

// --------------------------------------------------------------------- login

#[tokio::test]
async fn login_returns_token_and_user() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let email = unique_email();
    request(
        app(&db),
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": &email, "password": "password123", "handle": "alice" })),
        None,
    )
    .await;

    let (status, body) = request(
        app(&db),
        Method::POST,
        "/api/auth/login",
        Some(json!({ "email": email, "password": "password123" })),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert!(body["token"].is_string());
    assert_eq!(body["user"]["email"], email);

    db.cleanup().await;
}

#[tokio::test]
async fn login_with_wrong_password_is_unauthorized() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let email = unique_email();
    request(
        app(&db),
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": &email, "password": "password123", "handle": "alice" })),
        None,
    )
    .await;

    let (status, body) = request(
        app(&db),
        Method::POST,
        "/api/auth/login",
        Some(json!({ "email": email, "password": "wrong-password" })),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "unauthorized");

    db.cleanup().await;
}

#[tokio::test]
async fn login_with_unknown_email_is_unauthorized() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (status, _) = request(
        app(&db),
        Method::POST,
        "/api/auth/login",
        Some(json!({ "email": "does-not-exist@example.com", "password": "password123" })),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);

    db.cleanup().await;
}

// -------------------------------------------------------------------------- me

#[tokio::test]
async fn me_requires_a_token() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (status, body) = request(app(&db), Method::GET, "/api/me", None, None).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "unauthorized");

    db.cleanup().await;
}

#[tokio::test]
async fn me_with_invalid_token_is_unauthorized() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (status, _) = request(
        app(&db),
        Method::GET,
        "/api/me",
        None,
        Some("not-a-valid-token"),
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);

    db.cleanup().await;
}

#[tokio::test]
async fn me_returns_current_user() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let email = unique_email();
    let (_, registered) = request(
        app(&db),
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": &email, "password": "password123", "handle": "alice" })),
        None,
    )
    .await;
    let token = registered["token"].as_str().unwrap();

    let (status, body) = request(app(&db), Method::GET, "/api/me", None, Some(token)).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["email"], email);
    assert_eq!(body["handle"], "alice");
    assert_eq!(body["role"], "user");

    db.cleanup().await;
}

// ------------------------------------------------------------------- update me

#[tokio::test]
async fn update_me_changes_handle() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let email = unique_email();
    let (_, registered) = request(
        app(&db),
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": &email, "password": "password123", "handle": "alice" })),
        None,
    )
    .await;
    let token = registered["token"].as_str().unwrap();

    let (status, body) = request(
        app(&db),
        Method::PATCH,
        "/api/me",
        Some(json!({ "handle": "new_handle" })),
        Some(token),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["handle"], "new_handle");

    db.cleanup().await;
}

#[tokio::test]
async fn update_me_requires_current_password() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let email = unique_email();
    let (_, registered) = request(
        app(&db),
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": &email, "password": "password123", "handle": "alice" })),
        None,
    )
    .await;
    let token = registered["token"].as_str().unwrap();

    let (status, body) = request(
        app(&db),
        Method::PATCH,
        "/api/me",
        Some(json!({ "new_password": "new-password-123" })),
        Some(token),
    )
    .await;

    // Phase 22: a missing/incorrect current password is a 400 (bad_request),
    // NOT a 401 — the caller is authenticated; a 401 would trip the
    // frontend's session-expired machinery on a mere typo (the Phase 22
    // account page must stay put when the proof-of-possession fails).
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "bad_request");

    db.cleanup().await;
}

// ----------------------------------------------------------------- users (admin)

#[tokio::test]
async fn list_users_requires_admin_role() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let email = unique_email();
    let (_, registered) = request(
        app(&db),
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": &email, "password": "password123", "handle": "alice" })),
        None,
    )
    .await;
    let token = registered["token"].as_str().unwrap();

    let (status, body) = request(app(&db), Method::GET, "/api/users", None, Some(token)).await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "forbidden");

    db.cleanup().await;
}

#[tokio::test]
async fn list_users_works_for_admin() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let email = unique_email();
    let (_, registered) = request(
        app(&db),
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": &email, "password": "password123", "handle": "alice" })),
        None,
    )
    .await;
    let token = registered["token"].as_str().unwrap();

    // Promote to admin directly in the DB (the seed path does the same).
    sqlx::query("UPDATE users SET role = 'admin' WHERE email = $1")
        .bind(&email)
        .execute(&db.pool)
        .await
        .unwrap();

    let (status, body) = request(app(&db), Method::GET, "/api/users", None, Some(token)).await;

    assert_eq!(status, StatusCode::OK);
    assert!(body["items"].is_array());
    assert!(body["total"].is_number());
    assert_eq!(body["per_page"], 20);

    db.cleanup().await;
}

#[tokio::test]
async fn list_users_allows_role_filter() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let email = unique_email();
    let (_, registered) = request(
        app(&db),
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": &email, "password": "password123", "handle": "alice" })),
        None,
    )
    .await;
    let token = registered["token"].as_str().unwrap();

    sqlx::query("UPDATE users SET role = 'admin' WHERE email = $1")
        .bind(&email)
        .execute(&db.pool)
        .await
        .unwrap();

    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/users?role=admin",
        None,
        Some(token),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 1);
    assert_eq!(body["items"][0]["role"], "admin");

    db.cleanup().await;
}

// ------------------------------------------------------------------ pagination

#[tokio::test]
async fn pagination_rejects_invalid_values() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let email = unique_email();
    let (_, registered) = request(
        app(&db),
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": &email, "password": "password123", "handle": "alice" })),
        None,
    )
    .await;
    let token = registered["token"].as_str().unwrap();

    sqlx::query("UPDATE users SET role = 'admin' WHERE email = $1")
        .bind(&email)
        .execute(&db.pool)
        .await
        .unwrap();

    for (per_page, page) in [("0", "1"), ("-1", "1"), ("1000", "1"), ("20", "0")] {
        let uri = format!("/api/users?per_page={per_page}&page={page}");
        let (status, _) = request(app(&db), Method::GET, &uri, None, Some(token)).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "per_page={per_page}, page={page}"
        );
    }

    db.cleanup().await;
}

#[tokio::test]
async fn health_endpoint_is_open() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (status, body) = request(app(&db), Method::GET, "/health", None, None).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!("ok"));

    db.cleanup().await;
}
