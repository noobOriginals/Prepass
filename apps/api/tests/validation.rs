//! Phase 20 integration tests: on-demand statement validation, the quality
//! lint (endpoint + the blocking publish/curation-submit gates), and
//! multi-reference-solution authoring.
//!
//! The validation RUN itself is the worker's job (real judging — covered by
//! apps/worker/tests/statement_validation.rs under `make test-judging`);
//! these tests cover the API contract: authz (owner-only), the
//! enqueue → running → completed lifecycle (the worker's writes are
//! simulated with SQL — the jsonb shapes they write are exactly the ones
//! the worker persists, pinning the SQL↔Rust contract), the lint gates,
//! and the 0..5 reference-solution authoring rules.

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
        "prepass:judge:test-validation-{}",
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
            .join(format!("prepass-validation-test-{}", Uuid::new_v4()))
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
    request_shared(&app, method, uri, body, token).await
}

/// The shared-app variant — the per-user throttles live in AppState, so
/// tests that exercise a limiter across requests must reuse ONE app (the
/// rate_limits.rs pattern: `app.clone().oneshot`).
async fn request_shared(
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

fn statement_body(title: &str) -> Value {
    json!({
        "title": title,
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
async fn create_published_statement(db: &TestDb, token: &str, title: &str) -> (String, Uuid) {
    let (status, body) = request(
        app_no_redis(db).router,
        Method::POST,
        "/api/statements",
        Some(statement_body(title)),
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let slug = body["slug"].as_str().unwrap().to_string();

    let (status, body) = request(
        app_no_redis(db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "publish failed: {body}");

    let id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    (slug, id)
}

/// The statement owner's user id.
async fn owner_id(db: &TestDb, statement_id: Uuid) -> Uuid {
    sqlx::query_scalar("SELECT author_id FROM statements WHERE id = $1")
        .bind(statement_id)
        .fetch_one(&db.pool)
        .await
        .unwrap()
}

/// The user id behind a registered handle.
async fn user_id_by_handle(db: &TestDb, handle: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM users WHERE handle = $1")
        .bind(handle)
        .fetch_one(&db.pool)
        .await
        .unwrap()
}

/// Insert a statement + subtasks DIRECTLY (bypassing the create/update
/// validation) so the lint gates can be tested against shapes the API would
/// never store — the "legacy/bad shape" class the lint exists to catch.
/// Returns the statement id. `subtasks` is a raw jsonb array.
async fn insert_raw_statement(
    db: &TestDb,
    author: Uuid,
    title: &str,
    io_mode: &str,
    reference_solutions: Value,
    subtasks: Value,
    status: &str,
) -> Uuid {
    let statement_id: Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, category, \
         curation_status, status, author_id, reference_solutions) \
         VALUES ($1, $2, '# t', 'python', $3::io_mode, 'user_uploaded', 'none', $4::statement_status, $5, $6) \
         RETURNING id",
    )
    .bind(format!("raw-{}", &Uuid::new_v4().simple().to_string()[..12]))
    .bind(title)
    .bind(io_mode)
    .bind(status)
    .bind(author)
    .bind(reference_solutions)
    .fetch_one(&db.pool)
    .await
    .unwrap();

    let subtasks: Vec<Value> = serde_json::from_value(subtasks).unwrap();
    for (i, st) in subtasks.iter().enumerate() {
        let is_example = st["is_example"].as_bool().unwrap();
        sqlx::query(
            "INSERT INTO subtasks (statement_id, position, weight, is_example, hidden, \
             io_mode, input_text, input_files, expected_output, expected_files, \
             time_target_ms, time_limit_ms, memory_limit_mb, comparison) \
             VALUES ($1, $2, $3, $4, $5, $6::io_mode, $7, $8::jsonb, $9, $10::jsonb, $11, $12, $13, $14::comparison_type)",
        )
        .bind(statement_id)
        .bind(i as i32)
        .bind(st["weight"].as_f64().unwrap_or(1.0))
        .bind(is_example)
        .bind(!is_example)
        .bind(st["io_mode"].as_str())
        .bind(st["input_text"].as_str())
        .bind(&st["input_files"])
        .bind(st["expected_output"].as_str())
        .bind(&st["expected_files"])
        .bind(st["time_target_ms"].as_i64().unwrap_or(100) as i32)
        .bind(st["time_limit_ms"].as_i64().unwrap_or(500) as i32)
        .bind(st["memory_limit_mb"].as_i64().unwrap_or(256) as i32)
        .bind(st["comparison"].as_str().unwrap_or("exact"))
        .execute(&db.pool)
        .await
        .unwrap();
    }

    statement_id
}

/// Insert a `running` validation row (what the API's POST creates).
async fn insert_running_validation(db: &TestDb, statement_id: Uuid, requested_by: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO statement_validations (statement_id, status, requested_by) \
         VALUES ($1, 'running', $2) RETURNING id",
    )
    .bind(statement_id)
    .bind(requested_by)
    .fetch_one(&db.pool)
    .await
    .unwrap()
}

/// Simulate the worker completing a validation (the exact jsonb shapes the
/// worker persists — check.rs `build_validation_detail` /
/// `build_validation_per_subtask`).
async fn simulate_worker_passed(db: &TestDb, statement_id: Uuid) {
    sqlx::query(
        "UPDATE statement_validations SET status = 'passed', passed = true, \
         detail = '{\"failures\": [], \"reason\": null}'::jsonb, \
         per_subtask = '[{\"position\": 0, \"is_example\": true, \"time_target_ms\": 100, \
                          \"results\": [{\"solution_index\": 0, \"language\": \"python\", \
                          \"verdict\": \"correct\", \"time_ms\": 42, \"memory_kb\": 1024, \
                          \"exceeds_time_target\": false}]}, \
                         {\"position\": 1, \"is_example\": false, \"time_target_ms\": 100, \
                          \"results\": [{\"solution_index\": 0, \"language\": \"python\", \
                          \"verdict\": \"correct\", \"time_ms\": 55, \"memory_kb\": 1100, \
                          \"exceeds_time_target\": true}]}]'::jsonb, \
         completed_at = now() \
         WHERE statement_id = $1 AND status = 'running'",
    )
    .bind(statement_id)
    .execute(&db.pool)
    .await
    .unwrap();
}

// ---------------------------------------------------------------- validate: authz + rules

#[tokio::test]
async fn validate_requires_auth() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, _) = create_published_statement(&db, &token, "Authz validate").await;

    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/validate"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    db.cleanup().await;
}

#[tokio::test]
async fn validate_404_for_non_owner() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (stranger_token, _) = register_user(&db).await;
    let (slug, _) = create_published_statement(&db, &token, "Owner validate").await;

    // POST and GET both hide the statement from non-owners (404, not 403).
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/validate"),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/validation"),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

