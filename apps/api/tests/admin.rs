//! Admin & moderator tooling integration tests (Phase 7).
//!
//! Covers: role changes (admin-only, own-role guard, immediate effect), the
//! jobs/submissions overview (admin + moderator read, plain users 403), and
//! the rate-limit editor (validation, audit trail, moderator write block).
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
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, value)
}

fn unique_email() -> String {
    format!("user-{}@example.com", Uuid::new_v4())
}

/// Create an admin user; returns (token, id).
async fn make_admin(db: &TestDb, handle: &str) -> (String, Uuid) {
    let email = unique_email();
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
    sqlx::query("UPDATE users SET role = 'admin' WHERE id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap();
    (token, id)
}

/// Create a regular user; returns (token, id, handle).
async fn make_user(db: &TestDb, handle: &str) -> (String, Uuid) {
    let email = unique_email();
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
    (token, id)
}

/// Promote a user to a role directly in the DB (mirrors seed/admin paths).
async fn set_role(db: &TestDb, id: Uuid, role: &str) {
    sqlx::query("UPDATE users SET role = $1::user_role WHERE id = $2")
        .bind(role)
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap();
}

// ---------------------------------------------------------------- role changes

#[tokio::test]
async fn role_change_requires_admin() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, id) = make_user(&db, "alice").await;

    let (status, body) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/admin/users/{id}/role"),
        Some(json!({ "role": "curator" })),
        Some(&token),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "forbidden");

    db.cleanup().await;
}

#[tokio::test]
async fn role_change_works_and_takes_effect_next_request() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, _) = make_admin(&db, "root").await;
    let (user_token, target_id) = make_user(&db, "alice").await;

    let (status, body) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/admin/users/{target_id}/role"),
        Some(json!({ "role": "curator" })),
        Some(&admin_token),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["role"], "curator");
    assert_eq!(body["handle"], "alice");
    // No password hash in the response.
    assert!(!body.to_string().contains("password_hash"));

    // The change takes effect on the target's next request.
    let (status, me) = request(app(&db), Method::GET, "/api/me", None, Some(&user_token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["role"], "curator");

    db.cleanup().await;
}

#[tokio::test]
async fn role_change_rejects_own_role() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, admin_id) = make_admin(&db, "root").await;

    let (status, body) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/admin/users/{admin_id}/role"),
        Some(json!({ "role": "user" })),
        Some(&admin_token),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "bad_request");

    db.cleanup().await;
}

#[tokio::test]
async fn role_change_rejects_invalid_role() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, _) = make_admin(&db, "root").await;
    let (_, target_id) = make_user(&db, "alice").await;

    let (status, body) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/admin/users/{target_id}/role"),
        Some(json!({ "role": "superuser" })),
        Some(&admin_token),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "bad_request");

    db.cleanup().await;
}

#[tokio::test]
async fn role_change_returns_404_for_unknown_user() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, _) = make_admin(&db, "root").await;

    let (status, _) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/admin/users/{}/role", Uuid::new_v4()),
        Some(json!({ "role": "curator" })),
        Some(&admin_token),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

#[tokio::test]
async fn moderator_can_list_users_but_not_change_roles() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, _) = make_admin(&db, "root").await;
    let (moderator_token, moderator_id) = make_user(&db, "mod").await;
    set_role(&db, moderator_id, "moderator").await;

    // Read: moderator can list users.
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/users",
        None,
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert!(body["items"].is_array());

    // Write: moderator cannot change roles.
    let (_, target_id) = make_user(&db, "alice").await;
    let (status, _) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/admin/users/{target_id}/role"),
        Some(json!({ "role": "curator" })),
        Some(&moderator_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Sanity: the admin itself can.
    let (_, target2_id) = make_user(&db, "bob").await;
    let (status, _) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/admin/users/{target2_id}/role"),
        Some(json!({ "role": "curator" })),
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    db.cleanup().await;
}

// ---------------------------------------------------------------- stats

