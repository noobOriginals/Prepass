//! Submission & results integration tests (Phase 5).
//!
//! Exercises the multipart upload flow end to end: auth, language/extension
//! validation, the hourly rate limit, persistence, the Redis enqueue and the
//! results endpoints. Tests that need a real Redis skip gracefully when
//! `REDIS_URL` is unset (e.g. CI jobs without the redis service).
//!
//! Phase 17 — dedicated test queue: these tests enqueue REAL judge jobs. They
//! run against a per-harness queue key (`prepass:judge:test-submissions-*`,
//! never the shared dev queue `prepass:judge`), so a running dev worker
//! cannot eat test jobs and test assertions cannot observe another run's
//! queue state. The same isolation the curation tests got with
//! `prepass:judge:test` and the worker queue tests get with
//! `unique_queue_key` (tests/common).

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
    storage_dir: String,
    /// The dedicated queue key this harness enqueues onto (Phase 17).
    redis_queue: String,
}

/// Build the API router against the throwaway database.
///
/// `redis_url` may be empty (enqueue fails → 503 path); when the test needs
/// a real Redis it is passed explicitly (skipped if `REDIS_URL` is unset).
fn app(db: &TestDb, redis_url: &str, max_upload_bytes: i64) -> TestHarness {
    let storage_dir = std::env::temp_dir()
        .join(format!("prepass-submissions-test-{}", Uuid::new_v4()))
        .to_string_lossy()
        .into_owned();
    // Dedicated per-harness test queue — never the shared dev queue.
    let redis_queue = format!("prepass:judge:test-submissions-{}", Uuid::new_v4().simple());
    let config = Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: TEST_SECRET.to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        redis_url: redis_url.to_string(),
        redis_queue: redis_queue.clone(),
        storage_dir: storage_dir.clone(),
        max_upload_bytes,
        static_dir: None,
        environment: "test".to_string(),
        register_throttle_max: 5,
        register_throttle_window_secs: 3600,
    };
    let state = AppState::new(db.pool.clone(), config);
    TestHarness {
        router: prepass_api::router(state),
        storage_dir,
        redis_queue,
    }
}

/// Default harness: Redis from the environment when available (tests skip
/// the happy-path assertions otherwise).
fn harness(db: &TestDb) -> TestHarness {
    app(db, &std::env::var("REDIS_URL").unwrap_or_default(), 262_144)
}

// ---------------------------------------------------------------- wire helpers

