//! Phase 22 — browse search/filter/sort, account self-service, and the
//! owner-only source view.
//!
//! Covers:
//!   * `GET /api/statements` gains `?q=` (title ILIKE with the shared
//!     escaping — `%`/`_`/`\` lose their wildcard meaning), `?language=`
//!     (enum-validated, case-insensitive), `?sort=` (newest|oldest|title
//!     whitelist, default newest — the Phase 18 e2e page-1 assumption);
//!     they combine with the tab + pagination params and never surface
//!     drafts/closed statements.
//!   * `PATCH /api/me` account flows: handle change (success, 409 taken,
//!     400 invalid, session stays healthy) and password change (wrong
//!     current password is a 400 — Phase 22 — NOT a session-killing 401;
//!     a successful change invalidates EVERY outstanding session).
//!   * `GET /api/submissions/{id}/source`: owner 200 + content, stranger /
//!     non-existent 404 (existence-hiding), missing stored file → a clear
//!     404 (storage loss — never a 500).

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
}

fn app(db: &TestDb) -> TestHarness {
    let storage_dir = std::env::temp_dir()
        .join(format!("prepass-phase22-test-{}", Uuid::new_v4()))
        .to_string_lossy()
        .into_owned();
    let config = Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: TEST_SECRET.to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        // No Redis in these tests: the source-view test uploads through the
        // 503 enqueue-failure path deliberately (the row + the stored file
        // exist regardless — the source view never enqueues).
        redis_url: String::new(),
        redis_queue: format!("prepass:judge:test-phase22-{}", Uuid::new_v4().simple()),
        storage_dir: storage_dir.clone(),
        max_upload_bytes: 262_144,
        static_dir: None,
        environment: "test".to_string(),
        register_throttle_max: 5,
        register_throttle_window_secs: 3600,
    };
    let state = AppState::new(db.pool.clone(), config);
    TestHarness {
        router: prepass_api::router(state),
        storage_dir,
    }
}

// ---------------------------------------------------------------- wire helpers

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

/// A multipart body carrying the single field `file` (the upload shape of
/// POST /api/statements/{slug}/submissions).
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

fn unique_email() -> String {
    format!("user-{}@example.com", Uuid::new_v4())
}

fn unique_handle() -> String {
    format!("user{}", &Uuid::new_v4().simple().to_string()[..12])
}

/// Register a fresh user; returns (token, handle).
async fn register_user(db: &TestDb, handle: &str) -> String {
    let (status, body) = request(
        app(db).router,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": unique_email(), "password": "password123", "handle": handle })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "register failed: {body}");
    body["token"].as_str().unwrap().to_string()
}

/// Insert a published statement directly (bypasses authoring validation —
/// the browse/source tests only need the row). `age_days` spaces the rows
/// apart for the sort tests; `closed` plants the Phase 18 close state.
async fn insert_published_statement(
    db: &TestDb,
    author_id: Uuid,
    title: &str,
    language: &str,
    category: &str,
    age_days: i64,
    closed: bool,
) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO statements (id, slug, title, statement_md, language, io_mode, category, status, author_id, created_at, closed_at)
         VALUES ($1, $2, $3, 'text', $4::language, 'stdin', $5::statement_category, 'published', $6, now() - ($7::text || ' days')::interval, $8)",
    )
    .bind(id)
    .bind(format!("stmt-{}", Uuid::new_v4().simple()))
    .bind(title)
    .bind(language)
    .bind(category)
    .bind(author_id)
    .bind(age_days)
    .bind(if closed { Some(chrono::Utc::now()) } else { None })
    .execute(&db.pool)
    .await
    .unwrap();
    id
}

async fn user_id_by_handle(db: &TestDb, handle: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM users WHERE handle = $1")
        .bind(handle)
        .fetch_one(&db.pool)
        .await
        .unwrap()
}

// ================================================================ browse: q

#[tokio::test]
async fn browse_q_matches_titles_case_insensitively() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let h = app(&db);
    let _ = register_user(&db, "browse_q_ci").await;
    let author = user_id_by_handle(&db, "browse_q_ci").await;
    insert_published_statement(
        &db,
        author,
        "Alpha Beta",
        "python",
        "user_uploaded",
        3,
        false,
    )
    .await;
    insert_published_statement(
        &db,
        author,
        "Totally Different",
        "python",
        "user_uploaded",
        2,
        false,
    )
    .await;

    let titles = |v: &Value| -> Vec<String> {
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["title"].as_str().unwrap().to_string())
            .collect()
    };

    // Substring match, case-insensitive (ILIKE).
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?q=alpha",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(titles(&body), vec!["Alpha Beta".to_string()]);

    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?q=ALPHA",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(titles(&body), vec!["Alpha Beta".to_string()]);

    // No match → empty page (not an error).
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?q=gamma",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 0);
    assert_eq!(body["items"].as_array().unwrap().len(), 0);

    db.cleanup().await;
}