#[tokio::test]
async fn validate_400_without_reference_solutions() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;

    // A statement with NO reference solutions — validation has nothing to
    // run (the curation submit has the same rule).
    let mut body = statement_body("No solutions");
    body.as_object_mut().unwrap().remove("reference_solutions");
    let (status, resp) = request(
        app_no_redis(&db).router,
        Method::POST,
        "/api/statements",
        Some(body),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {resp}");
    let slug = resp["slug"].as_str().unwrap();

    let (status, resp) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/validate"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {resp}");
    assert!(resp["error"]["message"]
        .as_str()
        .unwrap()
        .contains("reference solution"));

    db.cleanup().await;
}

#[tokio::test]
async fn validate_happy_path_running_then_completed() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let Some(redis_url) = std::env::var("REDIS_URL").ok().filter(|s| !s.is_empty()) else {
        eprintln!("skipping: REDIS_URL is not set");
        return;
    };

    let (token, _) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &token, "Happy validate").await;

    // Start from a clean dedicated queue (the harness's per-run unique key).
    let h = app(&db, &redis_url);
    let client = redis::Client::open(redis_url.clone()).unwrap();
    let mut conn = client.get_multiplexed_async_connection().await.unwrap();
    {
        use redis::AsyncCommands;
        let _: () = conn.del(&h.redis_queue).await.unwrap();
    }

    // POST → 201 + a running row (passed/detail/per_subtask all null).
    let (status, body) = request(
        h.router,
        Method::POST,
        &format!("/api/author/statements/{slug}/validate"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    assert_eq!(body["status"], "running");
    assert!(body["passed"].is_null());
    assert!(body["detail"].is_null());
    assert!(body["per_subtask"].is_null());
    let validation_id = body["id"].as_str().unwrap().to_string();
    let owner = owner_id(&db, id).await;
    assert_eq!(body["requested_by"], owner.to_string());

    // The job landed on the queue with the Phase 20 discriminator shape —
    // BOTH ids (the statement to check + the row the worker finalizes,
    // finalize-own-row).
    let payloads: Vec<String> = {
        use redis::AsyncCommands;
        conn.lrange(&h.redis_queue, 0, -1).await.unwrap()
    };
    let matches: Vec<&String> = payloads
        .iter()
        .filter(|p| p.contains(&id.to_string()))
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "expected the validation job on the queue: {payloads:?}"
    );
    assert!(matches[0].contains("validate_statement_id"));
    assert!(matches[0].contains("validate_row_id"));
    assert!(matches[0].contains("validate_statement"));
    // The row id in the payload IS the created validation row's id.
    assert!(matches[0].contains(&validation_id));

    // GET (the polling endpoint) → running.
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/validation"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["id"], validation_id);
    assert_eq!(body["status"], "running");

    // Simulate the worker completing the run (the exact jsonb shapes the
    // worker writes — this also pins the SQL↔Rust contract).
    simulate_worker_passed(&db, id).await;

    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/validation"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["status"], "passed");
    assert_eq!(body["passed"], true);
    assert_eq!(body["detail"]["failures"], json!([]));
    assert!(body["detail"]["reason"].is_null());
    assert!(!body["completed_at"].is_null());

    // The typed per-subtask timings decode (example included; the second
    // subtask carries the exceeds_time_target warning flag).
    let per_subtask = body["per_subtask"].as_array().unwrap();
    assert_eq!(per_subtask.len(), 2);
    assert_eq!(per_subtask[0]["position"], 0);
    assert_eq!(per_subtask[0]["is_example"], true);
    assert_eq!(per_subtask[0]["time_target_ms"], 100);
    assert_eq!(per_subtask[0]["results"][0]["time_ms"], 42);
    assert_eq!(per_subtask[0]["results"][0]["verdict"], "correct");
    assert_eq!(per_subtask[0]["results"][0]["exceeds_time_target"], false);
    assert_eq!(per_subtask[1]["results"][0]["exceeds_time_target"], true);

    // Clean the dedicated test queue.
    {
        use redis::AsyncCommands;
        let _: () = conn.del(&h.redis_queue).await.unwrap();
    }

    db.cleanup().await;
}