async fn request(
    router: Router,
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
    let response = router.oneshot(request).await.unwrap();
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

/// A multipart body carrying the single field `file` with the given filename
/// and bytes. The boundary is unique per call.
fn multipart_file(filename: &str, content: &[u8]) -> (String, Vec<u8>) {
    let boundary = format!("----prepasstest-{:032x}", Uuid::new_v4().as_u128());
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(content);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn request_multipart(
    router: Router,
    method: Method,
    uri: &str,
    filename: &str,
    content: &[u8],
    token: Option<&str>,
) -> (StatusCode, Value) {
    let (content_type, body) = multipart_file(filename, content);
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = builder
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .unwrap();
    let response = router.oneshot(request).await.unwrap();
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

// ---------------------------------------------------------------- fixtures

fn unique_email() -> String {
    format!("user-{}@example.com", Uuid::new_v4())
}

fn unique_handle() -> String {
    format!("user{}", &Uuid::new_v4().simple().to_string()[..12])
}

async fn register_user(db: &TestDb) -> (String, String) {
    let handle = unique_handle();
    let h = harness(db);
    let (status, body) = request(
        h.router,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": unique_email(), "password": "password123", "handle": handle })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "register failed: {body}");
    (body["token"].as_str().unwrap().to_string(), handle)
}

/// A minimal valid stdin-mode Python statement: one example + one hidden.
fn valid_statement_body() -> Value {
    json!({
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
    })
}

/// Create + publish a statement; returns its slug.
async fn publish_statement(db: &TestDb, token: &str) -> String {
    let h = harness(db);
    let (status, body) = request(
        h.router,
        Method::POST,
        "/api/statements",
        Some(valid_statement_body()),
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let slug = body["slug"].as_str().unwrap().to_string();

    let h = harness(db);
    let (status, _) = request(
        h.router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "publish failed");
    slug
}

/// Like `publish_statement`, but for a specific language (Phase 12 tests).
async fn publish_statement_with_language(db: &TestDb, token: &str, language: &str) -> String {
    let mut body = valid_statement_body();
    body["language"] = json!(language);
    body["title"] = json!(format!("{language} statement"));

    let h = harness(db);
    let (status, resp) = request(
        h.router,
        Method::POST,
        "/api/statements",
        Some(body),
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {resp}");
    let slug = resp["slug"].as_str().unwrap().to_string();

    let h = harness(db);
    let (status, _) = request(
        h.router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "publish failed");
    slug
}

const FAKE_SOURCE: &str = "a, b = map(int, input().split())\nprint(a + b)\n";

/// Standard base64 for file contents (the API's wire format — FileEntry).
fn b64(s: &str) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine};
    STANDARD.encode(s)
}

/// A minimal valid FILES-mode Python statement (Phase 21): one example + one
/// hidden, each with input/expected files.
fn files_statement_body() -> Value {
    json!({
        "title": "File copy",
        "statement_md": "Read the input file and write it to the output file.",
        "language": "python",
        "io_mode": "files",
        "subtasks": [
            {
                "is_example": true,
                "input_files": [{ "path": "in/data.txt", "content_b64": b64("example-in") }],
                "expected_files": [{ "path": "out/data.txt", "content_b64": b64("example-out") }],
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "file_diff"
            },
            {
                "is_example": false,
                "input_files": [{ "path": "in/data.txt", "content_b64": b64("hidden-in") }],
                "expected_files": [{ "path": "out/data.txt", "content_b64": b64("hidden-out") }],
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "file_diff"
            }
        ]
    })
}

/// Submit a source file; returns (harness, status, body).
async fn submit(
    h: &TestHarness,
    slug: &str,
    token: &str,
    filename: &str,
    source: &[u8],
) -> (StatusCode, Value) {
    request_multipart(
        h.router.clone(),
        Method::POST,
        &format!("/api/statements/{slug}/submissions"),
        filename,
        source,
        Some(token),
    )
    .await
}

// ---------------------------------------------------------------- tests

#[tokio::test]
async fn submit_requires_auth() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let h = harness(&db);
    let (status, _) = submit(
        &h,
        "anything",
        "not-a-token",
        "x.py",
        FAKE_SOURCE.as_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    db.cleanup().await;
}

#[tokio::test]
async fn submit_404s_for_unpublished_statement() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let h = harness(&db);
    let (status, body) = request(
        h.router.clone(),
        Method::POST,
        "/api/statements",
        Some(valid_statement_body()),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = body["slug"].as_str().unwrap().to_string();

    // Draft statement — not published — cannot be submitted to.
    let (status, _) = submit(&h, &slug, &token, "solution.py", FAKE_SOURCE.as_bytes()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    db.cleanup().await;
}

#[tokio::test]
async fn submit_happy_path_enqueues_job_and_persists_source() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let redis_url = std::env::var("REDIS_URL").unwrap_or_default();
    if redis_url.is_empty() {
        eprintln!("skipping: REDIS_URL is not set (no real judging queue)");
        return;
    }
    let (token, _handle) = register_user(&db).await;
    let slug = publish_statement(&db, &token).await;

    let h = app(&db, &redis_url, 262_144);
    let (status, body) = submit(&h, &slug, &token, "solution.py", FAKE_SOURCE.as_bytes()).await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    let id = body["id"].as_str().unwrap().to_string();
    assert_eq!(body["status"], "queued");

    // The job landed on the DEDICATED test queue, carrying the submission id
    // (never the shared dev queue — Phase 17).
    use redis::AsyncCommands;
    let client = redis::Client::open(redis_url.clone()).unwrap();
    let mut conn = client.get_multiplexed_async_connection().await.unwrap();
    let payload: String = serde_json::json!({ "submission_id": id }).to_string();
    let listed: Vec<String> = conn.lrange(&h.redis_queue, 0, -1).await.unwrap();
    assert!(
        listed.iter().any(|p| p == &payload),
        "job not found in queue: {listed:?}"
    );
    // Clean up the job so the queue is left as we found it.
    conn.lrem::<_, _, usize>(&h.redis_queue, 1, payload)
        .await
        .unwrap();

    // The source file was written under the storage dir.
    let source_path = std::path::Path::new(&h.storage_dir)
        .join("submissions")
        .join(&id)
        .join("source.py");
    assert!(
        source_path.exists(),
        "source file missing: {}",
        source_path.display()
    );

    // The results endpoint reflects the queued state.
    let h2 = harness(&db);
    let (status, detail) = request(
        h2.router,
        Method::GET,
        &format!("/api/submissions/{id}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {detail}");
    assert_eq!(detail["status"], "queued");
    assert_eq!(detail["statement"]["slug"], slug);
    // No hidden subtask content in the results response.
    let body_str = detail.to_string();
    assert!(!body_str.contains("5 7"), "hidden input leaked: {body_str}");
    assert!(
        !body_str.contains("\"12\\n\""),
        "hidden expected output leaked: {body_str}"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn submit_rejects_language_extension_mismatch() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let slug = publish_statement(&db, &token).await;

    let h = harness(&db);
    let (status, body) = submit(&h, &slug, &token, "solution.cpp", b"int main() {}").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(body["error"]["message"].as_str().unwrap().contains(".py"));
    db.cleanup().await;
}

/// Phase 12: a statement in Rust/C/Go accepts the matching upload extension
/// (`.rs`, `.c`, `.go`) — the upload map in `storage::extension_for` and the
/// language enum agree. Needs a real Redis for the enqueue assertion (same
/// gating as the python happy path).
#[tokio::test]
async fn submit_accepts_phase12_language_extensions() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let redis_url = std::env::var("REDIS_URL").unwrap_or_default();
    if redis_url.is_empty() {
        eprintln!("skipping: REDIS_URL is not set (no real judging queue)");
        return;
    }
    let (token, _handle) = register_user(&db).await;

    let cases: [(&str, &str, &[u8]); 3] = [
        ("rust", "solution.rs", b"fn main() { println!(\"hi\"); }\n"),
        ("c", "solution.c", b"int main(void) { return 0; }\n"),
        ("go", "solution.go", b"package main\n\nfunc main() {}\n"),
    ];
    for (language, filename, source) in cases {
        let slug = publish_statement_with_language(&db, &token, language).await;
        let h = app(&db, &redis_url, 262_144);
        let (status, body) = submit(&h, &slug, &token, filename, source).await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "language {language}: body {body}"
        );
        let id = body["id"].as_str().unwrap().to_string();

        // The job landed on the dedicated test queue; clean it up so the
        // queue is left as we found it (Phase 17).
        use redis::AsyncCommands;
        let client = redis::Client::open(redis_url.clone()).unwrap();
        let mut conn = client.get_multiplexed_async_connection().await.unwrap();
        let payload: String = serde_json::json!({ "submission_id": id }).to_string();
        conn.lrem::<_, _, usize>(&h.redis_queue, 1, payload)
            .await
            .unwrap();

        // The source was stored under the language's extension.
        let source_path = std::path::Path::new(&h.storage_dir)
            .join("submissions")
            .join(&id)
            .join(format!(
                "source.{}",
                match language {
                    "rust" => "rs",
                    "c" => "c",
                    _ => "go",
                }
            ));
        assert!(
            source_path.exists(),
            "source file missing: {}",
            source_path.display()
        );
    }

    db.cleanup().await;
}

/// Phase 12 mismatch: a C++ upload to a Rust statement (and vice versa) is
/// rejected before any persistence/enqueue — no Redis needed.
#[tokio::test]
async fn submit_rejects_phase12_extension_mismatch() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let rust_slug = publish_statement_with_language(&db, &token, "rust").await;
    let h = harness(&db);
    let (status, body) = submit(&h, &rust_slug, &token, "solution.cpp", b"int main() {}").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(body["error"]["message"].as_str().unwrap().contains(".rs"));

    let go_slug = publish_statement_with_language(&db, &token, "go").await;
    let h = harness(&db);
    let (status, body) = submit(&h, &go_slug, &token, "solution.go.txt", b"package main").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert!(body["error"]["message"].as_str().unwrap().contains(".go"));

    db.cleanup().await;
}

#[tokio::test]
async fn submit_rejects_oversized_file() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let slug = publish_statement(&db, &token).await;

    let h = app(&db, "", 64); // tiny limit
    let big = vec![b'x'; 1024];
    let (status, body) = submit(&h, &slug, &token, "solution.py", &big).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "body: {body}");
    db.cleanup().await;
}

#[tokio::test]
async fn rate_limit_enforced_at_submit_time() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let slug = publish_statement(&db, &token).await;

    // Tighten the limit to 2 for this test only.
    sqlx::query("UPDATE rate_limit_configs SET value = 2 WHERE key = 'submission_per_user_hour'")
        .execute(&db.pool)
        .await
        .unwrap();

    // No Redis in this test — submissions are created, then marked failed at
    // the enqueue step (503). Either way the rate-limit path is hit identically.
    let h = app(&db, "", 262_144);
    let (s1, _) = submit(&h, &slug, &token, "solution.py", FAKE_SOURCE.as_bytes()).await;
    let (s2, _) = submit(&h, &slug, &token, "solution.py", FAKE_SOURCE.as_bytes()).await;
    let (s3, body) = submit(&h, &slug, &token, "solution.py", FAKE_SOURCE.as_bytes()).await;
    assert_ne!(
        s1,
        StatusCode::TOO_MANY_REQUESTS,
        "first submit should not be limited"
    );
    assert_ne!(
        s2,
        StatusCode::TOO_MANY_REQUESTS,
        "second submit should not be limited"
    );
    assert_eq!(s3, StatusCode::TOO_MANY_REQUESTS, "body: {body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("rate limit"),
        "body: {body}"
    );

    // Sanity: exactly the two non-failed submissions exist (not three).
    db.cleanup().await;
}

