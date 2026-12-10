//! Phase 30 integration tests: timed practice sessions.
//!
//! Covers the acceptance bar (AGENTS.md §4 Phase 30):
//!   * session lifecycle — start (pick problems; ONE active per user → 409;
//!     the budget bounds; the statement visibility rule), the active
//!     session (current/detail), end (→ the stored summary), abandon
//!     (→ abandoned; terminal states are immutable);
//!   * the summary ACCURACY — seeded submissions → the per-problem bests
//!     are the highest aggregate pct among the session-tagged submissions
//!     (each submission's LATEST judge run — never a read of `scores`, the
//!     Phase 29 handoff), the attempts count (scored or not), the tie →
//!     earliest submission, the totals (sum / average over ALL problems /
//!     problems_scored / attempts), the elapsed time; cross-session and
//!     untagged submissions never count;
//!   * submission tagging — the submit endpoint tags (validates the session
//!     belongs to the caller → 404, is active → 409, includes the statement
//!     → 400, malformed → 400); untagged submissions unaffected; failed
//!     validations create no submission row (the check runs before the
//!     rate limit + the INSERT);
//!   * the history — paginated, newest first, caller-scoped, carries the
//!     stored summary;
//!   * the hidden-subtask rule — the session DTOs + the summary carry
//!     public statement shapes / scores / titles only (the recursive
//!     leak scan).
//!
//! The judge_runs/subtask_results rows are seeded with direct SQL (the
//! worker's writes are pinned by the worker suite — the same "seed the
//! outcome, test the surface" stance as the phase-29 tests). The tagging
//! round-trip goes through the REAL submit endpoint (needs REDIS_URL — the
//! enqueue succeeds onto a dedicated test queue; skipped without it, the
//! same pattern as tests/submissions.rs).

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
    // The session endpoints never enqueue; the tagging round-trip does (the
    // real submit path) — Redis from the environment when available, the
    // tagging tests skip without it (the tests/submissions.rs pattern).
    let config = Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: TEST_SECRET.to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        redis_url: std::env::var("REDIS_URL").unwrap_or_default(),
        redis_queue: format!("prepass:judge:test-phase30-{}", Uuid::new_v4().simple()),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-phase30-test-{}", Uuid::new_v4()))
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

/// A multipart body carrying the `file` field + the OPTIONAL
/// `practice_session_id` text field (the Phase 30 tag). The boundary is
/// unique per call (the tests/submissions.rs shape).
fn multipart_with_session(
    filename: &str,
    content: &[u8],
    practice_session_id: Option<&str>,
) -> (String, Vec<u8>) {
    let boundary = format!("----prepasstest-{:032x}", Uuid::new_v4().as_u128());
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(content);
    if let Some(session_id) = practice_session_id {
        body.extend_from_slice(
            format!(
                "\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"practice_session_id\"\r\n\r\n{session_id}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn submit_with_session(
    app: Router,
    slug: &str,
    token: &str,
    practice_session_id: Option<&str>,
) -> (StatusCode, Value) {
    let (content_type, body) =
        multipart_with_session("solution.py", b"print(1)\n", practice_session_id);
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/statements/{slug}/submissions"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .unwrap();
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

/// Register a fresh user; returns (token, id).
async fn register_user(db: &TestDb) -> (String, Uuid) {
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
    (body["token"].as_str().unwrap().to_string(), id)
}

/// Seed a statement directly (the lifecycle itself is covered by the
/// statements tests — the session tests only need the visibility states).
async fn seed_statement(
    db: &TestDb,
    author_id: Uuid,
    status: &str,
    closed: bool,
) -> (Uuid, String) {
    let slug = format!("p30-{}", &Uuid::new_v4().simple().to_string()[..12]);
    let title = format!("P30 {}", &Uuid::new_v4().simple().to_string()[..8]);
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, category, status, \
                                  author_id, closed_at) \
         VALUES ($1, $2, 'md', 'python', 'stdin', 'user_uploaded', $3::statement_status, $4, \
                 CASE WHEN $5 THEN now() END) \
         RETURNING id",
    )
    .bind(&slug)
    .bind(&title)
    .bind(status)
    .bind(author_id)
    .bind(closed)
    .fetch_one(&db.pool)
    .await
    .expect("seed statement");
    (id, slug)
}

/// Start a practice session through the API; returns (status, body).
async fn start_session(
    db: &TestDb,
    token: &str,
    budget: i32,
    slugs: &[&str],
) -> (StatusCode, Value) {
    request(
        app(db),
        Method::POST,
        "/api/practice/sessions",
        Some(json!({ "time_budget_minutes": budget, "statement_slugs": slugs })),
        Some(token),
    )
    .await
}

/// The session id of a start response (201).
fn session_id_of(body: &Value) -> Uuid {
    body["id"]
        .as_str()
        .expect("session id")
        .parse()
        .expect("uuid")
}

/// Seed a submission (optionally tagged to a session) with an explicit age.
async fn seed_submission(
    db: &TestDb,
    user_id: Uuid,
    statement_id: Uuid,
    session_id: Option<Uuid>,
    status: &str,
    minutes_ago: i64,
) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO submissions (id, statement_id, user_id, language, source_file, status, \
                                  practice_session_id, created_at) \
         VALUES ($1, $2, $3, 'python', 'x.py', $4::submission_status, $5, \
                 now() - make_interval(mins => $6))",
    )
    .bind(id)
    .bind(statement_id)
    .bind(user_id)
    .bind(status)
    .bind(session_id)
    .bind(minutes_ago as i32)
    .execute(&db.pool)
    .await
    .expect("seed submission");
    id
}