#[tokio::test]
async fn browse_q_escapes_ilike_metacharacters() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let h = app(&db);
    let _ = register_user(&db, "browse_q_esc").await;
    let author = user_id_by_handle(&db, "browse_q_esc").await;
    // The `_` test: unescaped, the pattern "50_" would match "50% off" AND
    // "50X off" (`_` = any single character). Escaped, it matches NOTHING
    // (no title contains a literal "50_"). The `%` test: unescaped, "50%"
    // would match every title containing "50".
    insert_published_statement(
        &db,
        author,
        "50% off deal",
        "python",
        "user_uploaded",
        3,
        false,
    )
    .await;
    insert_published_statement(
        &db,
        author,
        "50X off deal",
        "python",
        "user_uploaded",
        2,
        false,
    )
    .await;

    let count = |v: &Value| v["total"].as_i64().unwrap();

    // "50%" matches ONLY the literal-% title (escaped).
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?q=50%25",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(count(&body), 1);
    assert_eq!(body["items"][0]["title"], "50% off deal");

    // "50_" matches NOTHING (escaped `_` is literal; unescaped it would
    // match both titles).
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?q=50_",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(count(&body), 0);

    // Sanity: an ordinary term still matches.
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?q=50X",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(count(&body), 1);
    assert_eq!(body["items"][0]["title"], "50X off deal");

    db.cleanup().await;
}

#[tokio::test]
async fn browse_q_escapes_backslash() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let h = app(&db);
    let author = {
        let _ = register_user(&db, "browse_q_bs").await;
        user_id_by_handle(&db, "browse_q_bs").await
    };
    // A literal backslash in the title. Unescaped, the pattern "a\b" would
    // collapse to "ab" (the escape eats the `b`); escaped, it matches the
    // literal "a\b".
    insert_published_statement(&db, author, r"a\b c", "python", "user_uploaded", 2, false).await;
    insert_published_statement(&db, author, "ab c", "python", "user_uploaded", 1, false).await;

    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        &format!("/api/statements?q={}", urlencode(r"a\b")),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["total"], 1);
    assert_eq!(body["items"][0]["title"], r"a\b c");

    // "ab" must NOT match the backslash title (the escape is literal).
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?q=ab",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 1);
    assert_eq!(body["items"][0]["title"], "ab c");

    db.cleanup().await;
}

/// Percent-encode a query value the way URLSearchParams does (space → '+').
fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[tokio::test]
async fn browse_q_empty_or_whitespace_is_no_filter() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let h = app(&db);
    let _ = register_user(&db, "browse_q_empty").await;
    let author = user_id_by_handle(&db, "browse_q_empty").await;
    insert_published_statement(&db, author, "First", "python", "user_uploaded", 3, false).await;
    insert_published_statement(&db, author, "Second", "python", "user_uploaded", 2, false).await;

    for uri in [
        "/api/statements",
        "/api/statements?q=",
        "/api/statements?q=%20%20",
        "/api/statements?q=%09",
    ] {
        let (status, body) = request(h.router.clone(), Method::GET, uri, None, None).await;
        assert_eq!(status, StatusCode::OK, "uri {uri}: {body}");
        assert_eq!(body["total"], 2, "uri {uri} must apply no filter");
    }

    db.cleanup().await;
}

#[tokio::test]
async fn browse_q_over_length_cap_truncates_not_rejects() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let h = app(&db);
    let author = {
        let _ = register_user(&db, "browse_q_cap").await;
        user_id_by_handle(&db, "browse_q_cap").await
    };
    // The documented cap: q is TRUNCATED to 200 characters (never 400 — a
    // shared URL must not fail), keeping the FIRST 200 characters.
    let title = "q".repeat(200);
    insert_published_statement(&db, author, &title, "python", "user_uploaded", 2, false).await;

    // 250 q's + a suffix: truncated to the first 200 q's → still matches.
    let long_q = format!("{}NOPE", "q".repeat(250));
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        &format!("/api/statements?q={}", urlencode(&long_q)),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "over-length q must not 400: {body}");
    assert_eq!(body["total"], 1);

    // A non-matching prefix stays non-matching after truncation.
    let miss_q = format!("NOPE{}", "q".repeat(250));
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        &format!("/api/statements?q={}", urlencode(&miss_q)),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 0);

    db.cleanup().await;
}

