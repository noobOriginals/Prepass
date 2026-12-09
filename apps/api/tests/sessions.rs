//! Phase 10 session-invalidation tests: the JWT `av` claim vs
//! `users.auth_version`, the `session_expired` error code, and the
//! pre-deploy compatibility rule (missing `av` = version 0).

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
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, value)
}

/// Register a user; returns (token, email, id).
async fn register_user(db: &TestDb, handle: &str) -> (String, String, Uuid) {
    let email = format!("user-{}@example.com", Uuid::new_v4());
    let (status, body) = request(
        app(db),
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
    (token, email, id)
}

/// Forge a token in the pre-Phase-10 shape (no `av` claim) or with an
/// arbitrary `av`, signed with the test secret.
fn forge_token(user_id: Uuid, av: Option<i64>) -> String {
    #[derive(serde::Serialize)]
    struct Claims {
        sub: String,
        iat: i64,
        exp: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        av: Option<i64>,
    }
    let now = chrono::Utc::now().timestamp();
    jsonwebtoken::encode(
        &jsonwebtoken::Header::default(),
        &Claims {
            sub: user_id.to_string(),
            iat: now,
            exp: now + 3600,
            av,
        },
        &jsonwebtoken::EncodingKey::from_secret(TEST_SECRET.as_ref()),
    )
    .unwrap()
}

#[tokio::test]
async fn self_password_change_invalidates_outstanding_sessions() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, email, user_id) = register_user(&db, "alice").await;

    // The session works before the change.
    let (status, _) = request(app(&db), Method::GET, "/api/me", None, Some(&token)).await;
    assert_eq!(status, StatusCode::OK);

    // Change the password (requires the current one).
    let (status, body) = request(
        app(&db),
        Method::PATCH,
        "/api/me",
        Some(json!({ "current_password": "password123", "new_password": "newpassword456" })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    // The version bumped and the change time was recorded.
    let (auth_version, changed_at): (i32, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as("SELECT auth_version, password_changed_at FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(auth_version, 1);
    assert!(changed_at.is_some());

    // The old token — including the one used for the change — is rejected
    // with the distinguishable session_expired code.
    let (status, body) = request(app(&db), Method::GET, "/api/me", None, Some(&token)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "session_expired");

    // Signing in with the new password yields a working session.
    let (status, body) = request(
        app(&db),
        Method::POST,
        "/api/auth/login",
        Some(json!({ "email": email, "password": "newpassword456" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let new_token = body["token"].as_str().unwrap();
    let (status, _) = request(app(&db), Method::GET, "/api/me", None, Some(new_token)).await;
    assert_eq!(status, StatusCode::OK);

    // The old password no longer works.
    let (status, _) = request(
        app(&db),
        Method::POST,
        "/api/auth/login",
        Some(json!({ "email": email, "password": "password123" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // The self change is audited (actor = the user themself).
    let (admin_token, _, _) = register_user(&db, "root").await;
    sqlx::query("UPDATE users SET role = 'admin' WHERE handle = 'root'")
        .execute(&db.pool)
        .await
        .unwrap();
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/admin/audit-events?action=password_changed",
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["total"], 1);
    let event = &body["items"][0];
    assert_eq!(event["actor_id"], user_id.to_string());
    assert_eq!(event["target_id"], user_id.to_string());
    assert_eq!(event["detail"]["method"], "self");

    db.cleanup().await;
}

#[tokio::test]
async fn legacy_tokens_without_av_claim_survive_until_a_version_bump() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (_token, _email, user_id) = register_user(&db, "alice").await;

    // A pre-deploy token (no `av` claim) is treated as version 0 and keeps
    // working while the user's auth_version is still 0 — no forced re-login
    // at deploy time.
    let legacy = forge_token(user_id, None);
    let (status, _) = request(app(&db), Method::GET, "/api/me", None, Some(&legacy)).await;
    assert_eq!(status, StatusCode::OK);

    // After a version bump (password change) the same legacy token is stale.
    sqlx::query("UPDATE users SET auth_version = auth_version + 1 WHERE id = $1")
        .bind(user_id)
        .execute(&db.pool)
        .await
        .unwrap();
    let (status, body) = request(app(&db), Method::GET, "/api/me", None, Some(&legacy)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "session_expired");

    db.cleanup().await;
}

#[tokio::test]
async fn token_with_wrong_av_is_rejected() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (_token, _email, user_id) = register_user(&db, "alice").await;

    // A token claiming a future version is not the current one — reject.
    let future = forge_token(user_id, Some(7));
    let (status, body) = request(app(&db), Method::GET, "/api/me", None, Some(&future)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "session_expired");

    // A correctly-versioned forged token is accepted (the gate is the
    // version match, not the issuance path).
    let current = forge_token(user_id, Some(0));
    let (status, _) = request(app(&db), Method::GET, "/api/me", None, Some(&current)).await;
    assert_eq!(status, StatusCode::OK);

    db.cleanup().await;
}
