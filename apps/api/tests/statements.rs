//! Statement authoring & browse integration tests (Phase 3).
//!
//! Builds the full API router against a throwaway database and exercises the
//! create/validate/publish/browse contract, asserting in particular that
//! hidden subtask data, evaluator sources and reference solutions never
//! reach public responses.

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
        // Submission plumbing (Phase 5): no Redis in these tests, local storage.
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

/// Register a fresh user and return (token, handle).
async fn register_user(db: &TestDb) -> (String, String) {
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
    (body["token"].as_str().unwrap().to_string(), handle)
}

/// A minimal valid stdin-mode statement body with one example + one hidden subtask.
/// The title carries a unique suffix — Phase 20's quality lint BLOCKS
/// publishing a statement whose title duplicates an existing one
/// (case-insensitive), and several tests publish a second statement in one
/// DB (the delete-rule tests, the edit tests).
fn valid_statement_body() -> Value {
    json!({
        "title": format!(
            "Add two numbers-{}",
            &Uuid::new_v4().simple().to_string()[..8]
        ),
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

async fn create_statement(db: &TestDb, token: &str, body: Value) -> (StatusCode, Value) {
    request(
        app(db),
        Method::POST,
        "/api/statements",
        Some(body),
        Some(token),
    )
    .await
}

/// Standard base64 for file contents (the API's wire format — FileEntry).
fn b64(s: &str) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine};
    STANDARD.encode(s)
}

/// A valid FILES-mode statement (Phase 21): example + one hidden subtask,
/// each with input/expected files. The four contents are parameterized so
/// the leak-scan tests can embed unique markers.
fn files_statement_body(
    example_in: &str,
    example_out: &str,
    hidden_in: &str,
    hidden_out: &str,
) -> Value {
    json!({
        "title": format!(
            "Files mode-{}",
            &Uuid::new_v4().simple().to_string()[..8]
        ),
        "statement_md": "Read the input file and write the expected output file.",
        "language": "python",
        "io_mode": "files",
        "subtasks": [
            {
                "is_example": true,
                "input_files": [{ "path": "in/data.txt", "content_b64": b64(example_in) }],
                "expected_files": [{ "path": "out/data.txt", "content_b64": b64(example_out) }],
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "file_diff"
            },
            {
                "is_example": false,
                "input_files": [{ "path": "in/data.txt", "content_b64": b64(hidden_in) }],
                "expected_files": [{ "path": "out/data.txt", "content_b64": b64(hidden_out) }],
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "file_diff"
            }
        ]
    })
}

async fn publish_statement(db: &TestDb, token: &str, slug: &str) -> (StatusCode, Value) {
    request(
        app(db),
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(token),
    )
    .await
}

// ------------------------------------------------------------------ create

#[tokio::test]
async fn create_statement_returns_201_with_slug_and_hidden_subtasks_visible_to_author() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let (status, body) = create_statement(&db, &token, valid_statement_body()).await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    let slug = body["slug"].as_str().unwrap();
    assert!(!slug.is_empty());
    assert_eq!(body["status"], "draft");
    assert_eq!(body["category"], "user_uploaded");
    assert_eq!(body["subtasks"].as_array().unwrap().len(), 2);
    // The author sees hidden subtasks (this response is author-only).
    assert!(body["subtasks"][1]["input_text"] == "5 7\n");

    db.cleanup().await;
}

/// Phase 12: statement authoring accepts the new languages (Rust, C, Go) —
/// the language enum (migrations/0006) + the API enum + serde validation
/// all agree; the response echoes the stored language.
#[tokio::test]
async fn create_accepts_phase12_languages_rust_c_go() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    for language in ["rust", "c", "go"] {
        let mut body = valid_statement_body();
        body["language"] = json!(language);
        body["title"] = json!(format!("Phase 12 {language} statement"));
        let (status, resp) = create_statement(&db, &token, body).await;
        assert_eq!(status, StatusCode::CREATED, "language {language}: {resp}");
        assert_eq!(resp["language"], json!(language));
    }

    db.cleanup().await;
}

/// An unknown language stays rejected (422 — serde enum validation, same
/// path as unknown fields).
#[tokio::test]
async fn create_rejects_unknown_language() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let mut body = valid_statement_body();
    body["language"] = json!("brainfuck");
    let (status, resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "body: {resp}");

    db.cleanup().await;
}

#[tokio::test]
async fn create_statement_requires_auth() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (status, _) = request(
        app(&db),
        Method::POST,
        "/api/statements",
        Some(valid_statement_body()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    db.cleanup().await;
}

#[tokio::test]
async fn create_rejects_memory_above_harness_max() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let mut body = valid_statement_body();
    body["subtasks"][1]["memory_limit_mb"] = json!(2049);

    let (status, resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {resp}");
    assert!(
        resp["error"]["message"]
            .as_str()
            .unwrap()
            .contains("harness maximum"),
        "body: {resp}"
    );
    db.cleanup().await;
}

#[tokio::test]
async fn create_accepts_memory_at_harness_max() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let mut body = valid_statement_body();
    body["subtasks"][1]["memory_limit_mb"] = json!(2048);

    let (status, resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::CREATED, "body: {resp}");
    db.cleanup().await;
}