/// Seed a judge run for a submission with the given aggregate (NULL = the
/// run never scored) + an explicit age (the latest-run + tie rules read
/// created_at).
async fn seed_judge_run(
    db: &TestDb,
    submission_id: Uuid,
    aggregate: Option<f64>,
    minutes_ago: i64,
) {
    sqlx::query(
        "INSERT INTO judge_runs (submission_id, status, aggregate_score, duration_ms, created_at) \
         VALUES ($1, 'scored', $2, 100, now() - make_interval(mins => $3))",
    )
    .bind(submission_id)
    .bind(aggregate)
    .bind(minutes_ago as i32)
    .execute(&db.pool)
    .await
    .expect("seed judge run");
}

/// The pinned top-level key set of the session detail DTO (the leak rule:
/// lifecycle fields + items + summary ONLY — no hidden subtask data, no
/// user data beyond the public item statements).
fn assert_detail_keys(detail: &Value) {
    let mut keys: Vec<&str> = detail
        .as_object()
        .expect("detail object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "elapsed_seconds",
            "ended_at",
            "id",
            "items",
            "started_at",
            "status",
            "summary",
            "time_budget_minutes"
        ],
        "the session detail key set must not drift (the leak pin)"
    );
}

/// Recursive scan for hidden-subtask / private keys in any session response
/// (the phase-29 key-set pattern, generalized: the whole tree is scanned —
/// items carry the PUBLIC statement summary, the summary carries
/// scores/titles only).
fn assert_no_hidden_data(value: &Value) {
    const FORBIDDEN: &[&str] = &[
        "input_text",
        "expected_output",
        "input_files",
        "expected_files",
        "statement_md",
        "evaluator_source",
        "email",
        "password_hash",
        "auth_version",
        "generator_source",
    ];
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                assert!(
                    !FORBIDDEN.contains(&key.as_str()),
                    "hidden/private key {key} must never ride a session response"
                );
                assert_no_hidden_data(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                assert_no_hidden_data(item);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- lifecycle: start

#[tokio::test]
async fn session_start_creates_the_session_with_its_fixed_items() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, user_id) = register_user(&db).await;
    let (_id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;
    let (_id_b, slug_b) = seed_statement(&db, user_id, "published", false).await;

    let (status, body) = start_session(&db, &token, 60, &[&slug_a, &slug_b]).await;
    assert_eq!(status, StatusCode::CREATED, "start failed: {body}");
    assert_eq!(body["status"], "active");
    assert_eq!(body["time_budget_minutes"], 60);
    assert!(body["ended_at"].is_null());
    assert!(body["summary"].is_null());
    assert!(body["elapsed_seconds"].as_i64().unwrap() >= 0);
    // The pick order IS the problem order (positions 0..n-1, fixed at start).
    assert_eq!(body["items"].as_array().unwrap().len(), 2);
    assert_eq!(body["items"][0]["position"], 0);
    assert_eq!(body["items"][0]["statement"]["slug"], slug_a);
    assert_eq!(body["items"][1]["position"], 1);
    assert_eq!(body["items"][1]["statement"]["slug"], slug_b);
    // The leak pin: the detail carries public shapes only.
    assert_detail_keys(&body);
    assert_no_hidden_data(&body);

    // The DB rows: the session + the items (dense positions).
    let session_id = session_id_of(&body);
    let (user, budget, db_status): (Uuid, i32, String) = sqlx::query_as(
        "SELECT user_id, time_budget_minutes, status::text FROM practice_sessions WHERE id = $1",
    )
    .bind(session_id)
    .fetch_one(&db.pool)
    .await
    .expect("session row");
    assert_eq!(user, user_id);
    assert_eq!(budget, 60);
    assert_eq!(db_status, "active");
    let positions: Vec<i32> = sqlx::query_scalar(
        "SELECT position FROM practice_session_items WHERE session_id = $1 ORDER BY position",
    )
    .bind(session_id)
    .fetch_all(&db.pool)
    .await
    .expect("items");
    assert_eq!(positions, vec![0, 1]);

    db.cleanup().await;
}

#[tokio::test]
async fn session_start_one_active_per_user_409() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, user_id) = register_user(&db).await;
    let (_id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;
    let (_id_b, slug_b) = seed_statement(&db, user_id, "published", false).await;

    let (status, body) = start_session(&db, &token, 30, &[&slug_a]).await;
    assert_eq!(status, StatusCode::CREATED, "first start failed: {body}");
    let session_id = session_id_of(&body);

    // A second start while one is active → 409 (the documented rule — the
    // user must end or abandon first; NO auto-abandon).
    let (status, body) = start_session(&db, &token, 30, &[&slug_b]).await;
    assert_eq!(status, StatusCode::CONFLICT, "second start: {body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("end or abandon"),
        "the 409 must point at ending/abandoning: {body}"
    );

    // Another USER can start their own active session (the rule is per-user).
    let (other_token, _) = register_user(&db).await;
    let (status, _) = start_session(&db, &other_token, 30, &[&slug_b]).await;
    assert_eq!(status, StatusCode::CREATED, "other user's start: {body}");

    // After ENDING, a new start succeeds.
    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/practice/sessions/{session_id}/end"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = start_session(&db, &token, 45, &[&slug_b]).await;
    assert_eq!(status, StatusCode::CREATED, "start after end: {body}");

    db.cleanup().await;
}

