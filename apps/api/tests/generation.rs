//! Phase 23 integration tests: the test-generator + stress-test API
//! contract.
//!
//! The generation RUN itself is the worker's job (real judging — covered by
//! apps/worker/tests/statement_generation.rs under `make test-judging`);
//! these tests cover the API contract: authz (owner-only), the
//! enqueue → running → completed lifecycle (the worker's writes are
//! simulated with SQL — the jsonb shapes they write are exactly the ones
//! the worker persists, pinning the SQL↔Rust contract), the precondition
//! 400s (generator/solutions/files-mode/count/solution_index), the
//! one-running-per-statement 409, the rate limit, the rollback-on-503, and
//! the generator-field authoring round trip (stored on the statement,
//! owner-only — never on the public surface).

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

struct TestHarness {
    router: Router,
    /// The dedicated queue key this harness enqueues onto (Phase 17 pattern,
    /// as submissions.rs/phase22.rs). NEVER the shared `prepass:judge:test`
    /// key: cargo runs the API test BINARIES concurrently (and libtest runs
    /// the tests within a binary concurrently), so another suite's queue
    /// DEL can land between this suite's POST and its LRANGE — a per-harness
    /// unique key kills that race class permanently.
    redis_queue: String,
}

fn app(db: &TestDb, redis_url: &str) -> TestHarness {
    // A dedicated per-harness test queue — never the real dev queue
    // (prepass:judge), which would clog the shared dev broker with test
    // jobs, and never another suite's test key (see TestHarness).
    let redis_queue = format!("prepass:judge:test-generation-{}", Uuid::new_v4().simple());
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
            .join(format!("prepass-generation-test-{}", Uuid::new_v4()))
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

/// The A+B statement body — with a generator (the deterministic sum-of-two-
/// integers generator the worker tests use) unless `with_generator` says
/// otherwise.
fn statement_body(title: &str, with_generator: bool, io_mode: &str) -> Value {
    let mut body = json!({
        "title": title,
        "statement_md": "Read two integers and print their sum.",
        "language": "python",
        "io_mode": io_mode,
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
    });
    if with_generator {
        body["generator_source"] = json!(
            "import random, sys\nseed = int(sys.argv[1])\nrandom.seed(seed)\nprint(random.randint(1, 100), random.randint(1, 100))\n"
        );
        body["generator_args"] = json!({ "scale": 1 });
    }
    body
}

/// Create a statement (draft); returns (slug, statement row id).
async fn create_statement(db: &TestDb, token: &str, title: &str) -> (String, Uuid) {
    create_statement_with(db, token, title, true, "stdin").await
}

async fn create_statement_with(
    db: &TestDb,
    token: &str,
    title: &str,
    with_generator: bool,
    io_mode: &str,
) -> (String, Uuid) {
    let (status, body) = request(
        app_no_redis(db).router,
        Method::POST,
        "/api/statements",
        Some(statement_body(title, with_generator, io_mode)),
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let slug = body["slug"].as_str().unwrap().to_string();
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

/// Simulate the worker completing a GENERATE run — the exact jsonb shapes
/// the worker writes (generation.rs `build_result`); this also pins the
/// SQL↔Rust contract (the API's typed DTOs decode them).
async fn simulate_worker_completed(db: &TestDb, row_id: Uuid) {
    let result = json!({
        "candidate_count": 2,
        "seeds": [
            {
                "seed": 0,
                "status": "ok",
                "reason": null,
                "generator_exit_code": 0,
                "input": "3 4",
                "expected_output": "7",
                "solutions": [
                    { "solution_index": 0, "language": "python", "ok": true,
                      "time_ms": 42, "memory_kb": 1024, "reason": null }
                ]
            },
            {
                "seed": 1,
                "status": "failed",
                "reason": "generator timed out after 10000 ms (budget 10000 ms)",
                "generator_exit_code": null,
                "input": null,
                "expected_output": null,
                "solutions": []
            }
        ]
    });
    sqlx::query(
        "UPDATE statement_generations SET status = 'completed', \
         detail = '{\"reason\": null}'::jsonb, result = $2::jsonb, completed_at = now() \
         WHERE id = $1 AND status = 'running'",
    )
    .bind(row_id)
    .bind(&result)
    .execute(&db.pool)
    .await
    .unwrap();
}

/// Simulate the worker completing a STRESS run (cases + summary added).
async fn simulate_worker_stress(db: &TestDb, row_id: Uuid) {
    let result = json!({
        "candidate_count": 2,
        "seeds": [
            {
                "seed": 0,
                "status": "ok",
                "reason": null,
                "generator_exit_code": 0,
                "input": "3 4",
                "expected_output": "7",
                "solutions": [
                    { "solution_index": 0, "language": "python", "ok": true,
                      "time_ms": 42, "memory_kb": 1024, "reason": null }
                ]
            },
            {
                "seed": 1,
                "status": "ok",
                "reason": null,
                "generator_exit_code": 0,
                "input": "5 6",
                "expected_output": "11",
                "solutions": [
                    { "solution_index": 0, "language": "python", "ok": true,
                      "time_ms": 40, "memory_kb": 1024, "reason": null }
                ]
            }
        ],
        "cases": [
            { "seed": 0, "status": "pass", "reason": null, "time_ms": 39, "memory_kb": 1000 },
            { "seed": 1, "status": "fail", "reason": "output mismatch (expected 3 bytes, got 4)",
              "time_ms": 41, "memory_kb": 1000 }
        ],
        "summary": { "total": 2, "passed": 1, "failed": 1 }
    });
    sqlx::query(
        "UPDATE statement_generations SET status = 'completed', \
         detail = '{\"reason\": null}'::jsonb, result = $2::jsonb, completed_at = now() \
         WHERE id = $1 AND status = 'running'",
    )
    .bind(row_id)
    .bind(&result)
    .execute(&db.pool)
    .await
    .unwrap();
}

// ---------------------------------------------------------------- lifecycle

#[tokio::test]
async fn generate_happy_path_running_then_completed() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let Some(redis_url) = std::env::var("REDIS_URL").ok().filter(|s| !s.is_empty()) else {
        eprintln!("skipping: REDIS_URL is not set");
        return;
    };

    let (token, _) = register_user(&db).await;
    let (slug, id) = create_statement(&db, &token, "Happy generate").await;

    // Start from a clean dedicated queue (the harness's per-run unique key —
    // never a key another suite DELs concurrently).
    let h = app(&db, &redis_url);
    let client = redis::Client::open(redis_url.clone()).unwrap();
    let mut conn = client.get_multiplexed_async_connection().await.unwrap();
    {
        use redis::AsyncCommands;
        let _: () = conn.del(&h.redis_queue).await.unwrap();
    }

    // POST → 201 + a running row (detail/result null).
    let (status, body) = request(
        h.router,
        Method::POST,
        &format!("/api/author/statements/{slug}/generate-tests"),
        Some(json!({ "count": 3 })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    assert_eq!(body["status"], "running");
    assert_eq!(body["kind"], "generate");
    assert_eq!(body["seed_count"], 3);
    assert!(body["stress_solution_index"].is_null());
    assert!(body["detail"].is_null());
    assert!(body["result"].is_null());
    let row_id = body["id"].as_str().unwrap().to_string();
    let owner = owner_id(&db, id).await;
    assert_eq!(body["requested_by"], owner.to_string());

    // The job landed on the queue with the Phase 23 discriminator shape —
    // BOTH ids (the statement to generate for + the row the worker
    // finalizes, finalize-own-row).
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
        "expected the generation job on the queue: {payloads:?}"
    );
    assert!(matches[0].contains("generate_statement_tests"));
    assert!(matches[0].contains("generate_statement_id"));
    assert!(matches[0].contains("generate_row_id"));
    // The row id in the payload IS the created generation row's id.
    assert!(matches[0].contains(&row_id));

    // GET (the polling endpoint) → running.
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/generations/latest"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["id"], row_id);
    assert_eq!(body["status"], "running");

    // Simulate the worker completing the run (the exact jsonb shapes the
    // worker writes — this also pins the SQL↔Rust contract).
    let row_uuid = Uuid::parse_str(&row_id).unwrap();
    simulate_worker_completed(&db, row_uuid).await;

    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/generations/latest"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["status"], "completed");
    assert!(!body["completed_at"].is_null());
    assert!(body["detail"]["reason"].is_null());

    // The typed result decodes (per-seed metadata: ok + failed seeds).
    let result = &body["result"];
    assert_eq!(result["candidate_count"], 2);
    let seeds = result["seeds"].as_array().unwrap();
    assert_eq!(seeds.len(), 2);
    assert_eq!(seeds[0]["status"], "ok");
    assert_eq!(seeds[0]["input"], "3 4");
    assert_eq!(seeds[0]["expected_output"], "7");
    assert_eq!(seeds[0]["generator_exit_code"], 0);
    assert_eq!(seeds[0]["solutions"][0]["language"], "python");
    assert_eq!(seeds[0]["solutions"][0]["time_ms"], 42);
    assert_eq!(seeds[1]["status"], "failed");
    assert!(seeds[1]["reason"].as_str().unwrap().contains("timed out"));
    assert!(seeds[1]["input"].is_null());
    // The generate shape carries no cases/summary.
    assert!(result["cases"].is_null());
    assert!(result["summary"].is_null());

    // Clean the dedicated test queue.
    {
        use redis::AsyncCommands;
        let _: () = conn.del(&h.redis_queue).await.unwrap();
    }

    db.cleanup().await;
}

#[tokio::test]
async fn stress_test_shape_and_report() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let Some(redis_url) = std::env::var("REDIS_URL").ok().filter(|s| !s.is_empty()) else {
        eprintln!("skipping: REDIS_URL is not set");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, _) = create_statement(&db, &token, "Stress shape").await;

    // Start from a clean dedicated queue (the harness's per-run unique key).
    let h = app(&db, &redis_url);
    let client = redis::Client::open(redis_url.clone()).unwrap();
    let mut conn = client.get_multiplexed_async_connection().await.unwrap();
    {
        use redis::AsyncCommands;
        let _: () = conn.del(&h.redis_queue).await.unwrap();
    }

    // POST with an explicit solution_index → 201, kind stress, the index
    // stored on the row.
    let (status, body) = request(
        h.router,
        Method::POST,
        &format!("/api/author/statements/{slug}/stress-test"),
        Some(json!({ "count": 2, "solution_index": 0 })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    assert_eq!(body["kind"], "stress");
    assert_eq!(body["seed_count"], 2);
    assert_eq!(body["stress_solution_index"], 0);
    assert_eq!(body["status"], "running");

    // Simulate the worker's stress report; the API decodes cases + summary.
    let row_id = Uuid::parse_str(body["id"].as_str().unwrap()).unwrap();
    simulate_worker_stress(&db, row_id).await;

    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/generations/latest"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["kind"], "stress");
    assert_eq!(body["status"], "completed");
    let result = &body["result"];
    let cases = result["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 2);
    assert_eq!(cases[0]["status"], "pass");
    assert_eq!(cases[1]["status"], "fail");
    assert!(cases[1]["reason"]
        .as_str()
        .unwrap()
        .contains("output mismatch"));
    assert_eq!(result["summary"]["total"], 2);
    assert_eq!(result["summary"]["passed"], 1);
    assert_eq!(result["summary"]["failed"], 1);

    // Clean the dedicated test queue.
    {
        use redis::AsyncCommands;
        let _: () = conn.del(&h.redis_queue).await.unwrap();
    }

    db.cleanup().await;
}

// ---------------------------------------------------------------- preconditions

#[tokio::test]
async fn generate_requires_generator_and_solutions() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;

    // No generator source → 400.
    let (slug_no_gen, _) = create_statement_with(&db, &token, "No generator", false, "stdin").await;
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug_no_gen}/generate-tests"),
        Some(json!({})),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("generator source"));

    // No reference solutions → 400 (the API's create accepts zero
    // solutions, but generation needs one).
    let (slug_no_solutions, _) =
        create_statement_without_solutions(&db, &token, "No solutions").await;
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug_no_solutions}/generate-tests"),
        Some(json!({})),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("reference solution"));

    // Files-mode statement → 400 (the documented files-mode stance).
    let (slug_files, _) = create_files_mode_statement(&db, &token, "Files mode").await;
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug_files}/generate-tests"),
        Some(json!({})),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("stdin inputs"));

    db.cleanup().await;
}

