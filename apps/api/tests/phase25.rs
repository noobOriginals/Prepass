//! Phase 25 integration tests — profiles, contribution history & reputation.
//!
//! The acceptance bar (AGENTS.md §4 Phase 25):
//!   * the PUBLIC profile renders with no private data (the leak-scan test
//!     greps the response body for email/password-hash/auth_version/user id),
//!     404s unknown handles, and its contribution history is correct
//!     (published + open statements only, with curation states; submission
//!     COUNTS only);
//!   * the reputation awards fire on curation approve (+10) and first
//!     publish (+1), atomic with their mutations, deduped (a republish
//!     awards once; a request cannot be approved twice), and the events log
//!     records both types;
//!   * `users.reputation` always equals the events-sum (the audit-trail
//!     invariant — reputation_events IS the log).
//!
//! The auto-check itself runs in the worker (Docker); these tests insert the
//! pending requests directly (the curation.rs pattern) so the approve/reject
//! paths are exercised without the queue.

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
/// enqueues onto (Phase 17 pattern — never a shared test key).
struct TestHarness {
    router: Router,
    #[allow(dead_code)]
    redis_queue: String,
}

fn app(db: &TestDb, redis_url: &str) -> TestHarness {
    let redis_queue = format!("prepass:judge:test-phase25-{}", Uuid::new_v4().simple());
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
            .join(format!("prepass-phase25-test-{}", Uuid::new_v4()))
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

/// Register a fresh user; returns (token, handle, email, user id).
async fn register_user(db: &TestDb) -> (String, String, String, Uuid) {
    let handle = unique_handle();
    let email = unique_email();
    let (status, body) = request(
        app_no_redis(db).router,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": email, "password": "password123", "handle": handle })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "register failed: {body}");
    let id: Uuid = serde_json::from_value(body["user"]["id"].clone()).unwrap();
    (
        body["token"].as_str().unwrap().to_string(),
        handle,
        email,
        id,
    )
}

/// Register a user and promote them to curator (direct SQL — the role
/// endpoint is Phase 7).
async fn register_curator(db: &TestDb) -> String {
    let (token, handle, _email, _id) = register_user(db).await;
    sqlx::query("UPDATE users SET role = 'curator' WHERE handle = $1")
        .bind(&handle)
        .execute(&db.pool)
        .await
        .unwrap();
    token
}

/// A minimal valid stdin-mode statement body (example + one hidden subtask).
fn statement_body(title: &str) -> Value {
    json!({
        "title": title,
        "statement_md": "Read a line and echo it.",
        "language": "python",
        "io_mode": "stdin",
        "subtasks": [
            {
                "is_example": true,
                "input_text": "1\n",
                "expected_output": "1\n",
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "exact"
            },
            {
                "is_example": false,
                "input_text": "2\n",
                "expected_output": "2\n",
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "exact"
            }
        ]
    })
}

/// Create a statement (draft); returns the slug.
async fn create_statement(db: &TestDb, token: &str, title: &str) -> String {
    let (status, resp) = request(
        app_no_redis(db).router,
        Method::POST,
        "/api/statements",
        Some(statement_body(title)),
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {resp}");
    resp["slug"].as_str().unwrap().to_string()
}

/// Create + publish a statement; returns (slug, statement id).
async fn create_published_statement(db: &TestDb, token: &str, title: &str) -> (String, Uuid) {
    let slug = create_statement(db, token, title).await;
    let (status, resp) = request(
        app_no_redis(db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "publish failed: {resp}");
    let id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    (slug, id)
}

/// The user's reputation column.
async fn reputation_of(db: &TestDb, handle: &str) -> i32 {
    sqlx::query_scalar("SELECT reputation FROM users WHERE handle = $1")
        .bind(handle)
        .fetch_one(&db.pool)
        .await
        .unwrap()
}

/// The user's reputation events (event_type, delta, statement_id), in
/// insertion order.
async fn events_of(db: &TestDb, user_id: Uuid) -> Vec<(String, i32, Option<Uuid>)> {
    sqlx::query_as(
        "SELECT event_type::text, delta, statement_id FROM reputation_events \
         WHERE user_id = $1 ORDER BY created_at, id",
    )
    .bind(user_id)
    .fetch_all(&db.pool)
    .await
    .unwrap()
}

/// Insert a pending curation request directly (bypassing the queue — the
/// curation.rs pattern) with the auto-check outcome set.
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

/// The statement's author id.
async fn author_id(db: &TestDb, statement_id: Uuid) -> Uuid {
    sqlx::query_scalar("SELECT author_id FROM statements WHERE id = $1")
        .bind(statement_id)
        .fetch_one(&db.pool)
        .await
        .unwrap()
}

/// Insert a submission row directly (the profile counts submissions; the
/// queue/worker are not involved).
async fn insert_submission(db: &TestDb, statement_id: Uuid, user_id: Uuid, status: &str) -> Uuid {
    sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO submissions (statement_id, user_id, language, source_file, status) \
         VALUES ($1, $2, 'python', 'solution.py', $3::submission_status) RETURNING id",
    )
    .bind(statement_id)
    .bind(user_id)
    .bind(status)
    .fetch_one(&db.pool)
    .await
    .unwrap()
}

/// GET the public profile (no auth — the endpoint's whole point).
async fn get_profile(db: &TestDb, handle: &str) -> (StatusCode, Value) {
    request(
        app_no_redis(db).router,
        Method::GET,
        &format!("/api/users/{handle}/profile"),
        None,
        None,
    )
    .await
}

// ---------------------------------------------------------------- profile: public surface

#[tokio::test]
async fn profile_renders_public_surface_without_auth() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, handle, _email, _user_id) = register_user(&db).await;
    let (slug, _stmt_id) = create_published_statement(&db, &token, "T25 public").await;

    // NO auth header — the profile is public.
    let (status, body) = get_profile(&db, &handle).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    assert_eq!(body["handle"], handle);
    assert_eq!(body["role"], "user");
    assert!(body["joined_at"].is_string(), "joined date must render");
    // The first publish awarded +1 (the award path ran inside publish).
    assert_eq!(body["reputation"], 1, "first publish awards +1");

    // Contribution history: the published statement with its curation state.
    let statements = body["statements"].as_array().unwrap();
    assert_eq!(statements.len(), 1);
    assert_eq!(statements[0]["slug"], slug);
    assert!(statements[0]["title"].is_string());
    assert_eq!(statements[0]["category"], "user_uploaded");
    assert_eq!(statements[0]["curation_status"], "none");
    assert_eq!(statements[0]["status"], "published");
    assert!(statements[0]["created_at"].is_string());

    // Submission activity: counts only, nothing submitted yet.
    assert_eq!(body["submissions"]["total"], 0);
    assert_eq!(body["submissions"]["scored"], 0);

    db.cleanup().await;
}

#[tokio::test]
async fn profile_leak_scan_carries_no_private_data() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, handle, email, user_id) = register_user(&db).await;
    let (slug, stmt_id) = create_published_statement(&db, &token, "T25 leak scan").await;
    let submission = insert_submission(&db, stmt_id, user_id, "scored").await;

    let (status, body) = get_profile(&db, &handle).await;
    assert_eq!(status, StatusCode::OK);
    let text = body.to_string();

    // The leak rule (the spec's acceptance bar): the public profile carries
    // NO private data — no email, no user id, no password hash, no
    // auth_version, no rate-limit state, no token/secret material.
    for private in [
        email.as_str(),
        &user_id.to_string(),
        &submission.to_string(),
        "password",
        "auth_version",
        "password_hash",
        "rate_limit",
        "token",
        "secret",
    ] {
        assert!(
            !text.to_lowercase().contains(&private.to_lowercase()),
            "the public profile must not carry `{private}` — body: {text}"
        )
    }
    // The statement itself is public (it is the contribution history).
    assert!(text.contains(&slug));

    db.cleanup().await;
}

