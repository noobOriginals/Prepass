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
async fn create_generates_slug_and_dedupes() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _handle) = register_user(&db).await;

    let (s1, b1) = create_statement(&db, &token, valid_statement_body()).await;
    assert_eq!(s1, StatusCode::CREATED, "body: {b1}");
    let slug1 = b1["slug"].as_str().unwrap().to_string();

    let (s2, b2) = create_statement(&db, &token, valid_statement_body()).await;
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