#[tokio::test]
async fn validate_409_while_running() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &token, "Running validate").await;

    // A running row exists (simulating an in-flight validation).
    insert_running_validation(&db, id, owner_id(&db, id).await).await;

    let (status, resp) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/validate"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {resp}");
    assert!(resp["error"]["message"]
        .as_str()
        .unwrap()
        .contains("already running"));

    db.cleanup().await;
}

#[tokio::test]
async fn validate_error_status_surfaces_reason() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &token, "Error validate").await;

    // The queue's terminal-failure path (exhausted attempts / lost job /
    // worker restart) fails the row with a reason — the polling endpoint
    // surfaces it (the UI renders it, never a stuck 'running').
    insert_running_validation(&db, id, owner_id(&db, id).await).await;
    sqlx::query(
        "UPDATE statement_validations SET status = 'error', passed = false, \
         detail = '{\"failures\": [], \"reason\": \"validation could not complete: exhausted 3 attempts\"}'::jsonb, \
         completed_at = now() \
         WHERE statement_id = $1 AND status = 'running'",
    )
    .bind(id)
    .execute(&db.pool)
    .await
    .unwrap();

    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/validation"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["status"], "error");
    assert_eq!(body["passed"], false);
    assert!(body["detail"]["reason"]
        .as_str()
        .unwrap()
        .contains("exhausted 3 attempts"));

    db.cleanup().await;
}

#[tokio::test]
async fn validation_404_when_never_run() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, _) = create_published_statement(&db, &token, "Never validated").await;

    let (status, _) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/validation"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

#[tokio::test]
async fn validate_rolls_back_when_queue_unavailable() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &token, "Rollback validate").await;

    // Redis is unavailable in this test — the handler must roll back the
    // running row and 503 (the curation-submit rollback pattern).
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/validate"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM statement_validations WHERE statement_id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(count, 0, "the running row must be rolled back");

    db.cleanup().await;
}