#[tokio::test]
async fn profile_404_for_unknown_handle() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let (status, body) = get_profile(&db, "nosuchuser").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");
    assert_eq!(body["error"]["code"], "not_found");

    // A handle that exists but with different casing still resolves
    // (handles are stored normalized — the lookup normalizes too).
    let (_token, handle, _email, _id) = register_user(&db).await;
    let (status, _) = get_profile(&db, &handle.to_uppercase()).await;
    assert_eq!(status, StatusCode::OK, "handle lookup is case-insensitive");

    db.cleanup().await;
}

#[tokio::test]
async fn profile_contribution_history_is_published_open_statements_only() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, handle, _email, _id) = register_user(&db).await;

    // (a) published + open → SHOWN.
    let (shown_slug, shown_id) = create_published_statement(&db, &token, "T25 shown").await;
    // (b) draft → private, never on the profile.
    create_statement(&db, &token, "T25 draft").await;
    // (c) published then UNPUBLISHED (draft again) → not shown.
    let unpublished_slug = create_statement(&db, &token, "T25 unpublished").await;
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{unpublished_slug}/publish"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{unpublished_slug}/unpublish"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // (d) published then CLOSED (direct SQL — the moderator close is the
    // admin surface; the lifecycle state is what the profile must respect)
    // → not shown (a takedown must not resurrect on a profile). A closed
    // statement KEEPS status='published' (Phase 18) — closed_at is the
    // carrier, so this is the case the closed_at filter must catch.
    let closed_slug = create_statement(&db, &token, "T25 closed").await;
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{closed_slug}/publish"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    sqlx::query("UPDATE statements SET closed_at = now() WHERE slug = $1")
        .bind(&closed_slug)
        .execute(&db.pool)
        .await
        .unwrap();

    let (status, body) = get_profile(&db, &handle).await;
    assert_eq!(status, StatusCode::OK);
    let statements = body["statements"].as_array().unwrap();
    assert_eq!(
        statements.len(),
        1,
        "only the published + open statement may appear — body: {body}"
    );
    assert_eq!(statements[0]["slug"], shown_slug);
    assert_eq!(statements[0]["category"], "user_uploaded");
    assert_eq!(statements[0]["curation_status"], "none");

    // The curation state rides the contract: approve the shown statement's
    // request → the profile flips to curated/approved (the badge it shows
    // in browse).
    let submitter = author_id(&db, shown_id).await;
    let request_id = insert_pending_request(&db, shown_id, submitter, Some(true)).await;
    set_pending(&db, shown_id).await;
    let curator_token = register_curator(&db).await;
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({ "note": "LGTM" })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    let (status, body) = get_profile(&db, &handle).await;
    assert_eq!(status, StatusCode::OK);
    let statements = body["statements"].as_array().unwrap();
    assert_eq!(statements.len(), 1);
    assert_eq!(statements[0]["category"], "curated");
    assert_eq!(statements[0]["curation_status"], "approved");
    // Reputation arithmetic: three first-publish awards (shown + unpublished
    // + closed — each published exactly once; unpublish/close never revoke)
    // + 10 for the curator approval = 13.
    assert_eq!(body["reputation"], 13);

    db.cleanup().await;
}