#[tokio::test]
async fn stats_requires_admin_or_moderator() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (user_token, _) = make_user(&db, "alice").await;
    let (mod_token, mod_id) = make_user(&db, "mod").await;
    set_role(&db, mod_id, "moderator").await;
    let (admin_token, _) = make_admin(&db, "root").await;

    let (status, _) = request(
        app(&db),
        Method::GET,
        "/api/admin/stats",
        None,
        Some(&user_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/admin/stats",
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert!(body["users"].is_number());
    assert!(body["submissions"].is_object());
    assert!(body["judge_runs"].is_object());
    assert!(
        body["queue_depth"].is_null(),
        "no queue configured in tests: {body}"
    );
    // Phase 11: the processing-list depth follows the same best-effort
    // contract — present in the payload, null (never a fake 0) when the
    // queue is unreachable/unconfigured.
    assert!(
        body["processing_depth"].is_null(),
        "no queue configured in tests: {body}"
    );

    let (status, _) = request(
        app(&db),
        Method::GET,
        "/api/admin/stats",
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    db.cleanup().await;
}

#[tokio::test]
async fn stats_reflects_submission_counts() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, _) = make_admin(&db, "root").await;
    let (_, user_id) = make_user(&db, "alice").await;

    // Seed a published statement + one scored submission directly.
    let statement_id = Uuid::new_v4();
    let sub_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO statements (id, slug, title, statement_md, language, io_mode, category, status, author_id)
         VALUES ($1, $2, 'Admin stats test', 'text', 'python', 'stdin', 'user_uploaded', 'published', $3)",
    )
    .bind(statement_id)
    .bind(format!("admin-stats-{}", Uuid::new_v4().simple()))
    .bind(user_id)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO submissions (id, statement_id, user_id, language, source_file, status)
         VALUES ($1, $2, $3, 'python', 'test-key', 'scored')",
    )
    .bind(sub_id)
    .bind(statement_id)
    .bind(user_id)
    .execute(&db.pool)
    .await
    .unwrap();

    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/admin/stats",
        None,
        Some(&admin_token),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["users"], 2);
    assert_eq!(body["submissions"]["total"], 1);
    assert_eq!(body["submissions"]["scored"], 1);
    assert_eq!(body["submissions"]["last_hour"], 1);
    assert_eq!(body["submissions"]["last_24h"], 1);

    db.cleanup().await;
}

// ---------------------------------------------------------------- rate limit

#[tokio::test]
async fn rate_limit_list_returns_all_seeded_keys() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, _) = make_admin(&db, "root").await;

    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/admin/rate-limit",
        None,
        Some(&admin_token),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    let items = body
        .as_array()
        .expect("GET /api/admin/rate-limit returns an array");

    // Every key seeded by the migrations is listed, with the documented
    // defaults, sorted by key. (Phase 20 added the on-demand validation
    // budget — migration 0009; Phase 23 added the generator budget —
    // migration 0010; Phase 24 added the curation-comment budget —
    // migration 0011; Phase 27 added the discussion cooldown + daily cap —
    // migration 0014.)
    let by_key: serde_json::Map<String, Value> = items
        .iter()
        .map(|item| (item["key"].as_str().unwrap().to_string(), item.clone()))
        .collect();
    assert_eq!(by_key.len(), 8, "expected the 8 seeded keys: {body}");
    assert_eq!(by_key["submission_per_user_hour"]["value"], 15);
    assert_eq!(by_key["statement_create_per_user_hour"]["value"], 10);
    assert_eq!(by_key["curation_submit_per_user_hour"]["value"], 5);
    assert_eq!(by_key["statement_validate_per_user_hour"]["value"], 10);
    assert_eq!(by_key["statement_generate_per_user_hour"]["value"], 5);
    assert_eq!(by_key["curation_comment_per_user_hour"]["value"], 20);
    assert_eq!(by_key["discussion_comment_cooldown_sec"]["value"], 30);
    assert_eq!(by_key["discussion_comment_per_day"]["value"], 50);
    for item in items {
        assert!(item["updated_by"].is_null(), "never modified yet: {body}");
        assert!(item["updated_at"].is_string());
    }

    db.cleanup().await;
}

