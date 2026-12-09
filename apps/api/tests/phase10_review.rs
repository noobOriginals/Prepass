//! Reviewer-added Phase 10 tests (kept in-tree as part of the deliverable).
//!
//! These fill gaps the phase's own suite leaves open:
//!   - the audit row of an admin password reset contains NO trace of the
//!     temporary password at the raw-DB level (not just the API shape),
//!   - EVERY outstanding token of a user dies on a self password change
//!     (the phase tests check a single token),
//!   - invalid statement payloads do not consume the statement-creation
//!     budget (enforce runs after validation),
//!   - `SlidingWindow` window expiry + "denied attempts are not recorded"
//!     semantics (the basis of both throttles),
//!   - CSP extraction edge cases: a commented-out `<script>` yields an extra
//!     (harmless) hash while the real boot script is still hashed, and a
//!     `<script>` inside a JS string is consumed as script content — the
//!     same bounds a browser would use.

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

async fn make_user(db: &TestDb, handle: &str) -> (String, String, Uuid) {
    let email = format!("user-{}@example.com", Uuid::new_v4());
    let a = app(db);
    let (status, body) = request(
        &a,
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

async fn make_admin(db: &TestDb, handle: &str) -> String {
    let (token, _, id) = make_user(db, handle).await;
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

// ---------------------------------------------------------------- admin reset: raw-DB audit grep

#[tokio::test]
async fn admin_reset_leaves_no_password_trace_in_the_raw_audit_row() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let admin_token = make_admin(&db, "root").await;
    let (_user_token, _email, user_id) = make_user(&db, "alice").await;
    let app = app(&db);

    let (status, body) = request(
        &app,
        Method::POST,
        &format!("/api/admin/users/{user_id}/reset-password"),
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let temp = body["temp_password"].as_str().expect("temp password");
    assert!(!temp.is_empty());

    // The audit row exists …
    let (action, target_type, target_id, detail_text): (
        String,
        Option<String>,
        Option<Uuid>,
        String,
    ) = sqlx::query_as(
        "SELECT action, target_type, target_id, detail::text \
         FROM audit_events WHERE action = 'admin_password_reset'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(action, "admin_password_reset");
    assert_eq!(target_type.as_deref(), Some("user"));
    assert_eq!(target_id, Some(user_id));

    // … and contains NO trace of the temporary password — not in the JSONB
    // detail (the only free-form column), not in the stored hash, not in any
    // other user column.
    assert!(
        !detail_text.contains(temp),
        "raw audit detail leaked the temp password: {detail_text}"
    );
    assert_eq!(
        detail_text, "{}",
        "reset detail carries no payload: {detail_text}"
    );

    let (password_hash,): (String,) =
        sqlx::query_as("SELECT password_hash FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert!(!password_hash.contains(temp));
    assert_ne!(password_hash, temp);

    db.cleanup().await;
}

// ---------------------------------------------------------------- every outstanding token dies

#[tokio::test]
async fn self_password_change_rejects_every_outstanding_token() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token1, email, _user_id) = make_user(&db, "alice").await;
    let app = app(&db);

    // A second, independent session (login mints a fresh token). Tokens
    // carry no nonce/jti and `iat` has 1-second granularity, so wait past
    // the second boundary to guarantee a distinct token string.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let (status, body) = request(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "email": &email, "password": "password123" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let token2 = body["token"].as_str().unwrap().to_string();
    assert_ne!(token1, token2);

    // Self password change via the first session.
    let (status, body) = request(
        &app,
        Method::PATCH,
        "/api/me",
        Some(json!({ "current_password": "password123", "new_password": "newpassword456" })),
        Some(&token1),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    // EVERY outstanding token is rejected — both sessions, with the
    // distinguishable code.
    for token in [&token1, &token2] {
        let (status, body) = request(&app, Method::GET, "/api/me", None, Some(token)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "body: {body}");
        assert_eq!(body["error"]["code"], "session_expired");
    }

    db.cleanup().await;
}

// ---------------------------------------------------------------- invalid payloads cost no budget

#[tokio::test]
async fn invalid_statement_payloads_do_not_consume_the_creation_budget() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let admin_token = make_admin(&db, "root").await;
    let (user_token, _, _) = make_user(&db, "alice").await;
    let app = app(&db);

    // Budget of exactly 1.
    let (status, _) = request(
        &app,
        Method::PUT,
        "/api/admin/rate-limit/statement_create_per_user_hour",
        Some(json!({ "value": 1 })),
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Invalid payloads are rejected by validation BEFORE the limiter runs —
    // they must not touch the budget.
    let mut no_subtasks = statement_payload("No subtasks");
    no_subtasks["subtasks"] = json!([]);
    for payload in [
        json!({ "title": "", "statement_md": "x", "language": "python", "io_mode": "stdin", "subtasks": [] }),
        no_subtasks,
    ] {
        let (status, _) = request(
            &app,
            Method::POST,
            "/api/statements",
            Some(payload),
            Some(&user_token),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "invalid payload must 400");
    }

    // The budget is intact: one valid creation passes …
    let (status, body) = request(
        &app,
        Method::POST,
        "/api/statements",
        Some(statement_payload("Valid after invalids")),
        Some(&user_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");

    // … and the next one is throttled (budget of 1 now spent).
    let (status, _) = request(
        &app,
        Method::POST,
        "/api/statements",
        Some(statement_payload("Over budget")),
        Some(&user_token),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);

    db.cleanup().await;
}

// ---------------------------------------------------------------- SlidingWindow semantics

#[test]
fn sliding_window_expires_and_denied_attempts_are_not_recorded() {
    use prepass_api::auth::throttle::SlidingWindow;
    use std::time::Duration;

    let window = SlidingWindow::new(Duration::from_millis(300));

    assert!(window.check("k", 1), "first attempt recorded");
    assert!(!window.check("k", 1), "second attempt denied at budget 1");

    // 250 ms in: the t=0 attempt still holds the window. This denial must
    // NOT be recorded — otherwise the check 80 ms later would still be denied.
    std::thread::sleep(Duration::from_millis(250));
    assert!(!window.check("k", 1), "still inside the window");

    // 330 ms after t=0: the only recorded attempt (t=0) has expired, so the
    // attempt is allowed again. If the t≈250 denial had been recorded, this
    // would still be false.
    std::thread::sleep(Duration::from_millis(80));
    assert!(
        window.check("k", 1),
        "window expired — attempt allowed again"
    );

    // Per-key independence at the primitive level.
    assert!(window.check("other", 1));
}

// ---------------------------------------------------------------- CSP extraction edge cases

fn sha256_b64(content: &[u8]) -> String {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    format!(
        "'sha256-{}'",
        base64::engine::general_purpose::STANDARD.encode(Sha256::digest(content))
    )
}

#[test]
fn csp_extraction_handles_commented_and_string_embedded_scripts() {
    let dir = std::env::temp_dir().join(format!("prepass-csp-edge-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();

    // 1. A commented-out `<script>` is still extracted by the scanner (it is
    //    not comment-aware). That yields one EXTRA, harmless hash — the real
    //    boot script is hashed correctly regardless. Browsers ignore hashes
    //    that match no executed script, so this cannot brick the SPA.
    let commented = "<html><body><!-- <script>commented_out()</script> -->\
<script>real_boot()</script></body></html>";
    std::fs::write(dir.join("index.html"), commented).unwrap();
    let hashes = prepass_api::csp::inline_script_hashes(&dir).unwrap();
    assert_eq!(
        hashes.len(),
        2,
        "commented + real script both hashed: {hashes:?}"
    );
    assert!(hashes.contains(&sha256_b64(b"real_boot()")));
    assert!(hashes.contains(&sha256_b64(b"commented_out()")));

    // 2. A `<script>` substring inside a JS string is consumed as script
    //    content (the scanner never rescans inside an element's content) —
    //    the same bounds a browser uses, because only `</script` closes a
    //    script element.
    let embedded = "<html><body><script>var s = \"<script>\"; real();</script>\
<script>second();</script></body></html>";
    std::fs::write(dir.join("index.html"), embedded).unwrap();
    let hashes = prepass_api::csp::inline_script_hashes(&dir).unwrap();
    assert_eq!(
        hashes.len(),
        2,
        "string-embedded tag not rescanned: {hashes:?}"
    );
    assert!(hashes.contains(&sha256_b64(b"var s = \"<script>\"; real();")));
    assert!(hashes.contains(&sha256_b64(b"second();")));

    // 3. An unterminated opening tag aborts the whole extraction → the
    //    caller falls back to 'unsafe-inline' (fail-safe direction).
    let unterminated = "<html><body><script data-x=\"unterminated";
    std::fs::write(dir.join("index.html"), unterminated).unwrap();
    assert!(prepass_api::csp::inline_script_hashes(&dir).is_err());

    std::fs::remove_dir_all(&dir).ok();
}