#[tokio::test]
async fn profile_submission_activity_is_counts_only() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, handle, _email, user_id) = register_user(&db).await;
    let (_slug, stmt_id) = create_published_statement(&db, &token, "T25 counts").await;

    // Three submissions in mixed states (direct rows — the counts are the
    // public-safe shape; no worker involved).
    let scored = insert_submission(&db, stmt_id, user_id, "scored").await;
    insert_submission(&db, stmt_id, user_id, "failed").await;
    insert_submission(&db, stmt_id, user_id, "queued").await;

    let (status, body) = get_profile(&db, &handle).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["submissions"]["total"], 3);
    assert_eq!(body["submissions"]["scored"], 1);

    // No raw submission data: the response carries no submission ids/rows.
    let text = body.to_string();
    assert!(
        !text.contains(&scored.to_string()),
        "no submission rows on the profile"
    );

    db.cleanup().await;
}

// ---------------------------------------------------------------- awards

#[tokio::test]
async fn first_publish_award_fires_once_per_statement() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, handle, _email, user_id) = register_user(&db).await;
    let slug = create_statement(&db, &token, "T25 dedup").await;

    // Draft: nothing awarded yet.
    assert_eq!(reputation_of(&db, &handle).await, 0);
    assert!(events_of(&db, user_id).await.is_empty());

    // First publish: +1, one event (the audit row).
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(reputation_of(&db, &handle).await, 1);
    let stmt_id = sqlx::query_scalar::<_, Uuid>("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let events = events_of(&db, user_id).await;
    assert_eq!(events.len(), 1, "exactly one award event");
    assert_eq!(events[0], ("first_publish".to_string(), 1, Some(stmt_id)));

    // Unpublish → republish: the statement awards ONCE (the dedup — the
    // partial unique index makes the republish's award insert a no-op).
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/unpublish"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        reputation_of(&db, &handle).await,
        1,
        "unpublish does not revoke"
    );

    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "republish works");
    assert_eq!(
        reputation_of(&db, &handle).await,
        1,
        "republish must NOT award again (dedup per statement)"
    );
    assert_eq!(
        events_of(&db, user_id).await.len(),
        1,
        "the events log still carries exactly one first_publish award"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn first_publish_award_is_per_statement_not_per_user() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, handle, _email, user_id) = register_user(&db).await;
    create_published_statement(&db, &token, "T25 per-stmt a").await;
    create_published_statement(&db, &token, "T25 per-stmt b").await;

    // Two statements → two first-publish awards (the dedup is per
    // (user, statement), not per user).
    assert_eq!(reputation_of(&db, &handle).await, 2);
    let events = events_of(&db, user_id).await;
    assert_eq!(events.len(), 2);
    assert!(events
        .iter()
        .all(|(kind, delta, _)| kind == "first_publish" && *delta == 1));

    db.cleanup().await;
}