#[tokio::test]
async fn session_start_budget_bounds() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, user_id) = register_user(&db).await;
    let (_id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;

    // Outside 5..=480 → 400 (the documented bounds — minutes).
    for budget in [4, 0, -5, 481, 10_000] {
        let (status, body) = start_session(&db, &token, budget, &[&slug_a]).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "budget {budget} must be rejected: {body}"
        );
    }
    // No session was created by the rejected starts.
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM practice_sessions WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(count, 0, "rejected starts must not create sessions");

    // The bounds themselves are accepted (5 and 480).
    let (status, body) = start_session(&db, &token, 5, &[&slug_a]).await;
    assert_eq!(status, StatusCode::CREATED, "budget 5: {body}");
    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/practice/sessions/{}/abandon", session_id_of(&body)),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = start_session(&db, &token, 480, &[&slug_a]).await;
    assert_eq!(status, StatusCode::CREATED, "budget 480: {body}");

    db.cleanup().await;
}

#[tokio::test]
async fn session_start_slug_rules() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, user_id) = register_user(&db).await;
    let (_id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;
    let (_draft_id, draft_slug) = seed_statement(&db, user_id, "draft", false).await;
    let (_closed_id, closed_slug) = seed_statement(&db, user_id, "published", true).await;
    let unknown_slug = "p30-does-not-exist".to_string();

    // Empty pick → 400.
    let (status, body) = start_session(&db, &token, 30, &[]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "empty pick: {body}");

    // Over the documented cap (20) → 400.
    let many: Vec<String> = (0..21).map(|i| format!("{slug_a}-{i}")).collect();
    let many_refs: Vec<&str> = many.iter().map(String::as_str).collect();
    let (status, body) = start_session(&db, &token, 30, &many_refs).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "over cap: {body}");

    // Duplicate slugs → 400.
    let (status, body) = start_session(&db, &token, 30, &[&slug_a, &slug_a]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "duplicate: {body}");

    // Invisible statements (draft / closed / missing) → 404 — the repo-wide
    // convention (the collection items use the same rule).
    for bad in [&draft_slug, &closed_slug, &unknown_slug] {
        let (status, body) = start_session(&db, &token, 30, &[bad]).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "invisible statement {bad} must 404: {body}"
        );
    }
    // A mixed pick (one valid + one invisible) → 404, NOTHING created (the
    // validation runs before the INSERT — the session is all-or-nothing).
    let (status, _) = start_session(&db, &token, 30, &[&slug_a, &draft_slug]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM practice_sessions WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(count, 0, "a rejected start must not create a session");

    // Unknown body fields are rejected (the typed-contract convention).
    let (status, body) = request(
        app(&db),
        Method::POST,
        "/api/practice/sessions",
        Some(json!({
            "time_budget_minutes": 30,
            "statement_slugs": [slug_a],
            "extra": true
        })),
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "unknown field: {body}"
    );

    db.cleanup().await;
}

// ---------------------------------------------------------------- lifecycle: current / detail