/// Create a VALID files-mode statement (file subtasks — the stdin body
/// would 400 at create) carrying a generator source.
async fn create_files_mode_statement(db: &TestDb, token: &str, title: &str) -> (String, Uuid) {
    let body = json!({
        "title": title,
        "statement_md": "Produce the result file.",
        "language": "python",
        "io_mode": "files",
        "reference_solutions": [
            { "language": "python", "source": "print('done')\n" }
        ],
        "generator_source": "print('x')",
        "subtasks": [
            {
                "is_example": true,
                "input_files": [{ "path": "input.txt", "content_b64": "aGVsbG8=" }],
                "expected_files": [{ "path": "result.txt", "content_b64": "ZG9uZQ==" }],
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "file_diff"
            },
            {
                "is_example": false,
                "input_files": [{ "path": "input.txt", "content_b64": "d29ybGQ=" }],
                "expected_files": [{ "path": "result.txt", "content_b64": "ZG9uZQ==" }],
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "file_diff"
            }
        ]
    });
    let (status, resp) = request(
        app_no_redis(db).router,
        Method::POST,
        "/api/statements",
        Some(body),
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {resp}");
    let slug = resp["slug"].as_str().unwrap().to_string();
    let id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    (slug, id)
}

/// Create a statement with a generator but NO reference solutions (raw SQL
/// insert for the solutions column — the API accepts zero solutions at
/// create, generation must reject them).
async fn create_statement_without_solutions(
    db: &TestDb,
    token: &str,
    title: &str,
) -> (String, Uuid) {
    let (status, body) = request(
        app_no_redis(db).router,
        Method::POST,
        "/api/statements",
        Some({
            let mut b = statement_body(title, true, "stdin");
            b.as_object_mut().unwrap().remove("reference_solutions");
            b
        }),
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let slug = body["slug"].as_str().unwrap().to_string();
    let id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    (slug, id)
}

#[tokio::test]
async fn generate_count_caps_and_defaults() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, _) = create_statement(&db, &token, "Count caps").await;

    // count 0, 51 and -1 → 400 (the documented cap: 1..=50).
    for count in [0, 51, -1] {
        let (status, body) = request(
            app_no_redis(&db).router,
            Method::POST,
            &format!("/api/author/statements/{slug}/generate-tests"),
            Some(json!({ "count": count })),
            Some(&token),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "count {count}: {body}");
    }

    // Omitted count → the documented DEFAULT (5 seeds). Needs Redis (the
    // row survives when the enqueue succeeds) — the dedicated test queue
    // is cleaned below.
    let Some(redis_url) = std::env::var("REDIS_URL").ok().filter(|s| !s.is_empty()) else {
        eprintln!("skipping the default-count leg: REDIS_URL is not set");
        db.cleanup().await;
        return;
    };
    // The harness's per-run unique key (never a shared key another suite
    // DELs concurrently).
    let h = app(&db, &redis_url);
    let client = redis::Client::open(redis_url.clone()).unwrap();
    let mut conn = client.get_multiplexed_async_connection().await.unwrap();
    {
        use redis::AsyncCommands;
        let _: () = conn.del(&h.redis_queue).await.unwrap();
    }
    let (status, body) = request(
        h.router,
        Method::POST,
        &format!("/api/author/statements/{slug}/generate-tests"),
        Some(json!({})),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    assert_eq!(body["seed_count"], 5, "the default count is 5");
    {
        use redis::AsyncCommands;
        let _: () = conn.del(&h.redis_queue).await.unwrap();
    }

    db.cleanup().await;
}

#[tokio::test]
async fn stress_test_rejects_out_of_range_solution_index() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, _) = create_statement(&db, &token, "Stress index").await;

    // The statement has ONE reference solution — index 1 is out of range.
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/stress-test"),
        Some(json!({ "count": 2, "solution_index": 1 })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("solution_index"));

    // Negative index → 400 too.
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/stress-test"),
        Some(json!({ "count": 2, "solution_index": -1 })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    db.cleanup().await;
}