#[tokio::test]
async fn create_rejects_missing_example_subtask() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let mut body = valid_statement_body();
    body["subtasks"] = json!([body["subtasks"][1].clone()]); // no example at all

    let (status, resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {resp}");
    assert!(
        resp["error"]["message"]
            .as_str()
            .unwrap()
            .contains("exactly one subtask"),
        "body: {resp}"
    );
    db.cleanup().await;
}

#[tokio::test]
async fn create_rejects_two_example_subtasks() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let mut body = valid_statement_body();
    body["subtasks"][1]["is_example"] = json!(true);

    let (status, _resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    db.cleanup().await;
}

#[tokio::test]
async fn create_rejects_statement_without_hidden_subtasks() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let mut body = valid_statement_body();
    body["subtasks"] = json!([body["subtasks"][0].clone()]); // example only

    let (status, resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {resp}");
    assert!(
        resp["error"]["message"]
            .as_str()
            .unwrap()
            .contains("hidden"),
        "body: {resp}"
    );
    db.cleanup().await;
}

#[tokio::test]
async fn create_rejects_numeric_tolerance_without_tolerance() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let mut body = valid_statement_body();
    body["subtasks"][1]["comparison"] = json!("numeric_tolerance");

    let (status, _resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    db.cleanup().await;
}

#[tokio::test]
async fn create_rejects_evaluator_source_for_builtin_comparison() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let mut body = valid_statement_body();
    body["subtasks"][1]["evaluator_source"] = json!("print('x')");

    let (status, _resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    db.cleanup().await;
}

#[tokio::test]
async fn create_rejects_custom_evaluator_without_source() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let mut body = valid_statement_body();
    body["subtasks"][1]["comparison"] = json!("custom_evaluator");

    let (status, _resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    db.cleanup().await;
}

#[tokio::test]
async fn create_rejects_files_in_stdin_mode() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let mut body = valid_statement_body();
    body["subtasks"][1]["input_files"] = json!([{ "path": "a.txt", "content_b64": "aGVsbG8=" }]);

    let (status, _resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    db.cleanup().await;
}

#[tokio::test]
async fn create_files_mode_rejects_path_traversal() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let body = json!({
        "title": "Files mode",
        "statement_md": "A file-based statement.",
        "language": "python",
        "io_mode": "files",
        "subtasks": [
            {
                "is_example": true,
                "input_files": [{ "path": "in.txt", "content_b64": "aGVsbG8=" }],
                "expected_files": [{ "path": "out.txt", "content_b64": "aGVsbG8=" }],
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "file_diff"
            },
            {
                "is_example": false,
                "input_files": [{ "path": "../escape.txt", "content_b64": "aGVsbG8=" }],
                "expected_files": [{ "path": "out.txt", "content_b64": "aGVsbG8=" }],
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "file_diff"
            }
        ]
    });

    let (status, _resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    db.cleanup().await;
}

#[tokio::test]
async fn create_rejects_invalid_base64_file_content() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let body = json!({
        "title": "Files mode",
        "statement_md": "A file-based statement.",
        "language": "python",
        "io_mode": "files",
        "subtasks": [
            {
                "is_example": true,
                "input_files": [{ "path": "in.txt", "content_b64": "!!!not-base64!!!" }],
                "expected_files": [{ "path": "out.txt", "content_b64": "aGVsbG8=" }],
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "file_diff"
            },
            {
                "is_example": false,
                "input_files": [{ "path": "in.txt", "content_b64": "aGVsbG8=" }],
                "expected_files": [{ "path": "out.txt", "content_b64": "aGVsbG8=" }],
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "file_diff"
            }
        ]
    });

    let (status, _resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    db.cleanup().await;
}

#[tokio::test]
async fn create_files_mode_rejects_non_file_comparison() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    // Files mode allows ONLY file_diff / custom_evaluator (validation.rs);
    // every other comparison is a 400 — the client form restricts the select
    // to the same two, this pins the server enforcement (and the message:
    // numeric_tolerance carries a tolerance so the files-mode rule is the
    // one that fires, not the missing-tolerance check).
    for comparison in ["exact", "numeric_tolerance", "unordered_lines"] {
        let mut body = files_statement_body("a", "b", "c", "d");
        body["subtasks"][0]["comparison"] = json!(comparison);
        if comparison == "numeric_tolerance" {
            body["subtasks"][0]["tolerance"] = json!(0.1);
        }
        let (status, resp) = create_statement(&db, &token, body).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "files mode + {comparison} must be rejected: {resp}"
        );
        assert!(
            resp["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("files mode requires file_diff or custom_evaluator"),
            "wrong rejection reason for {comparison}: {resp}"
        );
    }

    db.cleanup().await;
}