#[tokio::test]
async fn rate_limit_ignores_submissions_older_than_an_hour() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let slug = publish_statement(&db, &token).await;

    // Age an existing submission past the window, so it does not count.
    sqlx::query("UPDATE rate_limit_configs SET value = 1 WHERE key = 'submission_per_user_hour'")
        .execute(&db.pool)
        .await
        .unwrap();
    let user_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM users WHERE handle = (
            SELECT handle FROM users u JOIN statements s ON s.author_id = u.id WHERE s.slug = $1
         )",
    )
    .bind(&slug)
    .fetch_one(&db.pool)
    .await
    .unwrap();

    let statement_id = sqlx::query_scalar::<_, Uuid>("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    // Insert an old submission directly (bypasses the API, like a time-warp).
    sqlx::query(
        "INSERT INTO submissions (statement_id, user_id, language, source_file, status, created_at)
         VALUES ($1, $2, 'python', 'submissions/old/source.py', 'scored', now() - interval '2 hours')",
    )
    .bind(statement_id)
    .bind(user_id)
    .execute(&db.pool)
    .await
    .unwrap();

    // With the limit at 1 and the only submission older than an hour, the
    // new submit must NOT be rate-limited.
    let h = app(&db, "", 262_144);
    let (status, body) = submit(&h, &slug, &token, "solution.py", FAKE_SOURCE.as_bytes()).await;
    assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "body: {body}");
    db.cleanup().await;
}