// ---------------------------------------------------------------- one-running + authz

#[tokio::test]
async fn generate_409_while_running() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, id) = create_statement(&db, &token, "Running generate").await;

    // A running row exists (simulating an in-flight generation).
    let owner = owner_id(&db, id).await;
    sqlx::query(
        "INSERT INTO statement_generations (statement_id, kind, status, seed_count, requested_by) \
         VALUES ($1, 'generate', 'running', 3, $2)",
    )
    .bind(id)
    .bind(owner)
    .execute(&db.pool)
    .await
    .unwrap();

    // Both actions hit the 409 (one generator pipeline at a time per
    // statement — the partial unique index is the race backstop).
    for path in ["generate-tests", "stress-test"] {
        let (status, body) = request(
            app_no_redis(&db).router,
            Method::POST,
            &format!("/api/author/statements/{slug}/{path}"),
            Some(json!({ "count": 2 })),
            Some(&token),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{path}: {body}");
    }

    db.cleanup().await;
}

#[tokio::test]
async fn generation_endpoints_are_owner_only() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (owner_token, _) = register_user(&db).await;
    let (slug, _) = create_statement(&db, &owner_token, "Owner only").await;
    let (stranger_token, _) = register_user(&db).await;

    // Non-owner POSTs → 404 (existence is not leaked) — both actions.
    for path in ["generate-tests", "stress-test"] {
        let (status, _) = request(
            app_no_redis(&db).router,
            Method::POST,
            &format!("/api/author/statements/{slug}/{path}"),
            Some(json!({ "count": 2 })),
            Some(&stranger_token),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }

    // Non-owner GET → 404; unauthenticated → 401.
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/generations/latest"),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/generations/latest"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    db.cleanup().await;
}