#[tokio::test]
async fn create_files_mode_roundtrips_files_through_public_and_author_views() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    // ---- create: the author view (create response) carries ALL files ----
    let body = files_statement_body("example-in", "example-out", "hidden-in", "hidden-out");
    let (status, created) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let slug = created["slug"].as_str().unwrap().to_string();

    assert_eq!(
        created["subtasks"][0]["input_files"][0]["content_b64"],
        b64("example-in")
    );
    assert_eq!(
        created["subtasks"][1]["expected_files"][0]["content_b64"],
        b64("hidden-out")
    );

    // ---- publish, then the PUBLIC detail carries the EXAMPLE's files ----
    let (status, _) = publish_statement(&db, &token, &slug).await;
    assert_eq!(status, StatusCode::OK);

    let (status, public) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {public}");
    assert_eq!(public["example"]["io_mode"], "files");
    assert_eq!(public["example"]["input_files"][0]["path"], "in/data.txt");
    assert_eq!(
        public["example"]["input_files"][0]["content_b64"],
        b64("example-in")
    );
    assert_eq!(
        public["example"]["expected_files"][0]["content_b64"],
        b64("example-out")
    );
    // Hidden subtask data stays out of the public shape entirely.
    assert!(public.get("subtasks").is_none());

    // ---- update round-trip: PUT replaces the files; both views follow ----
    let updated = files_statement_body("example-in", "example-out-v2", "hidden-in", "hidden-out");
    let (status, updated_resp) = request(
        app(&db),
        Method::PUT,
        &format!("/api/author/statements/{slug}"),
        Some(updated),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {updated_resp}");
    assert_eq!(
        updated_resp["subtasks"][0]["expected_files"][0]["content_b64"],
        b64("example-out-v2")
    );

    let (status, public2) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        public2["example"]["expected_files"][0]["content_b64"],
        b64("example-out-v2")
    );

    db.cleanup().await;
}

#[tokio::test]
async fn public_detail_never_leaks_hidden_files() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    // Unique markers in the HIDDEN subtask's files — the public payload must
    // carry neither the raw nor the base64 form (files serialize base64).
    let marker = format!("HIDDEN-FILES-SECRET-{}", Uuid::new_v4().simple());
    let body = files_statement_body("example-in", "example-out", &marker, &marker);
    let (_s, created) = create_statement(&db, &token, body).await;
    let slug = created["slug"].as_str().unwrap().to_string();
    let (s, _) = publish_statement(&db, &token, &slug).await;
    assert_eq!(s, StatusCode::OK);

    let (status, detail) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let raw = detail.to_string();
    assert!(
        !raw.contains(&marker),
        "leaked hidden file content (raw): {raw}"
    );
    assert!(
        !raw.contains(&b64(&marker)),
        "leaked hidden file content (base64): {raw}"
    );
    // The EXAMPLE's files are public by design (Phase 3 rule: example
    // visible, hidden never) — they ARE present.
    assert!(
        detail["example"]["input_files"].is_array(),
        "example files must be public: {detail}"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn create_generates_slug_and_dedupes() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    // ONE body for both creates — the slug-dedupe rule keys off the same
    // title (slug1, slug1-2, ...). Duplicate TITLES are fine at CREATE
    // (the Phase 20 lint blocks them at PUBLISH, not at authoring).
    let body = valid_statement_body();

    let (s1, b1) = create_statement(&db, &token, body.clone()).await;
    assert_eq!(s1, StatusCode::CREATED, "body: {b1}");
    let slug1 = b1["slug"].as_str().unwrap().to_string();

    let (s2, b2) = create_statement(&db, &token, body).await;
    assert_eq!(s2, StatusCode::CREATED, "body: {b2}");
    let slug2 = b2["slug"].as_str().unwrap().to_string();

    assert_ne!(slug1, slug2, "slugs must be unique: {slug1} vs {slug2}");
    assert!(
        slug2.starts_with(&slug1),
        "second slug should extend: {slug2}"
    );
    db.cleanup().await;
}

#[tokio::test]
async fn explicit_slug_conflict_returns_409() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let mut body = valid_statement_body();
    body["slug"] = json!("my-first-statement");

    let (s1, b1) = create_statement(&db, &token, body.clone()).await;
    assert_eq!(s1, StatusCode::CREATED, "body: {b1}");

    let (s2, _resp) = create_statement(&db, &token, body).await;
    assert_eq!(s2, StatusCode::CONFLICT);
    db.cleanup().await;
}

// ------------------------------------------------------------------ publish

#[tokio::test]
async fn publish_and_then_public_browse_flow() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let (_status, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();

    // Public detail must not exist before publish.
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = publish_statement(&db, &token, &slug).await;
    assert_eq!(status, StatusCode::OK);

    let (status, detail) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {detail}");
    assert_eq!(detail["slug"], slug);
    assert_eq!(detail["status"], "published");
    assert_eq!(detail["example"]["input_text"], "1 2\n");
    assert_eq!(detail["example"]["expected_output"], "3\n");
    assert!(detail["example"]["time_target_ms"].is_i64());
    assert!(detail["example"]["memory_limit_mb"].is_i64());

    // Re-publish → 409
    let (status, _) = publish_statement(&db, &token, &slug).await;
    assert_eq!(status, StatusCode::CONFLICT);

    db.cleanup().await;
}