/// Reviewer-added (Phase 25 review): the CONCURRENT double-publish race the
/// sequential dedup test cannot reach. Two publishes of the same draft race:
/// both may pass the draft pre-check (the loser's tx then re-sets the same
/// value — the flip is idempotent by design), and the partial unique index +
/// ON CONFLICT DO NOTHING + the affected-row gating must still award EXACTLY
/// ONCE. The assertion holds under either interleaving (both 200, or one 200
/// + one 409 "already published") — the award count is the invariant.
#[tokio::test]
async fn concurrent_double_publish_awards_exactly_once() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, handle, _email, user_id) = register_user(&db).await;
    let slug = create_statement(&db, &token, "T25 concurrent").await;

    // Fire both publishes CONCURRENTLY (one router, cloned for each call —
    // the state/pool is shared, exactly like two real requests).
    let app = app_no_redis(&db).router;
    let url = format!("/api/author/statements/{slug}/publish");
    let (first, second) = tokio::join!(
        request(app.clone(), Method::POST, &url, None, Some(&token)),
        request(app.clone(), Method::POST, &url, None, Some(&token)),
    );

    // Every outcome is legitimate: both 200 (both passed the pre-check; the
    // row lock serialized the flips), or one 200 + one 409 (the loser's
    // pre-check re-read published). Anything else is a bug.
    let responses = [&first, &second];
    eprintln!(
        "race outcomes: {} / {}",
        first.0,
        second.0 // diagnostic: both-200 vs 200+409 interleavings
    );
    for (status, body) in responses {
        assert!(
            matches!(*status, StatusCode::OK | StatusCode::CONFLICT),
            "unexpected status {status}: {body}"
        );
    }

    // The race invariant: exactly ONE award, no matter the interleaving.
    assert_eq!(
        reputation_of(&db, &handle).await,
        1,
        "the racing publishes must award exactly once"
    );
    let events = events_of(&db, user_id).await;
    assert_eq!(
        events.len(),
        1,
        "exactly one first_publish event despite the race"
    );
    assert_eq!(events[0].0, "first_publish");

    db.cleanup().await;
}