// ============================================================ browse: language

#[tokio::test]
async fn browse_language_filter_validates_enum() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let h = app(&db);
    let author = {
        let _ = register_user(&db, "browse_lang").await;
        user_id_by_handle(&db, "browse_lang").await
    };
    insert_published_statement(&db, author, "Py one", "python", "user_uploaded", 4, false).await;
    insert_published_statement(&db, author, "Cpp one", "cpp", "user_uploaded", 3, false).await;
    insert_published_statement(&db, author, "Go one", "go", "user_uploaded", 2, false).await;

    let langs = |v: &Value| -> Vec<String> {
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["language"].as_str().unwrap().to_string())
            .collect()
    };

    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?language=python",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(langs(&body), vec!["python".to_string()]);

    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?language=go",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(langs(&body), vec!["go".to_string()]);

    // Case-insensitive (mirrors the admin ?status= filter style).
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?language=Python",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(langs(&body), vec!["python".to_string()]);

    // Empty = all (same rule as q).
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?language=",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 3);

    // Invalid → a clear 400 naming the allowed values.
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?language=kotlin",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "bad_request");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("kotlin"), "message: {message}");
    assert!(
        message.contains("python|cpp|java|rust|c|go"),
        "message must name the allowed values: {message}"
    );

    db.cleanup().await;
}

// ================================================================== browse: sort

#[tokio::test]
async fn browse_sort_whitelist_and_newest_default() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let h = app(&db);
    let author = {
        let _ = register_user(&db, "browse_sort").await;
        user_id_by_handle(&db, "browse_sort").await
    };
    // Staggered ages; the title order is deliberately mixed-case so the
    // `lower(title)` ordering is observable (a binary ORDER BY would sort
    // "Bravo" before "alpha").
    insert_published_statement(&db, author, "alpha", "python", "user_uploaded", 4, false).await;
    insert_published_statement(&db, author, "Bravo", "python", "user_uploaded", 3, false).await;
    insert_published_statement(&db, author, "charlie", "python", "user_uploaded", 2, false).await;

    let titles = |v: &Value| -> Vec<String> {
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["title"].as_str().unwrap().to_string())
            .collect()
    };

    // The DEFAULT is newest-first (the Phase 18 e2e + lifecycle page-1
    // assumption) — absent, empty, and explicit all agree.
    for uri in [
        "/api/statements",
        "/api/statements?sort=",
        "/api/statements?sort=newest",
    ] {
        let (status, body) = request(h.router.clone(), Method::GET, uri, None, None).await;
        assert_eq!(status, StatusCode::OK, "uri {uri}: {body}");
        assert_eq!(
            titles(&body),
            vec!["charlie", "Bravo", "alpha"],
            "uri {uri}"
        );
    }

    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?sort=oldest",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(titles(&body), vec!["alpha", "Bravo", "charlie"]);

    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?sort=title",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(titles(&body), vec!["alpha", "Bravo", "charlie"]);

    // Invalid → a clear 400 naming the whitelist.
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?sort=random",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "bad_request");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("newest|oldest|title"),
        "message must name the whitelist: {message}"
    );

    db.cleanup().await;
}

// =================================================== browse: combined + pagination

#[tokio::test]
async fn browse_combined_filters_and_pagination() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let h = app(&db);
    let author = {
        let _ = register_user(&db, "browse_comb").await;
        user_id_by_handle(&db, "browse_comb").await
    };
    // A: old python user_uploaded "Sum problem"
    // B: mid  python user_uploaded "Sum advanced"
    // C: mid  cpp    user_uploaded "Sum problem"   (language excludes)
    // D: new  python curated       "Sum problem"   (tab excludes)
    insert_published_statement(
        &db,
        author,
        "Sum problem",
        "python",
        "user_uploaded",
        5,
        false,
    )
    .await;
    insert_published_statement(
        &db,
        author,
        "Sum advanced",
        "python",
        "user_uploaded",
        4,
        false,
    )
    .await;
    insert_published_statement(&db, author, "Sum problem", "cpp", "user_uploaded", 3, false).await;
    insert_published_statement(&db, author, "Sum problem", "python", "curated", 2, false).await;

    // category=user_uploaded + q=sum + language=python + sort=oldest →
    // {A, B}; per_page=1&page=2 → B alone; total stays 2.
    let uri = "/api/statements?category=user_uploaded&q=sum&language=python&sort=oldest&per_page=1&page=2";
    let (status, body) = request(h.router.clone(), Method::GET, uri, None, None).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["total"], 2);
    assert_eq!(body["page"], 2);
    assert_eq!(body["per_page"], 1);
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["title"], "Sum advanced");

    // Page 1 of the same query → the OLDER one (A), proving sort+page.
    let uri = "/api/statements?category=user_uploaded&q=sum&language=python&sort=oldest&per_page=1&page=1";
    let (status, body) = request(h.router.clone(), Method::GET, uri, None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"][0]["title"], "Sum problem");

    // The curated tab is untouched by the user_uploaded filters above.
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?category=curated&q=sum&language=python",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 1);
    assert_eq!(body["items"][0]["title"], "Sum problem");

    db.cleanup().await;
}