#[tokio::test]
async fn validate_rate_limited() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug_a, _) = create_published_statement(&db, &token, "RL validate A").await;
    let (slug_b, _) = create_published_statement(&db, &token, "RL validate B").await;

    // Tighten the budget to 1/hour for this user (the config is global in
    // the throwaway DB — every statement in this test belongs to this user).
    sqlx::query(
        "UPDATE rate_limit_configs SET value = 1 WHERE key = 'statement_validate_per_user_hour'",
    )
    .execute(&db.pool)
    .await
    .unwrap();

    // ONE shared app — the throttle window lives in AppState, so both
    // requests must hit the same instance (the rate_limits.rs pattern).
    let app = app_no_redis(&db).router;

    // First validate: the limiter passes (1 of 1), the row is created, the
    // enqueue fails (no Redis in this app) → 503 + rollback — but the
    // budget is consumed.
    let (status, _) = request_shared(
        &app,
        Method::POST,
        &format!("/api/author/statements/{slug_a}/validate"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

    // Second validate: the budget is exhausted → 429 (before any row work).
    let (status, resp) = request_shared(
        &app,
        Method::POST,
        &format!("/api/author/statements/{slug_b}/validate"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "body: {resp}");

    db.cleanup().await;
}

// ---------------------------------------------------------------- lint: endpoint

#[tokio::test]
async fn lint_endpoint_reports_findings_for_bad_shapes() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, handle) = register_user(&db).await;
    let owner = user_id_by_handle(&db, &handle).await;

    // A well-formed statement with a UNIQUE title — the clean baseline.
    let (clean_slug, _) = create_published_statement(&db, &token, "Lint unique clean").await;
    // A second statement whose title the raw statement below duplicates
    // (duplicate-title detection works in BOTH directions: the clean
    // baseline above is not part of the pair).
    let (_dup_anchor_slug, _) = create_published_statement(&db, &token, "Lint shared title").await;

    // Raw statement with shapes the DB tolerates but authoring validation
    // rejects (memory over the harness max, weight over 100 — the DB has
    // no upper bounds for those) + the duplicate title + a
    // language-mismatched reference solution. (The target>limit coherence
    // rule is DB-enforced since Phase 1 — subtasks_time_window_chk — so it
    // is defense-in-depth server-side and a live client-draft check; it is
    // covered by the lint unit tests + the vitest mirror, not by a raw
    // insert here.)
    let raw_id = insert_raw_statement(
        &db,
        owner,
        "Lint shared title",
        "stdin",
        json!([{ "language": "cpp", "source": "int main() {}" }]),
        json!([
            { "is_example": true, "input_text": "1", "expected_output": "1",
              "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 4096,
              "weight": 500.0, "comparison": "exact" },
            { "is_example": false, "input_text": "2", "expected_output": "2",
              "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256,
              "comparison": "exact" }
        ]),
        "draft",
    )
    .await;
    let raw_slug: String = sqlx::query_scalar("SELECT slug FROM statements WHERE id = $1")
        .bind(raw_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{raw_slug}/lint"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let findings = body["findings"].as_array().unwrap();
    let codes: Vec<&str> = findings
        .iter()
        .map(|f| f["code"].as_str().unwrap())
        .collect();
    assert!(
        codes.contains(&"subtask_memory_too_large"),
        "codes: {codes:?}"
    );
    assert!(
        codes.contains(&"subtask_weight_out_of_bounds"),
        "codes: {codes:?}"
    );
    assert!(codes.contains(&"duplicate_title"), "codes: {codes:?}");
    assert!(
        codes.contains(&"reference_language_mismatch"),
        "codes: {codes:?}"
    );
    // The per-subtask finding carries its position.
    let memory = findings
        .iter()
        .find(|f| f["code"] == "subtask_memory_too_large")
        .unwrap();
    assert_eq!(memory["subtask_position"], 0);
    assert_eq!(memory["severity"], "error");

    // The clean statement (unique title, reference solution present): no
    // findings at all — not even the no-reference-solutions warning.
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{clean_slug}/lint"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let errors: Vec<&Value> = body["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["severity"] == "error")
        .collect();
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");

    db.cleanup().await;
}