#[tokio::test]
async fn public_detail_never_leaks_hidden_subtasks() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();
    let (s, _) = publish_statement(&db, &token, &slug).await;
    assert_eq!(s, StatusCode::OK);

    let (status, detail) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // No hidden subtask data anywhere in the public payload.
    let raw = detail.to_string();
    assert!(
        !raw.contains("evaluator_source"),
        "leaked evaluator_source: {raw}"
    );
    assert!(
        !raw.contains("reference_solutions"),
        "leaked reference_solutions: {raw}"
    );
    assert!(!raw.contains("5 7\n"), "leaked hidden subtask input: {raw}");
    assert!(
        !raw.contains("12\n"),
        "leaked hidden subtask expected output: {raw}"
    );
    assert!(
        detail["example"].is_object(),
        "example subtask missing: {detail}"
    );
    assert!(
        detail["example"]["input_text"] == "1 2\n",
        "example subtask must be visible: {detail}"
    );
    // No `subtasks` array at all on the public path.
    assert!(
        detail.get("subtasks").is_none(),
        "public detail leaked subtasks: {raw}"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn public_detail_never_leaks_evaluator_source_for_custom_evaluator() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let mut body = valid_statement_body();
    body["subtasks"][0]["comparison"] = json!("custom_evaluator");
    body["subtasks"][0]["evaluator_source"] = json!("print('secret-evaluator-logic')");

    let (s, created) = create_statement(&db, &token, body).await;
    assert_eq!(s, StatusCode::CREATED, "body: {created}");
    let slug = created["slug"].as_str().unwrap().to_string();
    let (s, _) = publish_statement(&db, &token, &slug).await;
    assert_eq!(s, StatusCode::OK);

    let (status, detail) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let raw = detail.to_string();
    assert!(
        !raw.contains("secret-evaluator-logic"),
        "leaked evaluator source: {raw}"
    );
    // The example is still visible with its requirements.
    assert!(detail["example"]["comparison"] == "custom_evaluator");
    assert!(detail["example"]["input_text"] == "1 2\n");

    db.cleanup().await;
}