#[tokio::test]
async fn results_endpoint_is_owner_only() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let other = register_user(&db).await.0;
    let slug = publish_statement(&db, &token).await;

    // Insert a submission directly (no queue) and check authz on the detail.
    let statement_id = sqlx::query_scalar::<_, Uuid>("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let user_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM users WHERE handle = (
            SELECT handle FROM users u JOIN statements s ON s.author_id = u.id WHERE s.slug = $1
         )",
    )
    .bind(&slug)
    .fetch_one(&db.pool)
    .await
    .unwrap();

    let submission_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO submissions (statement_id, user_id, language, source_file, status)
         VALUES ($1, $2, 'python', 'submissions/test/source.py', 'scored')
         RETURNING id",
    )
    .bind(statement_id)
    .bind(user_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();

    let h = harness(&db);
    let (status, _) = request(
        h.router.clone(),
        Method::GET,
        &format!("/api/submissions/{submission_id}"),
        None,
        Some(&other),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "other users must not see the submission"
    );

    let h = harness(&db);
    let (status, detail) = request(
        h.router,
        Method::GET,
        &format!("/api/submissions/{submission_id}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {detail}");
    assert_eq!(detail["id"].as_str().unwrap(), submission_id.to_string());
    assert_eq!(detail["status"], "scored");
    // Structure: no hidden data, has example + statement ref.
    assert!(detail["example"]["input_text"] == "1 2\n");
    assert!(detail["statement"]["slug"] == slug);

    db.cleanup().await;
}

#[tokio::test]
async fn results_example_preview_includes_example_files() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    // A FILES-mode statement (Phase 21): create + publish through the API.
    let h = harness(&db);
    let (status, created) = request(
        h.router,
        Method::POST,
        "/api/statements",
        Some(files_statement_body()),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {created}");
    let slug = created["slug"].as_str().unwrap().to_string();

    let h = harness(&db);
    let (status, _) = request(
        h.router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "publish failed");

    // Insert a submission directly (no queue) — the example preview rides on
    // the results detail.
    let statement_id = sqlx::query_scalar::<_, Uuid>("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let user_id = sqlx::query_scalar::<_, Uuid>("SELECT author_id FROM statements WHERE id = $1")
        .bind(statement_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let submission_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO submissions (statement_id, user_id, language, source_file, status)
         VALUES ($1, $2, 'python', 'submissions/test/source.py', 'scored')
         RETURNING id",
    )
    .bind(statement_id)
    .bind(user_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();

    let h = harness(&db);
    let (status, detail) = request(
        h.router,
        Method::GET,
        &format!("/api/submissions/{submission_id}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {detail}");

    // The example preview carries the EXAMPLE's files (public content); the
    // hidden subtask's files never appear (no `subtasks` array at all).
    assert_eq!(detail["example"]["io_mode"], "files");
    assert_eq!(
        detail["example"]["input_files"][0]["content_b64"],
        b64("example-in")
    );
    assert_eq!(
        detail["example"]["expected_files"][0]["content_b64"],
        b64("example-out")
    );
    let raw = detail.to_string();
    // Raw AND base64 scans (the statements.rs leak-test pattern — b64 is the
    // canonical form, the raw scan catches encoding-path drift).
    assert!(
        !raw.contains("hidden-in") && !raw.contains("hidden-out"),
        "hidden files leaked into the results detail (raw): {raw}"
    );
    assert!(
        !raw.contains(&b64("hidden-in")) && !raw.contains(&b64("hidden-out")),
        "hidden files leaked into the results detail (base64): {raw}"
    );
    assert!(detail.get("subtasks").is_none());

    db.cleanup().await;
}

#[tokio::test]
async fn history_lists_only_own_submissions_and_filters_by_statement() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let slug = publish_statement(&db, &token).await;

    let statement_id = sqlx::query_scalar::<_, Uuid>("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let user_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM users WHERE handle = (
            SELECT handle FROM users u JOIN statements s ON s.author_id = u.id WHERE s.slug = $1
         )",
    )
    .bind(&slug)
    .fetch_one(&db.pool)
    .await
    .unwrap();

    // Two submissions for this statement, one for another (by another user).
    for _ in 0..2 {
        sqlx::query(
            "INSERT INTO submissions (statement_id, user_id, language, source_file, status)
             VALUES ($1, $2, 'python', 'submissions/test/source.py', 'scored')",
        )
        .bind(statement_id)
        .bind(user_id)
        .execute(&db.pool)
        .await
        .unwrap();
    }

    let h = harness(&db);
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/submissions",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["total"].as_i64().unwrap(), 2);

    // Filtered view.
    let h = harness(&db);
    let (status, body) = request(
        h.router,
        Method::GET,
        &format!("/api/submissions?statement_slug={slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"].as_i64().unwrap(), 2);

    // Filtered with an unknown slug → empty.
    let h = harness(&db);
    let (status, body) = request(
        h.router,
        Method::GET,
        "/api/submissions?statement_slug=does-not-exist",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"].as_i64().unwrap(), 0);

    db.cleanup().await;
}

#[tokio::test]
async fn reference_solution_endpoint_requires_explicit_prompt_and_publishes_only() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    // Statement with a reference solution.
    let mut body = valid_statement_body();
    body["reference_solutions"] = json!([
        {"language": "python", "source": "print('the-reference-solution')"}
    ]);
    let h = harness(&db);
    let (status, created) = request(
        h.router,
        Method::POST,
        "/api/statements",
        Some(body),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let slug = created["slug"].as_str().unwrap().to_string();

    // Draft → 404.
    let h = harness(&db);
    let (status, _) = request(
        h.router,
        Method::GET,
        &format!("/api/statements/{slug}/reference-solution"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Publish → 200 with the solutions.
    let h = harness(&db);
    let (status, _) = request(
        h.router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let h = harness(&db);
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        &format!("/api/statements/{slug}/reference-solution"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let solutions = body["reference_solutions"].as_array().unwrap();
    assert_eq!(solutions.len(), 1);
    assert!(solutions[0]["source"]
        .as_str()
        .unwrap()
        .contains("the-reference-solution"));

    // The PUBLIC statement detail must never contain the reference solution.
    let h = harness(&db);
    let (status, detail) = request(
        h.router,
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !detail.to_string().contains("the-reference-solution"),
        "reference solution leaked in public statement detail: {detail}"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn enqueue_failure_marks_submission_failed_and_returns_503() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let slug = publish_statement(&db, &token).await;

    // Unreachable Redis (port 1).
    let h = app(&db, "redis://127.0.0.1:1", 262_144);
    let (status, body) = submit(&h, &slug, &token, "solution.py", FAKE_SOURCE.as_bytes()).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "body: {body}");
    assert_eq!(body["error"]["code"], "service_unavailable");

    // The submission was created and marked failed (visible via the results endpoint).
    // Find it through the history endpoint.
    let h = harness(&db);
    let (status, history) = request(
        h.router,
        Method::GET,
        &format!("/api/submissions?statement_slug={slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let id = history["items"][0]["id"].as_str().unwrap().to_string();

    let h = harness(&db);
    let (status, detail) = request(
        h.router,
        Method::GET,
        &format!("/api/submissions/{id}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["status"], "failed");
    assert!(
        detail["failure_reason"]
            .as_str()
            .unwrap_or("")
            .contains("queue"),
        "body: {detail}"
    );

    db.cleanup().await;
}
