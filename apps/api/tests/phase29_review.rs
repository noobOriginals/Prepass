//! Phase 29 REVIEW tests (added by the phase-29 reviewer — kept in the repo
//! as deliverable regression protection).
//!
//! Covers the one documented opt-out decision the phase-29 suite did NOT
//! pin: the admin exception is ADMINS ONLY — a MODERATOR caller does NOT
//! see opted-out rows (the spec's "opt-out honored (except self/admin
//! views)"; the implementer's documented narrowing keeps moderators out of
//! the exception). A future widening of the predicate to moderators would
//! silently leak opted-out users' handles/scores to a staff role that the
//! decision explicitly excludes — this test fails if that happens.
//!
//! Also re-pins the self-view guarantee on the GLOBAL board for the opted-out
//! caller (rank + `you` survive the exclusion) — the statement-board variant
//! is covered by phase29.rs; the global variant deserves its own pin because
//! the two boards carry SEPARATE visibility predicates (the bind positions
//! differ — a drift between them is exactly the kind of bug this guards).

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
        redis_queue: "prepass:judge:test-phase29-review".to_string(),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-phase29-review-{}", Uuid::new_v4()))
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

/// Register a fresh user and return (token, handle, id).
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

/// Set a role directly (the role machinery itself is covered elsewhere).
async fn set_role(db: &TestDb, user_id: Uuid, role: &str) {
    sqlx::query("UPDATE users SET role = $1::user_role WHERE id = $2")
        .bind(role)
        .bind(user_id)
        .execute(&db.pool)
        .await
        .unwrap();
}

/// Seed a published + open statement (the global board's counted shape).
async fn seed_open_statement(db: &TestDb, author_id: Uuid) -> (Uuid, String) {
    let slug = format!("lb-rev-{}", &Uuid::new_v4().simple().to_string()[..12]);
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, category, status, \
                                  author_id) \
         VALUES ($1, 'LB-REV', 'lb-rev', 'python', 'stdin', 'user_uploaded', 'published', $2) \
         RETURNING id",
    )
    .bind(&slug)
    .bind(author_id)
    .fetch_one(&db.pool)
    .await
    .expect("seed statement");
    (id, slug)
}

/// Seed a scores row with explicit best/latest values.
async fn seed_score(db: &TestDb, user_id: Uuid, statement_id: Uuid, best: f64) {
    sqlx::query(
        "INSERT INTO scores (user_id, statement_id, best_score, best_achieved_at, \
                              latest_score, latest_achieved_at) \
         VALUES ($1, $2, $3, '2026-06-01T00:00:00Z', $3, '2026-06-01T00:00:00Z')",
    )
    .bind(user_id)
    .bind(statement_id)
    .bind(best)
    .execute(&db.pool)
    .await
    .expect("seed score");
}

#[tokio::test]
async fn moderator_is_not_part_of_the_opt_out_admin_exception() {
    let db = TestDb::new().await.expect("test db");
    let (_author_token, _author, author_id) = register_user(&db).await;
    let (stmt_id, slug) = seed_open_statement(&db, author_id).await;

    let (_alice_token, alice, alice_id) = register_user(&db).await;
    let (bob_token, bob, bob_id) = register_user(&db).await;
    let (mod_token, _mod_handle, mod_id) = register_user(&db).await;
    set_role(&db, mod_id, "moderator").await;

    // alice 100, bob 95 — then bob opts out.
    seed_score(&db, alice_id, stmt_id, 100.0).await;
    seed_score(&db, bob_id, stmt_id, 95.0).await;
    let (status, body) = request(
        app(&db),
        Method::PATCH,
        "/api/me",
        Some(json!({ "leaderboard_opt_out": true })),
        Some(&bob_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "PATCH /me failed: {body}");
    assert_eq!(body["leaderboard_opt_out"], true);

    // --- THE PER-STATEMENT BOARD -----------------------------------------
    // The moderator is NOT an exception holder: bob's row stays hidden.
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}/leaderboard"),
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(
        entries.len(),
        1,
        "the admin exception is ADMINS ONLY — a moderator must NOT see \
         opted-out rows (the documented narrowing)"
    );
    assert_eq!(entries[0]["handle"], alice);
    assert!(
        !entries.iter().any(|e| e["handle"] == bob),
        "the opted-out user's handle/scores must not ride a moderator's board"
    );
    // The rank population is unchanged (opt-out hides rows, never reshuffles).
    assert_eq!(body["participants"], 2);
    assert!(
        body["you"].is_null(),
        "the moderator has no score of their own"
    );

    // The opted-out caller's SELF view still carries their own row + rank.
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}/leaderboard"),
        None,
        Some(&bob_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "the self view adds the hidden row back");
    let bob_row = entries
        .iter()
        .find(|e| e["handle"] == bob)
        .expect("bob's own row rides his self view");
    assert!(bob_row["is_you"].as_bool().unwrap());
    assert_eq!(bob_row["rank"], 2);
    assert_eq!(body["you"]["rank"], 2);
    assert_eq!(body["you"]["opted_out"], true);

    // --- THE GLOBAL BOARD (the separate predicate — pinned too) -----------
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/leaderboards",
        None,
        Some(&mod_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(
        entries.len(),
        1,
        "the moderator exception does NOT exist on the global board either"
    );
    assert_eq!(entries[0]["handle"], alice);
    assert_eq!(body["participants"], 2, "the rank population is unchanged");

    // bob's global self view: true rank 2 + the opted-out flag.
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/leaderboards",
        None,
        Some(&bob_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["you"]["rank"], 2);
    assert_eq!(body["you"]["total"], 95.0);
    assert_eq!(body["you"]["opted_out"], true);

    // Sanity: an ADMIN (the actual exception holder) DOES see bob — this is
    // what makes the moderator assertion above meaningful.
    let (admin_token, _admin, admin_id) = register_user(&db).await;
    set_role(&db, admin_id, "admin").await;
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/leaderboards",
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(
        body["entries"].as_array().unwrap().len(),
        2,
        "admins see everyone — the exception is real for admins"
    );

    db.cleanup().await;
}