#[tokio::test]
async fn reference_solutions_visible_to_author_only() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let mut body = valid_statement_body();
    body["reference_solutions"] = json!([
        { "language": "python", "source": "print('reference-code-do-not-leak')" }
    ]);

    let (s, created) = create_statement(&db, &token, body).await;
    assert_eq!(s, StatusCode::CREATED, "body: {created}");
    let slug = created["slug"].as_str().unwrap().to_string();

    // Author view contains the reference solution.
    let (status, author_view) = request(
        app(&db),
        Method::GET,
        &format!("/api/author/statements/{slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        author_view["reference_solutions"][0]["source"],
        "print('reference-code-do-not-leak')"
    );

    // Publish, then check public detail.
    let (s, _) = publish_statement(&db, &token, &slug).await;
    assert_eq!(s, StatusCode::OK);
    let (status, public) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let raw = public.to_string();
    assert!(
        !raw.contains("reference-code-do-not-leak"),
        "leaked reference solution: {raw}"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn browse_list_shows_only_published_and_filters_by_category() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();

    // Draft not listed.
    let (status, list) = request(app(&db), Method::GET, "/api/statements", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["total"], 0);

    let (s, _) = publish_statement(&db, &token, &slug).await;
    assert_eq!(s, StatusCode::OK);

    let (_status, list) = request(
        app(&db),
        Method::GET,
        "/api/statements?category=user_uploaded",
        None,
        None,
    )
    .await;
    assert_eq!(list["total"], 1);
    assert_eq!(list["items"][0]["slug"], slug);
    assert!(list["items"][0]["hidden_subtask_count"].as_i64() == Some(1));

    // The curated tab must be empty for a user-uploaded statement.
    let (_status, curated) = request(
        app(&db),
        Method::GET,
        "/api/statements?category=curated",
        None,
        None,
    )
    .await;
    assert_eq!(curated["total"], 0);

    // Draft must never appear even with page param explicitly.
    let (_status, paged) = request(
        app(&db),
        Method::GET,
        "/api/statements?page=1&per_page=5",
        None,
        None,
    )
    .await;
    assert_eq!(paged["total"], 1);

    db.cleanup().await;
}

// ------------------------------------------------------------------ author views

#[tokio::test]
async fn author_view_is_owner_only_and_returns_hidden_subtasks() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let (other_token, _other_handle) = register_user(&db).await;

    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();

    // Another user gets 404 (not 403 or 200).
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/author/statements/{slug}"),
        None,
        Some(&other_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, author_view) = request(
        app(&db),
        Method::GET,
        &format!("/api/author/statements/{slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(author_view["subtasks"].as_array().unwrap().len(), 2);
    assert_eq!(author_view["subtasks"][1]["input_text"], "5 7\n");
    assert!(author_view["reference_solutions"].is_array());

    db.cleanup().await;
}

#[tokio::test]
async fn my_statements_list_shows_any_status() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();

    let (_status, list) = request(
        app(&db),
        Method::GET,
        "/api/author/statements",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(list["total"], 1);
    assert_eq!(list["items"][0]["status"], "draft");

    let (s, _) = publish_statement(&db, &token, &slug).await;
    assert_eq!(s, StatusCode::OK);

    let (_status, list) = request(
        app(&db),
        Method::GET,
        "/api/author/statements",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(list["items"][0]["status"], "published");

    db.cleanup().await;
}

// ------------------------------------------------------------------ update

#[tokio::test]
async fn update_replaces_title_md_and_subtasks() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();

    let mut body = valid_statement_body();
    body["title"] = json!("Subtract two numbers");
    body["statement_md"] = json!("Read two integers and print their difference.");
    body["subtasks"][0]["expected_output"] = json!("-1\n");

    let (status, updated) = request(
        app(&db),
        Method::PUT,
        &format!("/api/author/statements/{slug}"),
        Some(body),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    assert_eq!(updated["title"], "Subtract two numbers");
    assert_eq!(updated["subtasks"][0]["expected_output"], "-1\n");

    // Public view reflects the update (statement was published first).
    publish_statement(&db, &token, &slug).await;
    let (_status, public) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(public["title"], "Subtract two numbers");

    db.cleanup().await;
}

#[tokio::test]
async fn update_rejects_immutable_slug_change() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();

    let mut body = valid_statement_body();
    body["slug"] = json!("a-completely-different-slug");

    let (status, _resp) = request(
        app(&db),
        Method::PUT,
        &format!("/api/author/statements/{slug}"),
        Some(body),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    db.cleanup().await;
}

#[tokio::test]
async fn update_rejects_memory_above_harness_max() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();

    let mut body = valid_statement_body();
    body["subtasks"][1]["memory_limit_mb"] = json!(9999);

    let (status, _resp) = request(
        app(&db),
        Method::PUT,
        &format!("/api/author/statements/{slug}"),
        Some(body),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    db.cleanup().await;
}

#[tokio::test]
async fn delete_works_for_draft_and_rejects_published() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();

    let (s, _) = publish_statement(&db, &token, &slug).await;
    assert_eq!(s, StatusCode::OK);

    // Published cannot be deleted.
    let (status, _) = request(
        app(&db),
        Method::DELETE,
        &format!("/api/author/statements/{slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // A draft can be deleted.
    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug2 = created["slug"].as_str().unwrap().to_string();
    let (status, _) = request(
        app(&db),
        Method::DELETE,
        &format!("/api/author/statements/{slug2}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Deleted → 404
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/author/statements/{slug2}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

#[tokio::test]
async fn publish_requires_owner_and_rejects_published_state() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;
    let (other_token, _other) = register_user(&db).await;

    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();

    // Another user cannot publish.
    let (status, _) = publish_statement(&db, &other_token, &slug).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Owner publishes.
    let (status, _) = publish_statement(&db, &token, &slug).await;
    assert_eq!(status, StatusCode::OK);

    // Second publish → 409
    let (status, _) = publish_statement(&db, &token, &slug).await;
    assert_eq!(status, StatusCode::CONFLICT);

    db.cleanup().await;
}

#[tokio::test]
async fn create_rejects_unknown_fields_and_missing_subtasks() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    // Unknown field: client cannot set category/status — server forces draft/user_uploaded.
    let mut body = valid_statement_body();
    body["category"] = json!("curated");
    body["status"] = json!("published");

    let (status, _resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Missing subtasks array.
    let body = json!({
        "title": "X",
        "statement_md": "Y",
        "language": "python",
        "io_mode": "stdin"
    });
    let (status, _resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    db.cleanup().await;
}

// ------------------------------------------------------------------ phase 17
// Edit policy: supersede-instead-of-delete, demote-on-edit, pending lock,
// both-400, delete rule, is_current read filtering.

/// A statement body whose hidden subtask expects a different output — used to
/// prove the edit actually replaced the graded set.
fn edited_statement_body() -> Value {
    let mut body = valid_statement_body();
    body["title"] = json!("Add two numbers (v2)");
    body["subtasks"][1]["expected_output"] = json!("13\n");
    body["subtasks"][1]["input_text"] = json!("6 7\n");
    body
}

async fn put_statement(db: &TestDb, token: &str, slug: &str, body: Value) -> (StatusCode, Value) {
    request(
        app(db),
        Method::PUT,
        &format!("/api/author/statements/{slug}"),
        Some(body),
        Some(token),
    )
    .await
}

/// The subtask ids that are current for a statement, by position.
async fn current_subtask_ids(db: &TestDb, slug: &str) -> Vec<Uuid> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT st.id FROM subtasks st JOIN statements s ON s.id = st.statement_id
         WHERE s.slug = $1 AND st.is_current ORDER BY st.position",
    )
    .bind(slug)
    .fetch_all(&db.pool)
    .await
    .unwrap()
}

/// Insert a scored judge run (one hidden-subtask result) for the statement's
/// current set, exactly the shape the worker writes. Returns the subtask ids
/// the results reference.
async fn seed_judge_history(db: &TestDb, slug: &str) -> Vec<Uuid> {
    let statement_id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let user_id: Uuid = sqlx::query_scalar("SELECT author_id FROM statements WHERE id = $1")
        .bind(statement_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let hidden_ids = current_subtask_ids(db, slug).await;
    let hidden_id = *hidden_ids.last().unwrap();

    let submission_id: Uuid = sqlx::query_scalar(
        "INSERT INTO submissions (statement_id, user_id, language, source_file, status)
         VALUES ($1, $2, 'python', 'submissions/test/source.py', 'scored')
         RETURNING id",
    )
    .bind(statement_id)
    .bind(user_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();

    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO judge_runs (submission_id, status, aggregate_score, duration_ms)
         VALUES ($1, 'scored', 100.0, 1234) RETURNING id",
    )
    .bind(submission_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO subtask_results (judge_run_id, subtask_id, verdict, time_ms, memory_kb,
                                        output_score, time_factor, memory_ok, score, diff_summary)
         VALUES ($1, $2, 'correct', 42, 2048, 1.0, 1.0, true, 100.0, NULL)",
    )
    .bind(run_id)
    .bind(hidden_id)
    .execute(&db.pool)
    .await
    .unwrap();

    hidden_ids
}

#[tokio::test]
async fn edit_supersedes_subtasks_and_preserves_judge_history() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();
    publish_statement(&db, &token, &slug).await;

    let old_ids = seed_judge_history(&db, &slug).await;
    assert_eq!(old_ids.len(), 2);

    // Edit: change the subtasks (positions restart, old rows superseded).
    let (status, updated) = put_statement(&db, &token, &slug, edited_statement_body()).await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    assert_eq!(updated["title"], "Add two numbers (v2)");

    // The author view shows ONLY the new current set — positions restart at 0.
    let subtasks = updated["subtasks"].as_array().unwrap();
    assert_eq!(subtasks.len(), 2);
    assert_eq!(subtasks[0]["position"], 0);
    assert_eq!(subtasks[1]["position"], 1);
    assert_eq!(subtasks[1]["expected_output"], "13\n");
    assert_eq!(subtasks[1]["input_text"], "6 7\n");

    // The old subtask rows SURVIVE, marked superseded — they keep their ids.
    let new_ids = current_subtask_ids(&db, &slug).await;
    assert_eq!(new_ids.len(), 2);
    assert!(
        new_ids.iter().all(|id| !old_ids.contains(id)),
        "the new set must be fresh rows"
    );
    let superseded: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subtasks WHERE statement_id =
            (SELECT id FROM statements WHERE slug = $1) AND is_current = FALSE",
    )
    .bind(&slug)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(superseded, 2, "old subtask rows must survive as superseded");

    // The judge history is intact: results still reference the SUPERSEDED
    // subtask ids (no cascade wipe) and the aggregate is unchanged.
    let results: Vec<Uuid> = sqlx::query_scalar(
        "SELECT r.subtask_id FROM subtask_results r
         JOIN judge_runs j ON j.id = r.judge_run_id
         JOIN submissions s ON s.id = j.submission_id
         JOIN statements st ON st.id = s.statement_id
         WHERE st.slug = $1",
    )
    .bind(&slug)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(results.len(), 1, "the old result row must survive the edit");
    assert!(
        old_ids.contains(&results[0]),
        "the result must still reference its original (superseded) subtask"
    );
    let aggregate: Option<f64> = sqlx::query_scalar(
        "SELECT j.aggregate_score FROM judge_runs j
         JOIN submissions s ON s.id = j.submission_id
         JOIN statements st ON st.id = s.statement_id
         WHERE st.slug = $1",
    )
    .bind(&slug)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(aggregate, Some(100.0));

    db.cleanup().await;
}

#[tokio::test]
async fn edit_demotes_curated_approved_statement_to_user_uploaded() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();
    publish_statement(&db, &token, &slug).await;

    // Simulate a curator approval (the approve flow sets both fields).
    sqlx::query(
        "UPDATE statements SET category = 'curated', curation_status = 'approved'
         WHERE slug = $1",
    )
    .bind(&slug)
    .execute(&db.pool)
    .await
    .unwrap();

    let (status, updated) = put_statement(&db, &token, &slug, edited_statement_body()).await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    assert_eq!(updated["category"], "user_uploaded");
    assert_eq!(updated["curation_status"], "none");

    let (category, curation): (String, String) = sqlx::query_as(
        "SELECT category::text, curation_status::text FROM statements WHERE slug = $1",
    )
    .bind(&slug)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(category, "user_uploaded");
    assert_eq!(curation, "none");

    db.cleanup().await;
}

#[tokio::test]
async fn edit_keeps_curation_state_for_user_uploaded_and_draft_statements() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    // A rejected user-uploaded statement keeps its state on edit.
    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();
    publish_statement(&db, &token, &slug).await;
    sqlx::query("UPDATE statements SET curation_status = 'rejected' WHERE slug = $1")
        .bind(&slug)
        .execute(&db.pool)
        .await
        .unwrap();

    let (status, updated) = put_statement(&db, &token, &slug, edited_statement_body()).await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    assert_eq!(updated["category"], "user_uploaded");
    assert_eq!(updated["curation_status"], "rejected");

    // A draft edit does not touch the curation fields at all.
    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let draft_slug = created["slug"].as_str().unwrap().to_string();
    let (status, updated) = put_statement(&db, &token, &draft_slug, edited_statement_body()).await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    assert_eq!(updated["status"], "draft");
    assert_eq!(updated["category"], "user_uploaded");
    assert_eq!(updated["curation_status"], "none");

    db.cleanup().await;
}

#[tokio::test]
async fn edit_and_delete_are_locked_while_curation_pending() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();
    publish_statement(&db, &token, &slug).await;
    sqlx::query("UPDATE statements SET curation_status = 'pending' WHERE slug = $1")
        .bind(&slug)
        .execute(&db.pool)
        .await
        .unwrap();

    // Edit → 409 with a clear message.
    let (status, body) = put_statement(&db, &token, &slug, edited_statement_body()).await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("curation in progress"),
        "unexpected message: {message}"
    );

    // Delete on a PUBLISHED statement is rejected by the draft rule first
    // (409 either way). The pending delete-lock itself is exercised on a
    // DRAFT + pending statement below — the state Phase 18's unpublish will
    // make reachable; the guard exists now.
    let (status, _) = request(
        app(&db),
        Method::DELETE,
        &format!("/api/author/statements/{slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // A draft under curation is locked against deletion too.
    let (_s, created2) = create_statement(&db, &token, valid_statement_body()).await;
    let draft_slug = created2["slug"].as_str().unwrap().to_string();
    sqlx::query("UPDATE statements SET curation_status = 'pending' WHERE slug = $1")
        .bind(&draft_slug)
        .execute(&db.pool)
        .await
        .unwrap();
    let (status, body) = request(
        app(&db),
        Method::DELETE,
        &format!("/api/author/statements/{draft_slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("curation in progress"),
        "body: {body}"
    );

    // The subtasks were NOT touched by the rejected edit.
    let current = current_subtask_ids(&db, &slug).await;
    assert_eq!(current.len(), 2);
    let superseded: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subtasks WHERE statement_id =
            (SELECT id FROM statements WHERE slug = $1) AND is_current = FALSE",
    )
    .bind(&slug)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(superseded, 0);

    // After the decision lands (rejected here) the statement unlocks.
    sqlx::query("UPDATE statements SET curation_status = 'rejected' WHERE slug = $1")
        .bind(&slug)
        .execute(&db.pool)
        .await
        .unwrap();
    let (status, _) = put_statement(&db, &token, &slug, edited_statement_body()).await;
    assert_eq!(status, StatusCode::OK);

    db.cleanup().await;
}

#[tokio::test]
async fn create_and_update_reject_io_mode_both() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    // Create with statement-level 'both' → 400.
    let mut body = valid_statement_body();
    body["io_mode"] = json!("both");
    let (status, resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {resp}");
    assert!(resp["error"]["message"]
        .as_str()
        .unwrap()
        .contains("io_mode 'both' is not supported"));

    // Update with statement-level 'both' → 400.
    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();
    let mut body = valid_statement_body();
    body["io_mode"] = json!("both");
    let (status, resp) = put_statement(&db, &token, &slug, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {resp}");
    assert!(resp["error"]["message"]
        .as_str()
        .unwrap()
        .contains("io_mode 'both' is not supported"));

    // A per-subtask 'both' override is rejected the same way.
    let mut body = valid_statement_body();
    body["subtasks"][0]["io_mode"] = json!("both");
    let (status, resp) = create_statement(&db, &token, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {resp}");
    assert!(resp["error"]["message"]
        .as_str()
        .unwrap()
        .contains("io_mode 'both' is not supported"));

    db.cleanup().await;
}

#[tokio::test]
async fn delete_requires_draft_and_zero_submissions() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    // A draft with zero submissions deletes fine (covered above too); the
    // new rule is the submission guard.
    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();

    // Give the DRAFT a submission directly (the API cannot — submissions need
    // a published statement — but history must block the delete either way).
    sqlx::query(
        "INSERT INTO submissions (statement_id, user_id, language, source_file, status)
         VALUES (
            (SELECT id FROM statements WHERE slug = $1),
            (SELECT author_id FROM statements WHERE slug = $1),
            'python', 'submissions/test/source.py', 'scored')",
    )
    .bind(&slug)
    .execute(&db.pool)
    .await
    .unwrap();

    let (status, body) = request(
        app(&db),
        Method::DELETE,
        &format!("/api/author/statements/{slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("statements with submissions cannot be deleted"),
        "body: {body}"
    );

    // A non-draft still gets the draft-only message (checked before the
    // submission guard).
    let (_s, created2) = create_statement(&db, &token, valid_statement_body()).await;
    let slug2 = created2["slug"].as_str().unwrap().to_string();
    publish_statement(&db, &token, &slug2).await;
    let (status, body) = request(
        app(&db),
        Method::DELETE,
        &format!("/api/author/statements/{slug2}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("only draft statements can be deleted"));

    db.cleanup().await;
}

#[tokio::test]
async fn superseded_subtasks_are_invisible_in_every_read_path() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    // Statement with TWO hidden subtasks; after the edit only ONE remains.
    let mut body = valid_statement_body();
    body["subtasks"] = json!([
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
        },
        {
            "is_example": false,
            "input_text": "9 9\n",
            "expected_output": "18\n",
            "time_target_ms": 100,
            "time_limit_ms": 500,
            "memory_limit_mb": 256,
            "comparison": "exact"
        }
    ]);
    let (_s, created) = create_statement(&db, &token, body).await;
    let slug = created["slug"].as_str().unwrap().to_string();
    publish_statement(&db, &token, &slug).await;

    // Edit down to one hidden subtask with a NEW example output.
    let mut edited = edited_statement_body();
    edited["subtasks"][0]["expected_output"] = json!("4\n");
    let (status, _) = put_statement(&db, &token, &slug, edited).await;
    assert_eq!(status, StatusCode::OK);

    // Public detail: the example is the CURRENT one (the superseded example
    // with "3\n" is gone).
    let (_status, public) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(public["example"]["expected_output"], "4\n");

    // Author view: only the current subtasks (example + one hidden).
    let (_status, author) = request(
        app(&db),
        Method::GET,
        &format!("/api/author/statements/{slug}"),
        None,
        Some(&token),
    )
    .await;
    let subtasks = author["subtasks"].as_array().unwrap();
    assert_eq!(subtasks.len(), 2, "superseded subtasks must not appear");
    assert_eq!(subtasks[0]["expected_output"], "4\n");

    // Browse list: the hidden count reflects the CURRENT set only.
    let (_status, list) = request(app(&db), Method::GET, "/api/statements", None, None).await;
    let card = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["slug"] == slug)
        .expect("statement in browse list");
    assert_eq!(card["hidden_subtask_count"], 1);

    // Curation review payload: insert a curation request directly (the API
    // path needs Redis) and check the curator-facing detail as a curator —
    // it must expose only the current subtasks.
    sqlx::query(
        "INSERT INTO curation_requests (statement_id, submitter_id, decision)
         VALUES (
            (SELECT id FROM statements WHERE slug = $1),
            (SELECT author_id FROM statements WHERE slug = $1),
            'pending')",
    )
    .bind(&slug)
    .execute(&db.pool)
    .await
    .unwrap();
    let request_id: Uuid = sqlx::query_scalar(
        "SELECT cr.id FROM curation_requests cr
         JOIN statements s ON s.id = cr.statement_id WHERE s.slug = $1",
    )
    .bind(&slug)
    .fetch_one(&db.pool)
    .await
    .unwrap();

    // Promote a second user to curator (direct SQL — same pattern as the
    // curation tests) and read the review payload: it must expose only the
    // current subtasks.
    let (curator_token, curator_handle) = register_user(&db).await;
    sqlx::query("UPDATE users SET role = 'curator' WHERE handle = $1")
        .bind(&curator_handle)
        .execute(&db.pool)
        .await
        .unwrap();

    let (status, detail) = request(
        app(&db),
        Method::GET,
        &format!("/api/curation/requests/{request_id}"),
        None,
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {detail}");
    let subtasks = detail["statement"]["subtasks"].as_array().unwrap();
    assert_eq!(
        subtasks.len(),
        2,
        "the curation review payload must not expose superseded subtasks"
    );
    assert_eq!(subtasks[0]["expected_output"], "4\n");

    db.cleanup().await;
}

/// Phase 17 (review addition): the edit transaction must leave NO partial
/// state when an insert fails mid-way. `update_my_statement` runs
/// statement-update → supersede → insert-loop in ONE transaction and only
/// commits at the very end; every failure before the commit propagates with
/// `?`, dropping the `sqlx::Transaction` — whose `Drop` starts a rollback
/// (sqlx-core 0.8). A half-superseded statement (old rows marked
/// `is_current = FALSE`, no current rows left) would be corrupted: no example,
/// nothing to judge, nothing to show. This test forces exactly that failure
/// mode — a partial-unique-index violation inside the insert loop — and
/// proves the whole transaction unwinds.
#[tokio::test]
async fn failed_edit_rolls_back_the_supersede_and_inserts() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let (_s, created) = create_statement(&db, &token, valid_statement_body()).await;
    let slug = created["slug"].as_str().unwrap().to_string();
    publish_statement(&db, &token, &slug).await;

    let before = current_subtask_ids(&db, &slug).await;
    assert_eq!(before.len(), 2);

    let statement_id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    let mut tx = db.pool.begin().await.unwrap();
    // 1. supersede — the handler's exact SQL.
    sqlx::query(
        "UPDATE subtasks SET is_current = FALSE WHERE statement_id = $1 AND is_current = TRUE",
    )
    .bind(statement_id)
    .execute(&mut *tx)
    .await
    .unwrap();
    // 2. first new current row — succeeds.
    sqlx::query(
        "INSERT INTO subtasks (statement_id, position, weight, is_example, hidden, input_text, \
         expected_output, time_target_ms, time_limit_ms, memory_limit_mb, comparison, is_current) \
         VALUES ($1, 0, 1.0, true, false, '1 2\n', '3\n', 100, 500, 256, 'exact', TRUE)",
    )
    .bind(statement_id)
    .execute(&mut *tx)
    .await
    .unwrap();
    // 3. second insert collides with the first on the current position → error.
    let dup = sqlx::query(
        "INSERT INTO subtasks (statement_id, position, weight, is_example, hidden, input_text, \
         expected_output, time_target_ms, time_limit_ms, memory_limit_mb, comparison, is_current) \
         VALUES ($1, 0, 1.0, false, true, '5 7\n', '12\n', 100, 500, 256, 'exact', TRUE)",
    )
    .bind(statement_id)
    .execute(&mut *tx)
    .await;
    assert!(
        dup.is_err(),
        "the partial unique index must reject the duplicate current position"
    );
    // 4. the handler's error path: `?` propagates, the transaction is dropped
    //    WITHOUT commit → sqlx starts a rollback on drop.
    drop(tx);

    // No partial state: the ORIGINAL set is still current, ids unchanged,
    // and not a single new row was written.
    let after = current_subtask_ids(&db, &slug).await;
    assert_eq!(
        after, before,
        "the rolled-back edit must leave the current set untouched"
    );
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM subtasks WHERE statement_id = $1")
        .bind(statement_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(total, 2, "no partial inserts may survive the rollback");
    let superseded: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subtasks WHERE statement_id = $1 AND is_current = FALSE",
    )
    .bind(statement_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(superseded, 0, "the supersede itself must be rolled back");

    db.cleanup().await;
}