#[tokio::test]
async fn rate_limit_update_sets_value_and_audit_trail() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, _) = make_admin(&db, "root").await;

    let (status, body) = request(
        app(&db),
        Method::PUT,
        "/api/admin/rate-limit/submission_per_user_hour",
        Some(json!({ "value": 7 })),
        Some(&admin_token),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["key"], "submission_per_user_hour");
    assert_eq!(body["value"], 7);
    assert_eq!(body["updated_by"]["handle"], "root");

    // Persisted and reflected on read (list shape).
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/admin/rate-limit",
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let entry = body
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["key"] == "submission_per_user_hour")
        .expect("key listed");
    assert_eq!(entry["value"], 7);
    assert_eq!(entry["updated_by"]["handle"], "root");

    // The edit is also in the audit trail with old/new values.
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/admin/audit-events?action=rate_limit_updated",
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["total"], 1);
    let event = &body["items"][0];
    assert_eq!(event["action"], "rate_limit_updated");
    assert_eq!(event["detail"]["key"], "submission_per_user_hour");
    assert_eq!(event["detail"]["old_value"], 15);
    assert_eq!(event["detail"]["new_value"], 7);

    db.cleanup().await;
}

#[tokio::test]
async fn rate_limit_update_validates_value() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, _) = make_admin(&db, "root").await;

    for value in [0, -5, 1001] {
        let (status, _) = request(
            app(&db),
            Method::PUT,
            "/api/admin/rate-limit/submission_per_user_hour",
            Some(json!({ "value": value })),
            Some(&admin_token),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "value {value}");
    }

    // Nothing was written.
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/admin/rate-limit",
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let entry = body
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["key"] == "submission_per_user_hour")
        .expect("key listed");
    assert_eq!(entry["value"], 15);

    db.cleanup().await;
}