#[tokio::test]
async fn browse_filters_never_surface_drafts_or_closed() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let h = app(&db);
    let author = {
        let _ = register_user(&db, "browse_vis").await;
        user_id_by_handle(&db, "browse_vis").await
    };
    // A draft, a closed (Phase 18: status stays published, closed_at set)
    // and a published statement — all titled so the SAME q matches them.
    let draft = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO statements (id, slug, title, statement_md, language, io_mode, category, status, author_id)
         VALUES ($1, $2, 'needle draft', 'text', 'python', 'stdin', 'user_uploaded', 'draft', $3)",
    )
    .bind(draft)
    .bind(format!("draft-{}", Uuid::new_v4().simple()))
    .bind(author)
    .execute(&db.pool)
    .await
    .unwrap();
    insert_published_statement(
        &db,
        author,
        "needle closed",
        "python",
        "user_uploaded",
        2,
        true,
    )
    .await;
    insert_published_statement(
        &db,
        author,
        "needle open",
        "python",
        "user_uploaded",
        1,
        false,
    )
    .await;

    // q matches all three titles — only the open one may come back. Also
    // with the language filter on (the predicates must AND, not OR).
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        "/api/statements?q=needle&language=python",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["total"], 1);
    assert_eq!(body["items"][0]["title"], "needle open");

    db.cleanup().await;
}

// ============================================================ account: handle

#[tokio::test]
async fn account_change_handle_success_conflict_and_validation() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let h = app(&db);
    let alice = register_user(&db, "alice_handle").await;
    let _bob = register_user(&db, "taken_handle").await;

    // Success — and the session stays healthy (a handle change does NOT
    // bump auth_version; only the password change does).
    let (status, body) = request(
        h.router.clone(),
        Method::PATCH,
        "/api/me",
        Some(json!({ "handle": "newhandle" })),
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["handle"], "newhandle");

    let (status, body) =
        request(h.router.clone(), Method::GET, "/api/me", None, Some(&alice)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["handle"], "newhandle");

    // Taken → 409 with the server's message.
    let (status, body) = request(
        h.router.clone(),
        Method::PATCH,
        "/api/me",
        Some(json!({ "handle": "taken_handle" })),
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "conflict");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("handle already taken"));

    // The registration handle rules (3-32, letters/digits/underscore) —
    // 400s, and the handle stays unchanged.
    for bad in [
        "ab",
        "has space",
        "way_too_long_handle_name_exceeding_the_cap_99",
    ] {
        let (status, body) = request(
            h.router.clone(),
            Method::PATCH,
            "/api/me",
            Some(json!({ "handle": bad })),
            Some(&alice),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "handle {bad:?}: {body}");
    }
    let (status, body) =
        request(h.router.clone(), Method::GET, "/api/me", None, Some(&alice)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["handle"], "newhandle");

    db.cleanup().await;
}

// ========================================================== account: password