#[tokio::test]
async fn curator_accept_awards_ten_atomic_with_approval() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, handle, _email, user_id) = register_user(&db).await;
    let (slug, stmt_id) = create_published_statement(&db, &token, "T25 accepted").await;
    // The publish awarded +1.
    assert_eq!(reputation_of(&db, &handle).await, 1);

    let submitter = author_id(&db, stmt_id).await;
    let request_id = insert_pending_request(&db, stmt_id, submitter, Some(true)).await;
    set_pending(&db, stmt_id).await;
    let curator_token = register_curator(&db).await;

    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({ "note": "well-formed" })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["request"]["decision"], "approved");

    // +10 on top of the +1 first publish — the award committed WITH the
    // approval (same transaction).
    assert_eq!(reputation_of(&db, &handle).await, 11);

    // The events log records BOTH awards (the audit trail).
    let events = events_of(&db, user_id).await;
    assert_eq!(events.len(), 2);
    assert!(events.contains(&("first_publish".to_string(), 1, Some(stmt_id))));
    assert!(events.contains(&("curator_accepted".to_string(), 10, Some(stmt_id))));

    // The reputation bump matches the events sum (the audit invariant).
    let sum: i32 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(delta), 0)::int FROM reputation_events WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(reputation_of(&db, &handle).await, sum);

    // The public profile reflects the award + the curated state.
    let (status, body) = get_profile(&db, &handle).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["reputation"], 11);
    assert_eq!(body["statements"][0]["slug"], slug);
    assert_eq!(body["statements"][0]["category"], "curated");

    db.cleanup().await;
}

#[tokio::test]
async fn curator_accept_is_idempotent_per_request() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, handle, _email, user_id) = register_user(&db).await;
    let (_slug, stmt_id) = create_published_statement(&db, &token, "T25 idempotent").await;
    let submitter = author_id(&db, stmt_id).await;
    let request_id = insert_pending_request(&db, stmt_id, submitter, Some(true)).await;
    set_pending(&db, stmt_id).await;
    let curator_token = register_curator(&db).await;

    // First approval: +10 (on top of the +1 first publish).
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({})),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(reputation_of(&db, &handle).await, 11);

    // Re-approval is impossible (the request is decided — 409), so the
    // award cannot fire twice. Pinned: the counter and the log are unchanged.
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({})),
        Some(&curator_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a request cannot be approved twice"
    );
    assert_eq!(reputation_of(&db, &handle).await, 11);
    let accepted = events_of(&db, user_id)
        .await
        .iter()
        .filter(|(kind, ..)| kind == "curator_accepted")
        .count();
    assert_eq!(
        accepted, 1,
        "exactly one curator_accepted award per approval"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn rejection_awards_no_reputation() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, handle, _email, user_id) = register_user(&db).await;
    let (_slug, stmt_id) = create_published_statement(&db, &token, "T25 rejected").await;
    let submitter = author_id(&db, stmt_id).await;
    let request_id = insert_pending_request(&db, stmt_id, submitter, Some(true)).await;
    set_pending(&db, stmt_id).await;
    let curator_token = register_curator(&db).await;

    // A structured rejection (Phase 24: one failed checklist item).
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/curation/requests/{request_id}/reject"),
        Some(json!({
            "checklist": {
                "clarity": { "passed": true, "note": null },
                "example_quality": { "passed": false, "note": "tighten the example" },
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

    // Only the +1 first publish — a rejection awards nothing.
    assert_eq!(reputation_of(&db, &handle).await, 1);
    let events = events_of(&db, user_id).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, "first_publish");

    db.cleanup().await;
}