#[tokio::test]
async fn lint_endpoint_warns_without_reference_solutions() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;

    let mut body = statement_body("Lint warn");
    body.as_object_mut().unwrap().remove("reference_solutions");
    let (status, resp) = request(
        app_no_redis(&db).router,
        Method::POST,
        "/api/statements",
        Some(body),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {resp}");
    let slug = resp["slug"].as_str().unwrap();

    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/lint"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let findings = body["findings"].as_array().unwrap();
    let warning = findings
        .iter()
        .find(|f| f["code"] == "no_reference_solutions")
        .expect("the no-reference-solutions warning");
    assert_eq!(warning["severity"], "warning");
    // No error findings — warnings never block.
    assert!(findings.iter().all(|f| f["severity"] == "warning"));

    db.cleanup().await;
}

#[tokio::test]
async fn lint_endpoint_owner_only() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (stranger_token, _) = register_user(&db).await;
    let (slug, _) = create_published_statement(&db, &token, "Lint authz").await;

    let (status, _) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/lint"),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/lint"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    db.cleanup().await;
}

// ---------------------------------------------------------------- lint: the blocking gates

#[tokio::test]
async fn publish_blocked_by_lint_errors() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, handle) = register_user(&db).await;
    let owner = user_id_by_handle(&db, &handle).await;

    // A DRAFT with a memory limit over the harness max — the shape the
    // API's create validation would never store, inserted raw so the lint
    // gate is what blocks the publish.
    let raw_id = insert_raw_statement(
        &db,
        owner,
        "Gate draft",
        "stdin",
        json!([{ "language": "python", "source": "print(1)" }]),
        json!([
            { "is_example": true, "input_text": "1", "expected_output": "1",
              "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 4096,
              "comparison": "exact" },
            { "is_example": false, "input_text": "2", "expected_output": "2",
              "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256,
              "comparison": "exact" }
        ]),
        "draft",
    )
    .await;
    let raw_slug: String = sqlx::query_scalar("SELECT slug FROM statements WHERE id = $1")
        .bind(raw_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{raw_slug}/publish"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], "lint_failed");
    let findings = body["findings"].as_array().unwrap();
    assert!(!findings.is_empty());
    assert!(findings
        .iter()
        .any(|f| f["code"] == "subtask_memory_too_large"));
    // The statement did NOT publish.
    let status_text: (String,) =
        sqlx::query_as("SELECT status::text FROM statements WHERE id = $1")
            .bind(raw_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(status_text.0, "draft");

    db.cleanup().await;
}

#[tokio::test]
async fn publish_passes_with_warnings_only() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;

    // No reference solutions → the no_reference_solutions WARNING — which
    // must NOT block the publish (the documented split).
    let mut body = statement_body("Warns pass");
    body.as_object_mut().unwrap().remove("reference_solutions");
    let (status, resp) = request(
        app_no_redis(&db).router,
        Method::POST,
        "/api/statements",
        Some(body),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {resp}");
    let slug = resp["slug"].as_str().unwrap();

    let (status, resp) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "publish failed: {resp}");

    db.cleanup().await;
}

