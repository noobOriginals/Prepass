//! Phase 8 API tests: the login throttle (brute-force protection).

mod common;

use common::TestDb;

use axum::http::{header, Method, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use prepass_api::auth::throttle::LoginThrottle;
use prepass_api::config::Config;
use prepass_api::state::AppState;
use serde_json::{json, Value};
use std::time::Duration;
use tower::ServiceExt;

const TEST_SECRET: &str = "test-secret-key-for-only-this-test";

fn throttle_app(db: &TestDb, max_attempts: u32) -> Router {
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
    let state = AppState::with_login_throttle(
        db.pool.clone(),
        config,
        LoginThrottle::with_limits(max_attempts, Duration::from_secs(60)),
    );
    prepass_api::router(state)
}

async fn login(app: Router, email: &str, password: &str) -> (StatusCode, Value) {
    let request = axum::http::Request::builder()
        .method(Method::POST)
        .uri("/api/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(
            json!({ "email": email, "password": password }).to_string(),
        ))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body)
}

#[tokio::test]
async fn login_is_throttled_after_the_window_is_exhausted() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let email = "throttled@example.com";

    // Seed one real user so the login path is exercised (not just the throttle).
    let seed = throttle_app(&db, 3);
    let request = axum::http::Request::builder()
        .method(Method::POST)
        .uri("/api/auth/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(
            json!({ "email": email, "password": "correct-password", "handle": "throttled_user" })
                .to_string(),
        ))
        .unwrap();
    let response = seed.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);

    // Three attempts are allowed (even if they fail); the fourth is throttled.
    let app = throttle_app(&db, 3);
    for i in 0..3 {
        let (status, _body) = login(app.clone(), email, "wrong-password").await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "attempt {i} should reach the auth path"
        );
    }

    let (status, body) = login(app.clone(), email, "correct-password").await;
    assert_eq!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "attempt 4 must be throttled"
    );
    assert_eq!(body["error"]["code"], "rate_limited");

    // The successful credentials still cannot get through while throttled —
    // a successful login must not reset the window.
    let (status, _body) = login(app, email, "correct-password").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);

    db.cleanup().await;
}

#[tokio::test]
async fn throttle_is_per_email() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    // Register two users via their own requests (registration is throttled
    // per email too — Phase 10 — but these use distinct emails, so each has
    // its own window).
    let app = throttle_app(&db, 1);
    for handle in ["first_user", "second_user"] {
        let request = axum::http::Request::builder()
            .method(Method::POST)
            .uri("/api/auth/register")
            .header(header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(
                json!({ "email": format!("{handle}@example.com"), "password": "password123", "handle": handle })
                    .to_string(),
            ))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
    }

    // One attempt for user A — allowed (first attempt). One more for A — throttled.
    let (status, _) = login(app.clone(), "first_user@example.com", "password123").await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = login(app.clone(), "first_user@example.com", "password123").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);

    // User B is unaffected.
    let (status, _) = login(app, "second_user@example.com", "password123").await;
    assert_eq!(status, StatusCode::OK);

    db.cleanup().await;
}

// ------------------------------------------------- registration throttle (Phase 10)

async fn register(app: Router, email: &str, password: &str, handle: &str) -> (StatusCode, Value) {
    let request = axum::http::Request::builder()
        .method(Method::POST)
        .uri("/api/auth/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(
            json!({ "email": email, "password": password, "handle": handle }).to_string(),
        ))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body)
}

#[tokio::test]
async fn registration_is_throttled_per_email() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    // One shared app instance — the throttle window is per-process.
    let app = throttle_app(&db, 10);
    let email = "reg-throttled@example.com";

    // Invalid payloads are rejected by validation BEFORE the throttle —
    // they consume no budget (an attacker gains nothing from 400s, and a
    // fumbling legitimate user is not locked out).
    for _ in 0..3 {
        let (status, _) = register(app.clone(), email, "password123", "x").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "invalid handle must 400");
    }

    // The default budget is 5 per email per hour: attempts 1..=5 pass the
    // throttle (the first creates the user, the rest conflict), the 6th is
    // throttled with 429.
    for i in 0..5 {
        let (status, _) = register(app.clone(), email, "password123", "reg_throttled").await;
        assert_eq!(
            status,
            if i == 0 {
                StatusCode::CREATED
            } else {
                StatusCode::CONFLICT
            },
            "attempt {i} should reach the handler"
        );
    }
    let (status, body) = register(app.clone(), email, "password123", "reg_throttled").await;
    assert_eq!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "attempt 6 must be throttled"
    );
    assert_eq!(body["error"]["code"], "rate_limited");

    // A different email has its own window.
    let (status, _) = register(app, "other@example.com", "password123", "other_user").await;
    assert_eq!(status, StatusCode::CREATED);

    db.cleanup().await;
}