#[tokio::test]
async fn generations_latest_404_when_never_run() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, _) = create_statement(&db, &token, "Never generated").await;

    let (status, _) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/generations/latest"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

// ---------------------------------------------------------------- rollback + rate limit

#[tokio::test]
async fn generate_rolls_back_when_queue_unavailable() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug, id) = create_statement(&db, &token, "Rollback generate").await;

    // Redis is unavailable in this test — the handler must roll back the
    // running row and 503 (the curation-submit rollback pattern).
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/generate-tests"),
        Some(json!({ "count": 2 })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM statement_generations WHERE statement_id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(count, 0, "the running row must be rolled back");

    db.cleanup().await;
}

#[tokio::test]
async fn generate_rate_limited() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (slug_a, _) = create_statement(&db, &token, "RL generate A").await;
    let (slug_b, _) = create_statement(&db, &token, "RL generate B").await;

    // Tighten the budget to 1/hour for this user (the config is global in
    // the throwaway DB — every statement in this test belongs to this user).
    sqlx::query(
        "UPDATE rate_limit_configs SET value = 1 WHERE key = 'statement_generate_per_user_hour'",
    )
    .execute(&db.pool)
    .await
    .unwrap();

    // ONE shared app — the throttle window lives in AppState, so both
    // requests must hit the same instance (the rate_limits.rs pattern).
    let app = app_no_redis(&db).router;

    // First generate: the limiter passes (1 of 1), the row is created, the
    // enqueue fails (no Redis in this app) → 503 + rollback — but the
    // budget is consumed.
    let (status, _) = request_shared(
        &app,
        Method::POST,
        &format!("/api/author/statements/{slug_a}/generate-tests"),
        Some(json!({ "count": 2 })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

    // Second request (the STRESS action shares the key — one cost class):
    // the budget is exhausted → 429 (before any row work).
    let (status, resp) = request_shared(
        &app,
        Method::POST,
        &format!("/api/author/statements/{slug_b}/stress-test"),
        Some(json!({ "count": 2 })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "body: {resp}");

    db.cleanup().await;
}

// ---------------------------------------------------------------- generator fields authoring

#[tokio::test]
async fn generator_fields_round_trip_and_stay_author_only() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;

    // Create WITH generator fields → the author view carries them.
    let (slug, id) = create_statement(&db, &token, "Generator round trip").await;
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert!(body["generator_source"]
        .as_str()
        .unwrap()
        .contains("random.seed"));
    assert_eq!(body["generator_args"]["scale"], 1);

    // PUT (the existing update path) preserves/updates them — the
    // candidates-saved-via-PUT flow stores generator edits like any field.
    let mut update = statement_body("Generator round trip", true, "stdin");
    update["generator_source"] = json!("print(1)");
    update["generator_args"] = Value::Null;
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::PUT,
        &format!("/api/author/statements/{slug}"),
        Some(update),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["generator_source"], "print(1)");
    assert!(body["generator_args"].is_null());

    // The PUBLIC surface never carries the generator fields (author-only
    // data — the hidden-data rule). Publish + scan the public detail.
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let raw = body.to_string();
    assert!(
        !raw.contains("generator_source"),
        "public detail leaked generator_source: {raw}"
    );
    assert!(
        !raw.contains("generator_args"),
        "public detail leaked generator_args: {raw}"
    );
    assert!(
        !raw.contains("random.seed"),
        "public detail leaked the generator program: {raw}"
    );

    let _ = id;
    db.cleanup().await;
}

#[tokio::test]
async fn generator_fields_validation_bounds() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;

    // An oversized generator source → 400 (the authoring bound mirrors the
    // reference-solution source bound).
    let mut body = statement_body("Huge generator", true, "stdin");
    body["generator_source"] = json!("x".repeat(65_537));
    let (status, resp) = request(
        app_no_redis(&db).router,
        Method::POST,
        "/api/statements",
        Some(body),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {resp}");

    // An oversized generator args document → 400.
    let mut body = statement_body("Big args", true, "stdin");
    body["generator_args"] = json!({ "blob": "y".repeat(16_384) });
    let (status, resp) = request(
        app_no_redis(&db).router,
        Method::POST,
        "/api/statements",
        Some(body),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {resp}");

    db.cleanup().await;
}