#[tokio::test]
async fn rate_limit_update_rejects_unknown_key() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, _) = make_admin(&db, "root").await;

    // The key set is code-defined: an unknown key configures nothing, so it
    // is a 404 — not a silent upsert.
    let (status, _) = request(
        app(&db),
        Method::PUT,
        "/api/admin/rate-limit/not_a_real_key",
        Some(json!({ "value": 5 })),
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

#[tokio::test]
async fn rate_limit_update_requires_admin() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (mod_token, mod_id) = make_user(&db, "mod").await;
    set_role(&db, mod_id, "moderator").await;
    let (user_token, _) = make_user(&db, "alice").await;

    let (status, _) = request(
        app(&db),
        Method::PUT,
        "/api/admin/rate-limit/submission_per_user_hour",
        Some(json!({ "value": 5 })),
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = request(
        app(&db),
        Method::PUT,
        "/api/admin/rate-limit/submission_per_user_hour",
        Some(json!({ "value": 5 })),
        Some(&user_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Moderator can still read the list.
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/admin/rate-limit",
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert!(body.as_array().unwrap().len() >= 3);

    db.cleanup().await;
}

#[tokio::test]
async fn rate_limit_value_is_honored_by_the_submission_path() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, _) = make_admin(&db, "root").await;
    let (user_token, _) = make_user(&db, "alice").await;

    // Create + publish a statement owned by the user.
    let (status, body) = request(
        app(&db),
        Method::POST,
        "/api/statements",
        Some(json!({
            "title": "Add two numbers",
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
        })),
        Some(&user_token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    let slug = body["slug"].as_str().unwrap().to_string();

    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(&user_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Tighten the limit from 15 to 1 — the admin path is the only way to do
    // this, so this also exercises the rate-limit editor.
    let (status, _) = request(
        app(&db),
        Method::PUT,
        "/api/admin/rate-limit/submission_per_user_hour",
        Some(json!({ "value": 1 })),
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // First submission attempt is allowed by the limit (the queue is down in
    // tests, so the request fails at enqueue → 503, but the hourly budget is
    // consumed by the persisted submission).
    let (status, _) = multipart_submit(
        &app(&db),
        &slug,
        &user_token,
        "solution.py",
        b"a, b = map(int, input().split())\nprint(a + b)\n",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "expected 503 (queue unavailable)"
    );

    // Second attempt must be rejected by the configured limit.
    let (status, body) = multipart_submit(
        &app(&db),
        &slug,
        &user_token,
        "solution.py",
        b"a, b = map(int, input().split())\nprint(a + b)\n",
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "body: {body}");
    assert_eq!(body["error"]["code"], "rate_limited");

    db.cleanup().await;
}

/// Multipart upload of a single source file — same shape as the submission
/// flow tests (helpers duplicated to keep this test self-contained).
async fn multipart_submit(
    app: &Router,
    slug: &str,
    token: &str,
    filename: &str,
    content: &[u8],
) -> (StatusCode, Value) {
    let boundary = format!("----adminttest-{:032x}", Uuid::new_v4().as_u128());
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(content);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/statements/{slug}/submissions"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, value)
}

// ---------------------------------------------------------------- audit events (Phase 10)

#[tokio::test]
async fn role_change_records_audit_event() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, admin_id) = make_admin(&db, "root").await;
    let (_user_token, user_id) = make_user(&db, "alice").await;

    let (status, _) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/admin/users/{user_id}/role"),
        Some(json!({ "role": "curator" })),
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/admin/audit-events",
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["total"], 1);
    let event = &body["items"][0];
    assert_eq!(event["action"], "role_changed");
    assert_eq!(event["actor_id"], admin_id.to_string());
    assert_eq!(event["actor_handle"], "root");
    assert_eq!(event["target_type"], "user");
    assert_eq!(event["target_id"], user_id.to_string());
    assert_eq!(event["detail"]["from"], "user");
    assert_eq!(event["detail"]["to"], "curator");
    assert!(event["created_at"].is_string());

    db.cleanup().await;
}

#[tokio::test]
async fn audit_events_require_admin() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, _) = make_admin(&db, "root").await;
    let (mod_token, mod_id) = make_user(&db, "mod").await;
    set_role(&db, mod_id, "moderator").await;
    let (user_token, _) = make_user(&db, "alice").await;

    // Admin reads fine.
    let (status, _) = request(
        app(&db),
        Method::GET,
        "/api/admin/audit-events",
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Moderators and plain users are refused (the trail is admin-only).
    let (status, _) = request(
        app(&db),
        Method::GET,
        "/api/admin/audit-events",
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = request(
        app(&db),
        Method::GET,
        "/api/admin/audit-events",
        None,
        Some(&user_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    db.cleanup().await;
}

#[tokio::test]
async fn audit_events_filter_and_pagination() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, _) = make_admin(&db, "root").await;

    // Produce 3 role changes + 1 rate-limit edit, interleaved.
    for handle in ["au1", "au2", "au3"] {
        let (_, user_id) = make_user(&db, handle).await;
        let (status, _) = request(
            app(&db),
            Method::PATCH,
            &format!("/api/admin/users/{user_id}/role"),
            Some(json!({ "role": "curator" })),
            Some(&admin_token),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    let (status, _) = request(
        app(&db),
        Method::PUT,
        "/api/admin/rate-limit/statement_create_per_user_hour",
        Some(json!({ "value": 9 })),
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Unfiltered: all 4 events, newest first. The "newest first" contract is
    // asserted on the timestamps themselves (monotonically non-increasing),
    // not on a fixed position — `created_at` can tie between two fast
    // inserts and the `id DESC` tiebreak is a random UUID, so positional
    // assertions would be flaky. Exact per-action counts are deterministic.
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/admin/audit-events",
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["total"], 4);
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);

    // Newest first: created_at is non-increasing across the page.
    let times: Vec<chrono::DateTime<chrono::Utc>> = items
        .iter()
        .map(|e| {
            chrono::DateTime::parse_from_rfc3339(e["created_at"].as_str().unwrap())
                .unwrap()
                .with_timezone(&chrono::Utc)
        })
        .collect();
    for pair in times.windows(2) {
        assert!(
            pair[0] >= pair[1],
            "audit events must be newest-first: {:?} then {:?}",
            pair[0],
            pair[1]
        );
    }

    // Exact composition: 3 role changes + 1 rate-limit edit.
    let role_changes = items
        .iter()
        .filter(|e| e["action"] == "role_changed")
        .count();
    let limit_edits = items
        .iter()
        .filter(|e| e["action"] == "rate_limit_updated")
        .count();
    assert_eq!(role_changes, 3);
    assert_eq!(limit_edits, 1);

    // Filtered by action.
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/admin/audit-events?action=role_changed",
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 3);
    assert_eq!(body["items"].as_array().unwrap().len(), 3);

    // Pagination: page size 2 → 2 pages.
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/admin/audit-events?per_page=2&page=2",
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 4);
    assert_eq!(body["items"].as_array().unwrap().len(), 2);
    assert_eq!(body["page"], 2);

    db.cleanup().await;
}

// ---------------------------------------------------------------- admin password reset (Phase 10)

#[tokio::test]
async fn admin_reset_password_invalidates_sessions_and_audits() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, admin_id) = make_admin(&db, "root").await;
    let (user_token, user_id) = make_user(&db, "alice").await;

    // The user's session works before the reset.
    let (status, _) = request(app(&db), Method::GET, "/api/me", None, Some(&user_token)).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/admin/users/{user_id}/reset-password"),
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["user"]["id"], user_id.to_string());

    // A server-generated one-time temp password (spec floor ≥16 chars).
    let temp = body["temp_password"].as_str().expect("temp password");
    assert!(
        temp.chars().count() >= 16,
        "temp password too short: {temp}"
    );

    // The temp password is never stored in plaintext; the version bumped.
    let (hash, auth_version, changed_at): (String, i32, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as(
            "SELECT password_hash, auth_version, password_changed_at FROM users WHERE id = $1",
        )
        .bind(user_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_ne!(hash, temp, "temp password must not be stored in plaintext");
    assert_eq!(auth_version, 1);
    assert!(changed_at.is_some());

    // Every outstanding session of the user is dead: the old token is
    // rejected with the distinguishable session_expired code.
    let (status, body) = request(app(&db), Method::GET, "/api/me", None, Some(&user_token)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "session_expired");

    // The user can sign in with the temp password and the new session works.
    let email: String = sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let (status, body) = request(
        app(&db),
        Method::POST,
        "/api/auth/login",
        Some(json!({ "email": email, "password": temp })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let new_token = body["token"].as_str().unwrap();
    let (status, _) = request(app(&db), Method::GET, "/api/me", None, Some(new_token)).await;
    assert_eq!(status, StatusCode::OK);

    // The reset is in the audit trail (actor = admin, target = user, no
    // password anywhere in the event).
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/admin/audit-events?action=admin_password_reset",
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 1);
    let event = &body["items"][0];
    assert_eq!(event["actor_id"], admin_id.to_string());
    assert_eq!(event["target_type"], "user");
    assert_eq!(event["target_id"], user_id.to_string());
    assert!(
        !body.to_string().contains(temp),
        "audit event leaked the temp password"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn admin_reset_password_404_for_unknown_user() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (admin_token, _) = make_admin(&db, "root").await;

    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/admin/users/{}/reset-password", Uuid::new_v4()),
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

#[tokio::test]
async fn admin_reset_password_requires_admin() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (mod_token, mod_id) = make_user(&db, "mod").await;
    set_role(&db, mod_id, "moderator").await;
    let (user_token, user_id) = make_user(&db, "alice").await;

    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/admin/users/{user_id}/reset-password"),
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/admin/users/{user_id}/reset-password"),
        None,
        Some(&user_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    db.cleanup().await;
}