#[tokio::test]
async fn session_current_returns_the_active_session_or_null() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, user_id) = register_user(&db).await;
    let (other_token, _) = register_user(&db).await;
    let (_id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;

    // No session → 200 + null (the documented shape — NOT a 404).
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/practice/sessions/current",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.is_null(), "no active session → null: {body}");

    // Unauthenticated → 401.
    let (status, _) = request(
        app(&db),
        Method::GET,
        "/api/practice/sessions/current",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // After the start → the active session with items + the live elapsed.
    let (status, _body) = start_session(&db, &token, 30, &[&slug_a]).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, current) = request(
        app(&db),
        Method::GET,
        "/api/practice/sessions/current",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(current["status"], "active");
    assert_eq!(current["time_budget_minutes"], 30);
    assert!(current["elapsed_seconds"].as_i64().unwrap() >= 0);
    assert_eq!(current["items"].as_array().unwrap().len(), 1);
    assert_detail_keys(&current);

    // Per-caller isolation: the other user sees null (their own empty state).
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/practice/sessions/current",
        None,
        Some(&other_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.is_null(), "current is per-caller: {body}");

    // After the end → current is null again (the session is terminal).
    let session_id = session_id_of(&current);
    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/practice/sessions/{session_id}/end"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/practice/sessions/current",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.is_null(), "a terminal session is not current: {body}");

    db.cleanup().await;
}