#[tokio::test]
async fn account_change_password_invalidates_old_sessions() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let h = app(&db);
    let email = unique_email();
    let (status, body) = request(
        h.router.clone(),
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": &email, "password": "password123", "handle": unique_handle() })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    let token = body["token"].as_str().unwrap().to_string();

    // Phase 22: a WRONG current password is a 400 (bad_request) — NOT a
    // 401. The caller is authenticated; a 401 would trip the frontend's
    // session-expired machinery (drop token + redirect) on a mere typo.
    // The session must stay healthy afterwards.
    let (status, body) = request(
        h.router.clone(),
        Method::PATCH,
        "/api/me",
        Some(json!({ "current_password": "wrong-password", "new_password": "newpassword456" })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], "bad_request");
    let (status, _) = request(h.router.clone(), Method::GET, "/api/me", None, Some(&token)).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the session must survive a wrong-password attempt"
    );

    // The new password must meet the ≥8 policy (400).
    let (status, body) = request(
        h.router.clone(),
        Method::PATCH,
        "/api/me",
        Some(json!({ "current_password": "password123", "new_password": "short" })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");

    // The successful change (Phase 10 mechanism: auth_version bump +
    // password_changed_at + audit event).
    let (status, body) = request(
        h.router.clone(),
        Method::PATCH,
        "/api/me",
        Some(json!({ "current_password": "password123", "new_password": "newpassword456" })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    // The version bumped + the change time recorded.
    let (auth_version, changed_at): (i32, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as("SELECT auth_version, password_changed_at FROM users WHERE email = $1")
            .bind(&email)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(auth_version, 1);
    assert!(changed_at.is_some());

    // The old token — the one used for the change — is rejected with the
    // distinguishable session_expired code (Phase 10).
    let (status, body) =
        request(h.router.clone(), Method::GET, "/api/me", None, Some(&token)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "session_expired");

    // The old password no longer signs in; the new one does, and the fresh
    // session works.
    let (status, _) = request(
        h.router.clone(),
        Method::POST,
        "/api/auth/login",
        Some(json!({ "email": email, "password": "password123" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = request(
        h.router.clone(),
        Method::POST,
        "/api/auth/login",
        Some(json!({ "email": email, "password": "newpassword456" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let fresh = body["token"].as_str().unwrap();
    let (status, _) = request(h.router.clone(), Method::GET, "/api/me", None, Some(fresh)).await;
    assert_eq!(status, StatusCode::OK);

    db.cleanup().await;
}

// ============================================================== source view

#[tokio::test]
async fn source_view_owner_only_and_missing_file_404() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let h = app(&db);
    let owner = register_user(&db, "src_owner").await;
    let stranger = register_user(&db, "src_stranger").await;
    let owner_id = user_id_by_handle(&db, "src_owner").await;

    // A published statement + a real upload. The harness has no Redis, so
    // the enqueue step fails (503) — the submission ROW and the stored file
    // exist regardless (the write precedes the enqueue), which is exactly
    // what the source view needs.
    let statement_id = insert_published_statement(
        &db,
        owner_id,
        "Source view target",
        "python",
        "user_uploaded",
        1,
        false,
    )
    .await;
    let slug: String = sqlx::query_scalar("SELECT slug FROM statements WHERE id = $1")
        .bind(statement_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    let source = "print('hello phase22')\n";
    let (status, _) = request_multipart(
        h.router.clone(),
        Method::POST,
        &format!("/api/statements/{slug}/submissions"),
        "main.py",
        source.as_bytes(),
        Some(&owner),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "the no-Redis harness must fail at the enqueue step"
    );

    let submission_id: Uuid = sqlx::query_scalar("SELECT id FROM submissions WHERE user_id = $1")
        .bind(owner_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    // Owner → 200 with the exact stored content.
    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        &format!("/api/submissions/{submission_id}/source"),
        None,
        Some(&owner),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["language"], "python");
    assert_eq!(body["content"], source);

    // Stranger → 404 (existence-hiding convention).
    let (status, _) = request(
        h.router.clone(),
        Method::GET,
        &format!("/api/submissions/{submission_id}/source"),
        None,
        Some(&stranger),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Non-existent → the same 404.
    let (status, _) = request(
        h.router.clone(),
        Method::GET,
        &format!("/api/submissions/{}/source", Uuid::new_v4()),
        None,
        Some(&owner),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Unauthenticated → 401 (the endpoint is owner-gated, not public).
    let (status, _) = request(
        h.router.clone(),
        Method::GET,
        &format!("/api/submissions/{submission_id}/source"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Storage loss: delete the stored file → a CLEAR 404 (not a 500).
    let key = format!("submissions/{submission_id}/source.py");
    let path = std::path::Path::new(&h.storage_dir).join(&key);
    assert!(
        path.exists(),
        "the upload must have written the source file"
    );
    std::fs::remove_file(&path).unwrap();

    let (status, body) = request(
        h.router.clone(),
        Method::GET,
        &format!("/api/submissions/{submission_id}/source"),
        None,
        Some(&owner),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "missing file must 404, body: {body}"
    );
    assert_eq!(body["error"]["code"], "not_found");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("no longer available"));

    db.cleanup().await;
}