#[tokio::test]
async fn curation_submit_blocked_by_duplicate_title() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, handle) = register_user(&db).await;
    let owner = user_id_by_handle(&db, &handle).await;

    // The title already exists on a published statement.
    let (_good_slug, _) = create_published_statement(&db, &token, "Curation dup").await;

    // A published user-uploaded statement (curation-eligible) whose TITLE
    // duplicates the existing one — inserted raw (the create path would
    // allow it; the curation-submit lint gate must catch it).
    let raw_id = insert_raw_statement(
        &db,
        owner,
        "Curation dup",
        "stdin",
        json!([{ "language": "python", "source": "print(1)" }]),
        json!([
            { "is_example": true, "input_text": "1", "expected_output": "1",
              "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256,
              "comparison": "exact" },
            { "is_example": false, "input_text": "2", "expected_output": "2",
              "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256,
              "comparison": "exact" }
        ]),
        "published",
    )
    .await;
    let raw_slug: String = sqlx::query_scalar("SELECT slug FROM statements WHERE id = $1")
        .bind(raw_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{raw_slug}/curation-requests"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], "lint_failed");
    assert!(body["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["code"] == "duplicate_title"));
    // No request was created.
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM curation_requests WHERE statement_id = $1")
            .bind(raw_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(count, 0);

    db.cleanup().await;
}

#[tokio::test]
async fn curation_submit_blocked_by_files_shape_violation() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, handle) = register_user(&db).await;
    let owner = user_id_by_handle(&db, &handle).await;

    // A published files-mode statement whose subtask violates the files
    // shape: files mode with the `exact` comparison + a missing payload.
    let raw_id = insert_raw_statement(
        &db,
        owner,
        "Files shape bad",
        "files",
        json!([{ "language": "python", "source": "print(1)" }]),
        json!([
            { "is_example": true, "io_mode": "files", "comparison": "exact",
              "input_text": null, "expected_output": null,
              "input_files": null, "expected_files": null,
              "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256 },
            { "is_example": false, "io_mode": "files", "comparison": "exact",
              "input_text": null, "expected_output": null,
              "input_files": null, "expected_files": null,
              "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256 }
        ]),
        "published",
    )
    .await;
    let raw_slug: String = sqlx::query_scalar("SELECT slug FROM statements WHERE id = $1")
        .bind(raw_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{raw_slug}/curation-requests"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], "lint_failed");
    let codes: Vec<&str> = body["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["code"].as_str().unwrap())
        .collect();
    assert!(codes.contains(&"files_comparison"), "codes: {codes:?}");
    assert!(codes.contains(&"files_mode_payload"), "codes: {codes:?}");

    db.cleanup().await;
}

// ---------------------------------------------------------------- multi-solution authoring

#[tokio::test]
async fn reference_solutions_zero_to_five_authoring() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;

    // 5 solutions → accepted, all returned (the edit-page prefill source).
    let mut body = statement_body("Five solutions");
    body["reference_solutions"] = json!([
        { "language": "python", "source": "print(1)" },
        { "language": "python", "source": "print(2)" },
        { "language": "python", "source": "print(3)" },
        { "language": "python", "source": "print(4)" },
        { "language": "python", "source": "print(5)" }
    ]);
    let (status, resp) = request(
        app_no_redis(&db).router,
        Method::POST,
        "/api/statements",
        Some(body),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {resp}");
    let slug = resp["slug"].as_str().unwrap().to_string();
    assert_eq!(resp["reference_solutions"].as_array().unwrap().len(), 5);

    // 6 solutions → 400 (the authoring bound).
    let mut body = statement_body("Six solutions");
    body["reference_solutions"] = json!([
        { "language": "python", "source": "print(1)" },
        { "language": "python", "source": "print(2)" },
        { "language": "python", "source": "print(3)" },
        { "language": "python", "source": "print(4)" },
        { "language": "python", "source": "print(5)" },
        { "language": "python", "source": "print(6)" }
    ]);
    let (status, resp) = request(
        app_no_redis(&db).router,
        Method::POST,
        "/api/statements",
        Some(body),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {resp}");

    // EDIT: replace the set → the author view (the edit-page prefill)
    // returns exactly the new set.
    let mut edit = statement_body("Five solutions");
    edit["reference_solutions"] = json!([
        { "language": "python", "source": "print(42)" },
        { "language": "python", "source": "print(43)" }
    ]);
    let (status, resp) = request(
        app_no_redis(&db).router,
        Method::PUT,
        &format!("/api/author/statements/{slug}"),
        Some(edit),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "edit failed: {resp}");
    let solutions = resp["reference_solutions"].as_array().unwrap();
    assert_eq!(solutions.len(), 2);
    assert_eq!(solutions[0]["source"], "print(42)");

    // The author view re-reads the same set (prefill stability).
    let (status, resp) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp["reference_solutions"].as_array().unwrap().len(), 2);

    db.cleanup().await;
}

#[tokio::test]
async fn duplicate_reference_solutions_are_allowed() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;

    // DOCUMENTED RULE: duplicates are ALLOWED at the authoring level —
    // reference solutions carry no identity, and the Phase 20 pairing fix
    // (content-aware) + the duplicate_reference_solution lint WARNING cover
    // the copy-paste-slip case. The API stores and returns them.
    let mut body = statement_body("Dup solutions");
    body["reference_solutions"] = json!([
        { "language": "python", "source": "print(1)" },
        { "language": "python", "source": "print(1)" }
    ]);
    let (status, resp) = request(
        app_no_redis(&db).router,
        Method::POST,
        "/api/statements",
        Some(body),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {resp}");
    assert_eq!(resp["reference_solutions"].as_array().unwrap().len(), 2);

    db.cleanup().await;
}