#[tokio::test]
async fn session_detail_is_owner_only() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, user_id) = register_user(&db).await;
    let (stranger_token, _) = register_user(&db).await;
    let (_id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;

    let (status, body) = start_session(&db, &token, 30, &[&slug_a]).await;
    assert_eq!(status, StatusCode::CREATED);
    let session_id = session_id_of(&body);

    // Owner → 200.
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/practice/sessions/{session_id}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Stranger → 404 (existence hidden — the repo-wide convention for
    // owner-only resources; a 403 would leak that the session exists).
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/practice/sessions/{session_id}"),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Missing → 404 (the same shape — no existence leak between the two).
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/practice/sessions/{}", Uuid::new_v4()),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Unauthenticated → 401.
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/practice/sessions/{session_id}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    db.cleanup().await;
}

// ---------------------------------------------------------------- lifecycle: end / abandon

#[tokio::test]
async fn session_end_stores_an_accurate_summary() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, user_id) = register_user(&db).await;
    let (id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;
    let (id_b, slug_b) = seed_statement(&db, user_id, "published", false).await;
    let (_id_c, slug_c) = seed_statement(&db, user_id, "published", false).await;
    let (id_d, slug_d) = seed_statement(&db, user_id, "published", false).await;

    // A session over FOUR problems (A..D), budget 60.
    let (status, body) =
        start_session(&db, &token, 60, &[&slug_a, &slug_b, &slug_c, &slug_d]).await;
    assert_eq!(status, StatusCode::CREATED);
    let session_id = session_id_of(&body);

    // Backdate the start so the elapsed time is verifiable (45 minutes ago).
    sqlx::query(
        "UPDATE practice_sessions SET started_at = now() - interval '45 minutes' WHERE id = $1",
    )
    .bind(session_id)
    .execute(&db.pool)
    .await
    .unwrap();

    // ---- A: three tagged submissions — best 80 (sub2's latest run), one
    // unscored attempt (sub3), plus a SUPERSEDED earlier run on sub2 (30 →
    // 80: the LATEST run wins, not the max across runs).
    let sub1 = seed_submission(&db, user_id, id_a, Some(session_id), "scored", 40).await;
    seed_judge_run(&db, sub1, Some(40.0), 39).await;
    let sub2 = seed_submission(&db, user_id, id_a, Some(session_id), "scored", 30).await;
    seed_judge_run(&db, sub2, Some(30.0), 29).await;
    seed_judge_run(&db, sub2, Some(80.0), 28).await;
    // sub3: NO judge run — an attempt that never scored.
    seed_submission(&db, user_id, id_a, Some(session_id), "queued", 20).await;

    // ---- B: the TIE — two submissions both at 80; the EARLIEST wins
    // (sub4 created before sub5).
    let sub4 = seed_submission(&db, user_id, id_b, Some(session_id), "scored", 25).await;
    seed_judge_run(&db, sub4, Some(80.0), 24).await;
    let sub5 = seed_submission(&db, user_id, id_b, Some(session_id), "scored", 15).await;
    seed_judge_run(&db, sub5, Some(80.0), 14).await;

    // ---- C: NO submissions at all (attempts 0, best null — still counts
    // in the average denominator).

    // ---- D: the LATEST-run rule, starkly — the FIRST run scored 90, the
    // latest only 10: D's best is 10 (the results page's rule), NOT 90.
    let sub8 = seed_submission(&db, user_id, id_d, Some(session_id), "scored", 10).await;
    seed_judge_run(&db, sub8, Some(90.0), 9).await;
    seed_judge_run(&db, sub8, Some(10.0), 8).await;

    // ---- Decoys that must NEVER count: a submission tagged to a DIFFERENT
    // session, and an untagged one — both at 100 on statement A.
    let (other_token, other_id) = register_user(&db).await;
    let (status, other_body) = start_session(&db, &other_token, 30, &[&slug_a]).await;
    assert_eq!(status, StatusCode::CREATED);
    let other_session = session_id_of(&other_body);
    let decoy1 = seed_submission(&db, other_id, id_a, Some(other_session), "scored", 5).await;
    seed_judge_run(&db, decoy1, Some(100.0), 4).await;
    let decoy2 = seed_submission(&db, user_id, id_a, None, "scored", 3).await;
    seed_judge_run(&db, decoy2, Some(100.0), 2).await;

    // ---- END → the summary.
    let (status, detail) = request(
        app(&db),
        Method::POST,
        &format!("/api/practice/sessions/{session_id}/end"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "end failed: {detail}");
    assert_eq!(detail["status"], "summary");
    assert!(!detail["ended_at"].is_null());

    let summary = &detail["summary"];
    assert!(!summary.is_null(), "the summary must be stored on end");

    // Elapsed: the start was backdated 45 minutes → ~2700s (the few ms of
    // test work between the backdate and the end widen it slightly — a
    // tight-but-safe window; the point is elapsed = started → ended).
    let elapsed = summary["elapsed_seconds"].as_i64().unwrap();
    assert!(
        (2695..=2710).contains(&elapsed),
        "elapsed must be ~2700s (got {elapsed})"
    );

    // Per-problem bests (ordered by position).
    let problems = summary["problems"].as_array().unwrap();
    assert_eq!(problems.len(), 4);

    let pa = &problems[0];
    assert_eq!(pa["statement_slug"], slug_a);
    assert_eq!(pa["position"], 0);
    assert_eq!(pa["attempts"], 3, "A: sub1+sub2+sub3 (the unscored counts)");
    assert_eq!(
        pa["best_score"], 80.0,
        "A: sub2's LATEST run (80, not 30/40)"
    );
    assert_eq!(
        pa["best_submission_id"],
        serde_json::to_value(sub2).unwrap(),
        "A: the best submission is sub2"
    );

    let pb = &problems[1];
    assert_eq!(pb["statement_slug"], slug_b);
    assert_eq!(pb["attempts"], 2);
    assert_eq!(pb["best_score"], 80.0);
    assert_eq!(
        pb["best_submission_id"],
        serde_json::to_value(sub4).unwrap(),
        "B: the tie keeps the EARLIEST submission (sub4)"
    );

    let pc = &problems[2];
    assert_eq!(pc["statement_slug"], slug_c);
    assert_eq!(pc["attempts"], 0);
    assert!(pc["best_score"].is_null());
    assert!(pc["best_submission_id"].is_null());

    let pd = &problems[3];
    assert_eq!(pd["statement_slug"], slug_d);
    assert_eq!(pd["attempts"], 1);
    assert_eq!(
        pd["best_score"], 10.0,
        "D: the LATEST run wins (10), not the max across runs (90)"
    );

    // Totals (documented): sum of bests (C contributes 0); the average
    // divides by ALL FOUR problems; problems_scored counts the bests; the
    // attempts sum every tagged submission. The decoys never count (A's
    // best stays 80 — not 100).
    assert!((summary["total_score"].as_f64().unwrap() - 170.0).abs() < 1e-9);
    assert!((summary["average_score"].as_f64().unwrap() - 42.5).abs() < 1e-9);
    assert_eq!(summary["problems_scored"], 3);
    assert_eq!(summary["attempts"], 6);

    // The leak pin + the hidden-data scan on the whole response.
    assert_detail_keys(&detail);
    assert_no_hidden_data(&detail);

    // The DB row carries the stored snapshot (the store-on-end decision).
    let stored: Option<Value> =
        sqlx::query_scalar("SELECT summary FROM practice_sessions WHERE id = $1")
            .bind(session_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    let stored = stored.expect("the summary must be stored on the row");
    assert_eq!(stored["total_score"], 170.0);
    assert_eq!(stored["problems"].as_array().unwrap().len(), 4);

    db.cleanup().await;
}

#[tokio::test]
async fn session_end_without_submissions_zeros_the_totals() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, user_id) = register_user(&db).await;
    let (_id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;

    let (status, body) = start_session(&db, &token, 30, &[&slug_a]).await;
    assert_eq!(status, StatusCode::CREATED);
    let session_id = session_id_of(&body);

    let (status, detail) = request(
        app(&db),
        Method::POST,
        &format!("/api/practice/sessions/{session_id}/end"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "end failed: {detail}");
    let summary = &detail["summary"];
    assert_eq!(summary["problems"].as_array().unwrap().len(), 1);
    assert_eq!(summary["problems"][0]["attempts"], 0);
    assert!(summary["problems"][0]["best_score"].is_null());
    assert_eq!(summary["total_score"], 0.0);
    assert_eq!(
        summary["average_score"], 0.0,
        "the average divides by the problem count (1)"
    );
    assert_eq!(summary["problems_scored"], 0);
    assert_eq!(summary["attempts"], 0);

    db.cleanup().await;
}

#[tokio::test]
async fn session_abandon_and_terminal_immutability() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, user_id) = register_user(&db).await;
    let (_id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;
    let (_id_b, slug_b) = seed_statement(&db, user_id, "published", false).await;

    // ---- abandon: active → abandoned (no summary; ended_at set).
    let (status, body) = start_session(&db, &token, 30, &[&slug_a]).await;
    assert_eq!(status, StatusCode::CREATED);
    let session_id = session_id_of(&body);
    let (status, detail) = request(
        app(&db),
        Method::POST,
        &format!("/api/practice/sessions/{session_id}/abandon"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "abandon failed: {detail}");
    assert_eq!(detail["status"], "abandoned");
    assert!(!detail["ended_at"].is_null());
    assert!(
        detail["summary"].is_null(),
        "an abandoned session carries NO summary"
    );

    // Terminal states are immutable: a second abandon → 409.
    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/practice/sessions/{session_id}/abandon"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    // ... and an end on an abandoned session → 409.
    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/practice/sessions/{session_id}/end"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // ---- end: active → summary; then BOTH transitions are locked.
    let (status, body) = start_session(&db, &token, 30, &[&slug_b]).await;
    assert_eq!(status, StatusCode::CREATED);
    let session_id = session_id_of(&body);
    let (status, detail) = request(
        app(&db),
        Method::POST,
        &format!("/api/practice/sessions/{session_id}/end"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["status"], "summary");
    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/practice/sessions/{session_id}/end"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "a second end → 409");
    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/practice/sessions/{session_id}/abandon"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "an abandon after end → 409");

    // ---- authz: a stranger's end/abandon → 404 (existence hidden).
    let (stranger_token, _) = register_user(&db).await;
    for action in ["end", "abandon"] {
        let (status, _) = request(
            app(&db),
            Method::POST,
            &format!("/api/practice/sessions/{session_id}/{action}"),
            None,
            Some(&stranger_token),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "stranger {action} → 404");
    }

    db.cleanup().await;
}

// ---------------------------------------------------------------- history

#[tokio::test]
async fn session_history_is_paginated_newest_first_and_caller_scoped() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, user_id) = register_user(&db).await;
    let (other_token, _) = register_user(&db).await;
    let (_id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;
    let (_id_b, slug_b) = seed_statement(&db, user_id, "published", false).await;

    // Three sessions — ONE active per user means each must reach a terminal
    // state before the next start (the lifecycle in action):
    //   #1 (oldest)  → abandoned,
    //   #2 (middle)  → ended (it carries the stored summary),
    //   #3 (newest)  → stays ACTIVE.
    let mut ids = Vec::new();
    for (slug, budget) in [(&slug_a, 30), (&slug_b, 60), (&slug_a, 90)] {
        let (status, body) = start_session(&db, &token, budget, &[slug]).await;
        assert_eq!(status, StatusCode::CREATED);
        let id = session_id_of(&body);
        ids.push(id);
        // Terminalize every session but the last (the loop's final one stays
        // active) — by creation order: abandon, end, (active).
        let action = match ids.len() {
            1 => "abandon",
            2 => "end",
            _ => break,
        };
        let (status, _) = request(
            app(&db),
            Method::POST,
            &format!("/api/practice/sessions/{id}/{action}"),
            None,
            Some(&token),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{action} failed");
    }
    assert_eq!(ids.len(), 3);
    // The FIRST created is the OLDEST; backdate them in creation order
    // (3h / 2h / 1h ago) so "newest first" = reverse creation order.
    for (i, id) in ids.iter().enumerate() {
        let hours_ago = 3 - i as i32;
        sqlx::query(
            "UPDATE practice_sessions \
             SET created_at = now() - make_interval(hours => $2) WHERE id = $1",
        )
        .bind(id)
        .bind(hours_ago)
        .execute(&db.pool)
        .await
        .unwrap();
    }
    // A session for the OTHER user (must never ride this history).
    let (status, _) = start_session(&db, &other_token, 30, &[&slug_a]).await;
    assert_eq!(status, StatusCode::CREATED);

    // ---- the history: newest first (ids[2], ids[1], ids[0]).
    let (status, page) = request(
        app(&db),
        Method::GET,
        "/api/practice/sessions",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["total"], 3, "the other user's session never rides");
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    let got: Vec<Uuid> = items
        .iter()
        .map(|i| i["id"].as_str().unwrap().parse().unwrap())
        .collect();
    assert_eq!(got, vec![ids[2], ids[1], ids[0]], "newest first");
    assert_eq!(items[0]["status"], "active");
    assert_eq!(items[0]["time_budget_minutes"], 90);
    assert!(
        items[0]["summary"].is_null(),
        "an active session has no summary"
    );
    assert_eq!(items[0]["item_count"], 1);
    assert_eq!(items[1]["status"], "summary");
    assert!(
        items[1]["summary"].is_object(),
        "a summarized history row carries the stored summary"
    );
    assert_eq!(items[2]["status"], "abandoned");
    assert!(items[2]["summary"].is_null());

    // Pagination: per_page=2 → 2 items + total 3; page 2 → the oldest.
    let (status, page) = request(
        app(&db),
        Method::GET,
        "/api/practice/sessions?page=1&per_page=2",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    assert_eq!(page["total"], 3);
    let (status, page) = request(
        app(&db),
        Method::GET,
        "/api/practice/sessions?page=2&per_page=2",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["id"].as_str().unwrap(), ids[0].to_string());

    // Invalid pagination → 400 (the shared Pagination rule).
    for uri in [
        "/api/practice/sessions?page=0",
        "/api/practice/sessions?per_page=0",
        "/api/practice/sessions?per_page=101",
    ] {
        let (status, _) = request(app(&db), Method::GET, uri, None, Some(&token)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri} must 400");
    }

    // Unauthenticated → 401.
    let (status, _) = request(app(&db), Method::GET, "/api/practice/sessions", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    db.cleanup().await;
}

// ---------------------------------------------------------------- submission tagging

#[tokio::test]
async fn submission_tagging_round_trip_through_the_real_submit_path() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    if std::env::var("REDIS_URL").unwrap_or_default().is_empty() {
        eprintln!("skipping: REDIS_URL is not set (the submit path enqueues)");
        return;
    }
    let (token, user_id) = register_user(&db).await;
    let (_id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;

    // A session over statement A only.
    let (status, body) = start_session(&db, &token, 30, &[&slug_a]).await;
    assert_eq!(status, StatusCode::CREATED);
    let session_id = session_id_of(&body);

    // ---- tagged submit → 201 + the row carries the tag.
    let (status, created) =
        submit_with_session(app(&db), &slug_a, &token, Some(&session_id.to_string())).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "tagged submit failed: {created}"
    );
    let tagged: Option<Uuid> =
        sqlx::query_scalar("SELECT practice_session_id FROM submissions WHERE id = $1")
            .bind(Uuid::parse_str(created["id"].as_str().unwrap()).unwrap())
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(tagged, Some(session_id), "the submission must be tagged");

    // ---- untagged submit → unaffected (the column stays NULL).
    let (status, created) = submit_with_session(app(&db), &slug_a, &token, None).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "untagged submit failed: {created}"
    );
    let untagged: Option<Uuid> =
        sqlx::query_scalar("SELECT practice_session_id FROM submissions WHERE id = $1")
            .bind(Uuid::parse_str(created["id"].as_str().unwrap()).unwrap())
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(untagged, None, "an untagged submission stays untagged");

    // ---- an EMPTY practice_session_id field = untagged (the lenient path).
    let (status, created) = submit_with_session(app(&db), &slug_a, &token, Some("")).await;
    assert_eq!(status, StatusCode::CREATED, "empty-field submit: {created}");
    let empty: Option<Uuid> =
        sqlx::query_scalar("SELECT practice_session_id FROM submissions WHERE id = $1")
            .bind(Uuid::parse_str(created["id"].as_str().unwrap()).unwrap())
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(empty, None);

    // ---- the tagged submission rides the session summary once ended.
    let (status, detail) = request(
        app(&db),
        Method::POST,
        &format!("/api/practice/sessions/{session_id}/end"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // The tagged submission has no judge run (no worker in these tests) —
    // it counts as an ATTEMPT, never as a best (the documented rule).
    let summary = &detail["summary"];
    assert_eq!(summary["problems"][0]["attempts"], 1);
    assert!(summary["problems"][0]["best_score"].is_null());

    db.cleanup().await;
}

#[tokio::test]
async fn submission_tagging_validation_rules() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    if std::env::var("REDIS_URL").unwrap_or_default().is_empty() {
        eprintln!("skipping: REDIS_URL is not set (the submit path enqueues)");
        return;
    }
    let (token, user_id) = register_user(&db).await;
    let (stranger_token, _) = register_user(&db).await;
    let (_id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;
    let (_id_b, slug_b) = seed_statement(&db, user_id, "published", false).await;

    // The caller's active session over A only.
    let (status, body) = start_session(&db, &token, 30, &[&slug_a]).await;
    assert_eq!(status, StatusCode::CREATED);
    let session_id = session_id_of(&body);

    let submissions_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM submissions")
        .fetch_one(&db.pool)
        .await
        .unwrap();

    // ---- a stranger's session → 404 (existence hidden).
    let (status, _) = submit_with_session(
        app(&db),
        &slug_a,
        &stranger_token,
        Some(&session_id.to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "stranger's session → 404");

    // ---- a missing session → 404 (the same shape).
    let (status, _) =
        submit_with_session(app(&db), &slug_a, &token, Some(&Uuid::new_v4().to_string())).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "missing session → 404");

    // ---- a malformed id → 400.
    let (status, _) = submit_with_session(app(&db), &slug_a, &token, Some("not-a-uuid")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "malformed id → 400");

    // ---- the session does not include the submitted statement → 400.
    let (status, body) =
        submit_with_session(app(&db), &slug_b, &token, Some(&session_id.to_string())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "not-in-session → 400");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("does not include"),
        "the 400 must explain: {body}"
    );

    // ---- an ENDED session → 409 (the lifecycle state rejects the tag).
    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/practice/sessions/{session_id}/end"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) =
        submit_with_session(app(&db), &slug_a, &token, Some(&session_id.to_string())).await;
    assert_eq!(status, StatusCode::CONFLICT, "ended session → 409");

    // ---- an ABANDONED session → 409 as well.
    let (status, body) = start_session(&db, &token, 30, &[&slug_a]).await;
    assert_eq!(status, StatusCode::CREATED);
    let abandoned = session_id_of(&body);
    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/practice/sessions/{abandoned}/abandon"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) =
        submit_with_session(app(&db), &slug_a, &token, Some(&abandoned.to_string())).await;
    assert_eq!(status, StatusCode::CONFLICT, "abandoned session → 409");

    // ---- every rejected submit created NO submission row (the validation
    // runs before the rate limit + the INSERT — the Phase 10 ordering).
    let submissions_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM submissions")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(
        submissions_before, submissions_after,
        "rejected tags must not create submission rows"
    );

    db.cleanup().await;
}

// ---------------------------------------------------------------- schema invariants (API-side)

#[tokio::test]
async fn session_items_are_fixed_and_unique_per_session() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, user_id) = register_user(&db).await;
    let (id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;
    let (id_b, _slug_b) = seed_statement(&db, user_id, "published", false).await;

    let (status, body) = start_session(&db, &token, 30, &[&slug_a]).await;
    assert_eq!(status, StatusCode::CREATED);
    let session_id = session_id_of(&body);

    // The (session_id, statement_id) UNIQUE invariant (the DB-level pin —
    // the API's duplicate-slug 400 is the request-side guard).
    let duplicate = sqlx::query(
        "INSERT INTO practice_session_items (session_id, statement_id, position) \
         VALUES ($1, $2, 5)",
    )
    .bind(session_id)
    .bind(id_a)
    .execute(&db.pool)
    .await;
    assert!(
        duplicate.is_err(),
        "the (session_id, statement_id) unique must hold"
    );

    // The statement-deletion CASCADE stance (migration 0017): deleting a
    // statement removes its session items; the SESSION survives (the
    // Phase 13/26 shape — moot in practice: the Phase 17 delete rule
    // protects statements with submissions).
    sqlx::query("DELETE FROM statements WHERE id = $1")
        .bind(id_a)
        .execute(&db.pool)
        .await
        .unwrap();
    let items_left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM practice_session_items WHERE session_id = $1")
            .bind(session_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(items_left, 0, "the statement's items cascade away");
    let sessions_left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM practice_sessions WHERE id = $1")
            .bind(session_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(
        sessions_left, 1,
        "the session survives with a shorter item list"
    );

    // The submissions SET NULL stance: a deleted session's submissions
    // SURVIVE, untagged. (Seeded against statement B — A's rows cascaded
    // away with the statement above.)
    let sub = seed_submission(&db, user_id, id_b, Some(session_id), "scored", 1).await;
    sqlx::query("DELETE FROM practice_sessions WHERE id = $1")
        .bind(session_id)
        .execute(&db.pool)
        .await
        .unwrap();
    let tag: Option<Uuid> =
        sqlx::query_scalar("SELECT practice_session_id FROM submissions WHERE id = $1")
            .bind(sub)
            .fetch_one(&db.pool)
            .await
            .expect("the submission survives the session's deletion");
    assert_eq!(tag, None, "…untagged (SET NULL)");

    db.cleanup().await;
}
