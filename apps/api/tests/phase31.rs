//! Phase 31 integration tests: contests — model, management & participation.
//!
//! Covers the acceptance bar (AGENTS.md §4 Phase 31):
//!   * contest lifecycle — create (draft; the window CHECK; creator =
//!     caller; the slug rules; deny_unknown_fields), the EDIT rules (draft
//!     fully editable — incl. the PARTIAL-window merge validation: one side
//!     of the pair untouched, the merged window validated, a rejected merge
//!     writes nothing; published → the window LOCKED but the card fields
//!     editable; finished/cancelled immutable), publish (draft →
//!     published; the window must not have ended), finish (published →
//!     finished; manual — the auto-finish is Phase 32), cancel (→
//!     cancelled; terminal);
//!   * visibility — public listing (public contests for everyone; the
//!     caller's own + admins see all); private detail (creator/admin; 404
//!     for others — existence hidden); the mutation authz split (403
//!     public / 404 private for non-managers);
//!   * problem management — add/remove while draft (statement must be
//!     published + open → 404; duplicate → 409); locked once published;
//!   * participation tagging — the submit endpoint tags (contest published
//!     and inside its window and includes the statement; the 409/400/404
//!     split; validated BEFORE the rate limit); no submission row on any
//!     reject; untagged unaffected; `scores` never touched; a submission
//!     may carry BOTH tags (session and contest);
//!   * the statement-scoped live surface (GET /api/statements/{slug}/
//!     contests) — live + included + visibility-filtered;
//!   * the hidden-subtask rule — the contest DTOs carry public statement
//!     shapes / card text only (the recursive leak scan + key-set pins).
//!
//! The tagging round-trip goes through the REAL submit endpoint (needs
//! REDIS_URL — the enqueue succeeds onto a dedicated test queue; skipped
//! without it, the same pattern as tests/submissions.rs + phase30.rs).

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
    // The contest endpoints never enqueue; the tagging round-trip does (the
    // real submit path) — Redis from the environment when available, the
    // tagging tests skip without it (the phase30 pattern).
    let config = Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: TEST_SECRET.to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        redis_url: std::env::var("REDIS_URL").unwrap_or_default(),
        redis_queue: format!("prepass:judge:test-phase31-{}", Uuid::new_v4().simple()),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-phase31-test-{}", Uuid::new_v4()))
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

/// A multipart body carrying the `file` field + the OPTIONAL tag text fields
/// (the Phase 30 `practice_session_id` + the Phase 31 `contest_id`). The
/// boundary is unique per call (the tests/submissions.rs shape).
fn multipart_with_tags(
    filename: &str,
    content: &[u8],
    practice_session_id: Option<&str>,
    contest_id: Option<&str>,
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
    if let Some(contest_id) = contest_id {
        body.extend_from_slice(
            format!(
                "\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"contest_id\"\r\n\r\n{contest_id}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn submit_with_tags(
    app: Router,
    slug: &str,
    token: &str,
    practice_session_id: Option<&str>,
    contest_id: Option<&str>,
) -> (StatusCode, Value) {
    let (content_type, body) = multipart_with_tags(
        "solution.py",
        b"print(1)\n",
        practice_session_id,
        contest_id,
    );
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

/// Register a fresh user; returns (token, id, handle).
async fn register_user(db: &TestDb) -> (String, Uuid, String) {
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
    (body["token"].as_str().unwrap().to_string(), id, handle)
}

/// Register a fresh user AND promote them to admin (direct SQL — the
/// admin.rs pattern; the visibility tests need an admin caller).
async fn register_admin(db: &TestDb) -> (String, Uuid) {
    let (_token, id, _handle) = register_user(db).await;
    sqlx::query("UPDATE users SET role = 'admin' WHERE id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap();
    // Re-login so the fresh role rides a fresh token (the role is loaded
    // from the DB per request anyway — the re-login keeps the test honest
    // about the auth path).
    let email: String = sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let (status, body) = request(
        app(db),
        Method::POST,
        "/api/auth/login",
        Some(json!({ "email": email, "password": "password123" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "admin login failed: {body}");
    (body["token"].as_str().unwrap().to_string(), id)
}

/// Seed a statement directly (the lifecycle itself is covered by the
/// statements tests — the contest tests only need the visibility states).
async fn seed_statement(
    db: &TestDb,
    author_id: Uuid,
    status: &str,
    closed: bool,
) -> (Uuid, String) {
    let slug = format!("p31-{}", &Uuid::new_v4().simple().to_string()[..12]);
    let title = format!("P31 {}", &Uuid::new_v4().simple().to_string()[..8]);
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

/// An RFC 3339 timestamp `offset_hours` from now (negative = past).
fn offset_rfc3339(offset_hours: i64) -> String {
    let moment = chrono::Utc::now() + chrono::Duration::hours(offset_hours);
    moment.to_rfc3339()
}

/// Create a contest through the API with the given window offsets (hours
/// from now). `extra` merges over the base body (slug/visibility/
/// description_md/...). Returns (status, body).
async fn create_contest(
    db: &TestDb,
    token: &str,
    starts_offset: i64,
    ends_offset: i64,
    extra: Value,
) -> (StatusCode, Value) {
    let mut body = json!({
        "title": format!("P31 contest {}", &Uuid::new_v4().simple().to_string()[..8]),
        "starts_at": offset_rfc3339(starts_offset),
        "ends_at": offset_rfc3339(ends_offset),
    });
    if let Value::Object(map) = extra {
        body.as_object_mut().unwrap().extend(map);
    }
    request(
        app(db),
        Method::POST,
        "/api/contests",
        Some(body),
        Some(token),
    )
    .await
}

/// The slug of a create/detail response.
fn slug_of(body: &Value) -> String {
    body["slug"].as_str().expect("contest slug").to_string()
}

/// The id of a create/detail response.
fn id_of(body: &Value) -> Uuid {
    body["id"]
        .as_str()
        .expect("contest id")
        .parse()
        .expect("uuid")
}

/// The slug list of a listing response.
fn listing_slugs(body: &Value) -> Vec<String> {
    body.as_array()
        .expect("listing array")
        .iter()
        .map(|c| c["slug"].as_str().expect("slug").to_string())
        .collect()
}

/// Add a problem to a contest through the API.
async fn add_problem(
    db: &TestDb,
    token: &str,
    slug: &str,
    statement_id: Uuid,
) -> (StatusCode, Value) {
    request(
        app(db),
        Method::POST,
        &format!("/api/contests/{slug}/problems"),
        Some(json!({ "statement_id": statement_id })),
        Some(token),
    )
    .await
}

/// A lifecycle transition (publish/finish/cancel) through the API.
async fn transition(db: &TestDb, token: &str, slug: &str, action: &str) -> (StatusCode, Value) {
    request(
        app(db),
        Method::POST,
        &format!("/api/contests/{slug}/{action}"),
        None,
        Some(token),
    )
    .await
}

/// Create + publish a LIVE public contest (window now-1h .. now+2h) holding
/// the given statement ids — the participation-ready fixture. Returns the
/// slug.
async fn make_live_contest(db: &TestDb, token: &str, statement_ids: &[Uuid]) -> String {
    let (status, body) = create_contest(db, token, -1, 2, json!({})).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "create live contest failed: {body}"
    );
    let slug = slug_of(&body);
    for statement_id in statement_ids {
        let (status, body) = add_problem(db, token, &slug, *statement_id).await;
        assert_eq!(status, StatusCode::CREATED, "add problem failed: {body}");
    }
    let (status, body) = transition(db, token, &slug, "publish").await;
    assert_eq!(
        status,
        StatusCode::OK,
        "publish live contest failed: {body}"
    );
    slug
}

/// The id of a contest by slug (GET as the given caller).
async fn contest_id_of(db: &TestDb, token: &str, slug: &str) -> Uuid {
    let (status, body) = request(
        app(db),
        Method::GET,
        &format!("/api/contests/{slug}"),
        None,
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "load contest {slug} failed: {body}");
    id_of(&body)
}

// ---------------------------------------------------------------- leak pins

/// The pinned top-level key set of the contest detail DTO (the leak rule:
/// the flattened summary fields + description + problems + window_state +
/// you ONLY — no hidden subtask data, no user data beyond the public
/// creator handle + the public problem statements).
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
            "created_at",
            "creator_handle",
            "description_md",
            "ends_at",
            "id",
            "is_manager",
            "problem_count",
            "problems",
            "slug",
            "starts_at",
            "status",
            "title",
            "updated_at",
            "visibility",
            "window_state",
            "you"
        ],
        "the contest detail key set must not drift (the leak pin)"
    );
}

/// The pinned top-level key set of a contest LISTING row (the public card —
/// no description_md on the listing; documented: the listing carries the
/// card data only).
fn assert_summary_keys(row: &Value) {
    let mut keys: Vec<&str> = row
        .as_object()
        .expect("summary object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "created_at",
            "creator_handle",
            "ends_at",
            "id",
            "is_manager",
            "problem_count",
            "slug",
            "starts_at",
            "status",
            "title",
            "updated_at",
            "visibility"
        ],
        "the contest summary key set must not drift (the leak pin)"
    );
}

/// Recursive scan for hidden-subtask / private keys in any contest response
/// (the phase-29/30 key-set pattern, generalized: the whole tree is scanned
/// — problems carry the PUBLIC statement summary; the listing/detail carry
/// card text + counts only).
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
                    "hidden/private key {key} must never ride a contest response"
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

// ---------------------------------------------------------------- lifecycle: create

#[tokio::test]
async fn contest_create_defaults_and_validation() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, user_id, handle) = register_user(&db).await;

    // ---- create (draft by default; the caller's card fields) ----
    let (status, body) = create_contest(
        &db,
        &token,
        1,
        5,
        json!({ "slug": "p31-create-one", "description_md": "# hello" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    assert_eq!(body["status"], "draft", "a new contest is a draft");
    assert_eq!(
        body["visibility"], "public",
        "visibility defaults to public"
    );
    assert_eq!(body["slug"], "p31-create-one");
    assert_eq!(body["description_md"], "# hello");
    assert_eq!(body["problem_count"], 0);
    assert_eq!(
        body["is_manager"], true,
        "the creator manages their contest"
    );
    assert_eq!(body["creator_handle"], handle);
    assert_eq!(
        body["window_state"], "not_started",
        "a +1h window has not started"
    );
    assert_detail_keys(&body);
    assert_no_hidden_data(&body);

    // An auto slug (absent → generated from the title — the collections'
    // shape).
    let (status, body) = create_contest(&db, &token, 1, 5, json!({})).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "auto-slug create failed: {body}"
    );
    assert!(
        body["slug"].as_str().unwrap().len() >= 3,
        "the auto slug must be generated: {body}"
    );

    // A PAST window at creation is allowed (the documented decision — the
    // lifecycle gates participation, not the create path).
    let (status, body) = create_contest(&db, &token, -10, -5, json!({})).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "a past window at creation must be allowed (documented): {body}"
    );
    assert_eq!(body["window_state"], "ended", "the past window reads ended");

    // ---- validation ----
    // Unauthenticated → 401.
    let (status, _) = create_contest(&db, "", 1, 5, json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "anonymous create → 401");

    // Empty title → 400.
    let (status, body) = create_contest(&db, &token, 1, 5, json!({ "title": "   " })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "empty title → 400: {body}");

    // Inverted window → 400 (the API guard; the CHECK is the backstop).
    let (status, body) = create_contest(&db, &token, 5, 1, json!({})).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "inverted window → 400: {body}"
    );
    // Equal window → 400 (ends_at must be AFTER starts_at — the same
    // timestamp on both sides, so the check is deterministic).
    let same = offset_rfc3339(3);
    let (status, body) = create_contest(
        &db,
        &token,
        3,
        3,
        json!({ "starts_at": same.clone(), "ends_at": same }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "equal window → 400: {body}"
    );

    // Invalid slug → 400.
    let (status, body) =
        create_contest(&db, &token, 1, 5, json!({ "slug": "NO Uppercase!" })).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "invalid slug → 400: {body}"
    );

    // Duplicate slug → 409.
    let (status, body) =
        create_contest(&db, &token, 1, 5, json!({ "slug": "p31-create-one" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "duplicate slug → 409: {body}");

    // Unknown body fields are rejected (the typed-contract convention — the
    // lifecycle owns the status, never the create body).
    let (status, _) = request(
        app(&db),
        Method::POST,
        "/api/contests",
        Some(json!({
            "title": "x", "starts_at": offset_rfc3339(1), "ends_at": offset_rfc3339(2),
            "status": "published"
        })),
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a body-carried status must be rejected (the lifecycle owns it; the repo's deny_unknown_fields convention is 422)"
    );

    // No contest was created by the rejected creates (all-or-nothing): the
    // three accepted ones exist (explicit slug, auto slug, past window).
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM contests WHERE creator_id = $1")
        .bind(user_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(count, 3, "only the three accepted creates exist: {count}");

    db.cleanup().await;
}

// ---------------------------------------------------------------- lifecycle: transitions

#[tokio::test]
async fn contest_lifecycle_transitions_and_edit_rules() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _user_id, _handle) = register_user(&db).await;
    let (stranger_token, _stranger_id, _stranger_handle) = register_user(&db).await;

    // ---- publish: draft → published (a future window) ----
    let (status, body) = create_contest(&db, &token, 2, 6, json!({ "slug": "p31-pub" })).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = slug_of(&body);
    let (status, body) = transition(&db, &token, &slug, "publish").await;
    assert_eq!(status, StatusCode::OK, "publish failed: {body}");
    assert_eq!(body["status"], "published");
    assert_eq!(
        body["window_state"], "not_started",
        "the +2h window has not started"
    );

    // A non-draft contest cannot be published again.
    let (status, body) = transition(&db, &token, &slug, "publish").await;
    assert_eq!(status, StatusCode::CONFLICT, "republish → 409: {body}");

    // A fully-past window cannot be published (the documented rule: the
    // window must be in the future or the present — ends_at > now()).
    let (status, body) = create_contest(&db, &token, -10, -5, json!({ "slug": "p31-past" })).await;
    assert_eq!(status, StatusCode::CREATED);
    let past_slug = slug_of(&body);
    let (status, body) = transition(&db, &token, &past_slug, "publish").await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a fully-past window must not publish: {body}"
    );
    // ...but a MID-window publish is allowed (the window is "present" —
    // participants simply get the remaining window; documented).
    let (status, body) = create_contest(&db, &token, -1, 2, json!({ "slug": "p31-mid" })).await;
    assert_eq!(status, StatusCode::CREATED);
    let mid_slug = slug_of(&body);
    let (status, body) = transition(&db, &token, &mid_slug, "publish").await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a mid-window publish must be allowed: {body}"
    );
    assert_eq!(body["window_state"], "open");

    // ---- the EDIT rules ----
    // DRAFT: fully editable (card + window + visibility).
    let (status, body) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/contests/{past_slug}"),
        Some(json!({
            "title": "Renamed draft",
            "description_md": "new desc",
            "starts_at": offset_rfc3339(10),
            "ends_at": offset_rfc3339(12),
            "visibility": "private"
        })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "draft edit failed: {body}");
    assert_eq!(body["title"], "Renamed draft");
    assert_eq!(body["description_md"], "new desc");
    assert_eq!(body["visibility"], "private");
    assert_eq!(
        body["window_state"], "not_started",
        "the +10h window has not started"
    );

    // PUBLISHED: the window is LOCKED (409) but the card fields stay
    // editable (the documented rule).
    let (status, body) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/contests/{slug}"),
        Some(json!({ "ends_at": offset_rfc3339(9) })),
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a published window edit must 409: {body}"
    );
    let (status, body) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/contests/{slug}"),
        Some(json!({ "title": "Renamed live", "visibility": "private" })),
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a published card edit must work: {body}"
    );
    assert_eq!(body["title"], "Renamed live");
    assert_eq!(body["visibility"], "private");

    // The window survived the card edit; the card edit flipped visibility
    // to private — a stranger's detail is now the same 404 (existence
    // hidden), the creator's still 200.
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/contests/{slug}"),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "the private flip hides the detail from strangers"
    );
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/contests/{slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["window_state"], "not_started",
        "the window survived the card edit"
    );

    // Empty PATCH → 400 (nothing to update).
    let (status, _) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/contests/{slug}"),
        Some(json!({})),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "empty PATCH → 400");

    // The slug is never editable (not in the request type — 400).
    let (status, _) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/contests/{slug}"),
        Some(json!({ "slug": "whatever" })),
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a slug edit must be rejected (immutable; deny_unknown_fields → 422)"
    );

    // A published edit that inverts the window is still a window touch →
    // 409 (the lock precedes the merge validation).
    let (status, body) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/contests/{slug}"),
        Some(json!({ "starts_at": offset_rfc3339(1), "ends_at": offset_rfc3339(8) })),
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "any published window touch → 409: {body}"
    );

    // ---- finish: published → finished (manual — Phase 31's stance) ----
    let (status, body) = transition(&db, &token, &slug, "finish").await;
    assert_eq!(status, StatusCode::OK, "finish failed: {body}");
    assert_eq!(body["status"], "finished");
    // A finished contest is IMMUTABLE (any PATCH → 409).
    let (status, body) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/contests/{slug}"),
        Some(json!({ "title": "nope" })),
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a finished contest must be immutable: {body}"
    );
    // A finished contest cannot be finished again.
    let (status, body) = transition(&db, &token, &slug, "finish").await;
    assert_eq!(status, StatusCode::CONFLICT, "refinish → 409: {body}");

    // A draft cannot be finished.
    let (status, body) = create_contest(&db, &token, 1, 5, json!({})).await;
    assert_eq!(status, StatusCode::CREATED);
    let draft_slug = slug_of(&body);
    let (status, body) = transition(&db, &token, &draft_slug, "finish").await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "finishing a draft → 409: {body}"
    );

    // ---- cancel: terminal from draft AND published ----
    let (status, body) = transition(&db, &token, &draft_slug, "cancel").await;
    assert_eq!(status, StatusCode::OK, "cancel draft failed: {body}");
    assert_eq!(body["status"], "cancelled");
    // A cancelled contest is terminal (no further transitions).
    let (status, body) = transition(&db, &token, &draft_slug, "cancel").await;
    assert_eq!(status, StatusCode::CONFLICT, "recancel → 409: {body}");
    let (status, body) = transition(&db, &token, &draft_slug, "publish").await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "publishing a cancelled → 409: {body}"
    );
    let (status, body) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/contests/{draft_slug}"),
        Some(json!({ "title": "nope" })),
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a cancelled contest must be immutable: {body}"
    );

    // A published contest can be cancelled too.
    let live_slug = make_live_contest(&db, &token, &[]).await;
    let (status, body) = transition(&db, &token, &live_slug, "cancel").await;
    assert_eq!(status, StatusCode::OK, "cancel published failed: {body}");
    assert_eq!(body["status"], "cancelled");

    // A finished contest cannot be cancelled (already terminal).
    let (status, body) = create_contest(&db, &token, -1, 2, json!({})).await;
    assert_eq!(status, StatusCode::CREATED);
    let fin_slug = slug_of(&body);
    transition(&db, &token, &fin_slug, "publish").await;
    transition(&db, &token, &fin_slug, "finish").await;
    let (status, body) = transition(&db, &token, &fin_slug, "cancel").await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "cancelling a finished → 409: {body}"
    );

    db.cleanup().await;
}

// ---------------------------------------------------------------- visibility + authz

#[tokio::test]
async fn contest_visibility_and_manager_authz() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _user_id, _handle) = register_user(&db).await;
    let (stranger_token, _stranger_id, _stranger_handle) = register_user(&db).await;
    let (admin_token, _admin_id) = register_admin(&db).await;

    // A public contest (published — so the listing order is meaningful) +
    // a private contest (draft) for the creator.
    let (status, body) = create_contest(&db, &token, 1, 5, json!({ "slug": "p31-pub-vis" })).await;
    assert_eq!(status, StatusCode::CREATED);
    let pub_slug = slug_of(&body);
    transition(&db, &token, &pub_slug, "publish").await;
    let (status, body) = create_contest(
        &db,
        &token,
        1,
        5,
        json!({ "slug": "p31-priv-vis", "visibility": "private" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let priv_slug = slug_of(&body);

    // ---- the LISTING: public for everyone; own + admin see all ----
    let (status, body) = request(app(&db), Method::GET, "/api/contests", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let anonymous_slugs = listing_slugs(&body);
    assert!(
        anonymous_slugs.contains(&"p31-pub-vis".to_string()),
        "anonymous sees the public contest: {body}"
    );
    assert!(
        !anonymous_slugs.contains(&"p31-priv-vis".to_string()),
        "anonymous must NOT see the private contest: {body}"
    );
    for row in body.as_array().unwrap() {
        assert_summary_keys(row);
    }
    assert_no_hidden_data(&body);

    // The creator sees their private contest.
    let (status, body) = request(app(&db), Method::GET, "/api/contests", None, Some(&token)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        listing_slugs(&body).contains(&"p31-priv-vis".to_string()),
        "the creator sees their own"
    );

    // A stranger does NOT see the private contest.
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/contests",
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !listing_slugs(&body).contains(&"p31-priv-vis".to_string()),
        "a stranger must not see the private contest: {body}"
    );

    // An admin sees all.
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/contests",
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let admin_slugs = listing_slugs(&body);
    assert!(
        admin_slugs.contains(&"p31-priv-vis".to_string()),
        "an admin sees every contest: {body}"
    );

    // Published contests list FIRST (live/upcoming in chronological order,
    // then the rest by window start).
    let rows = body.as_array().unwrap();
    let first_non_published = rows
        .iter()
        .position(|c| c["status"] != "published")
        .unwrap_or(rows.len());
    for row in &rows[..first_non_published] {
        assert_eq!(
            row["status"], "published",
            "published contests lead the listing"
        );
    }
    assert!(
        first_non_published >= 1,
        "the listing must actually contain the published contest: {body}"
    );

    // ---- the DETAIL: private → creator/admin; 404 for others ----
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/contests/{priv_slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "anonymous private detail → 404"
    );
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/contests/{priv_slug}"),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "stranger private detail → 404 (existence hidden)"
    );
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/contests/{priv_slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "creator private detail → 200");
    assert_eq!(body["is_manager"], true);
    assert_detail_keys(&body);
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/contests/{priv_slug}"),
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "admin private detail → 200");
    assert_eq!(body["is_manager"], true);
    // The public detail is visible to everyone (anonymous included).
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/contests/{pub_slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["is_manager"], false, "anonymous is not a manager");
    assert!(
        body["you"].is_null(),
        "anonymous has no participation state"
    );
    // A missing contest → 404 (the uniform shape).
    let (status, _) = request(
        app(&db),
        Method::GET,
        "/api/contests/p31-does-not-exist",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // ---- the MUTATION authz: non-managers → 403 public / 404 private ----
    // Public contest, stranger → 403 (existence is public).
    let (status, _) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/contests/{pub_slug}"),
        Some(json!({ "title": "hijack" })),
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "stranger PATCH public → 403");
    let (status, _) = add_problem(&db, &stranger_token, &pub_slug, Uuid::new_v4()).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "stranger add-problem public → 403"
    );
    let (status, _) = transition(&db, &stranger_token, &pub_slug, "cancel").await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "stranger cancel public → 403"
    );
    // Private contest, stranger → 404 (existence hidden).
    let (status, _) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/contests/{priv_slug}"),
        Some(json!({ "title": "hijack" })),
        Some(&stranger_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "stranger PATCH private → 404"
    );
    let (status, _) = transition(&db, &stranger_token, &priv_slug, "publish").await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "stranger publish private → 404"
    );
    let (status, _) = transition(&db, &stranger_token, &priv_slug, "cancel").await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "stranger cancel private → 404"
    );
    let (status, _) = add_problem(&db, &stranger_token, &priv_slug, Uuid::new_v4()).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "stranger add-problem private → 404"
    );

    // An admin CAN manage any contest (the documented management tier) —
    // including a PRIVATE contest they did not create.
    let (status, body) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/contests/{priv_slug}"),
        Some(json!({ "title": "Admin-renamed" })),
        Some(&admin_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "admin manages a stranger's private contest: {body}"
    );
    assert_eq!(body["title"], "Admin-renamed");
    assert_eq!(body["is_manager"], true);

    db.cleanup().await;
}

// ---------------------------------------------------------------- problem management

#[tokio::test]
async fn contest_problem_management_rules() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, user_id, _handle) = register_user(&db).await;
    let (id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;
    let (id_b, slug_b) = seed_statement(&db, user_id, "published", false).await;
    let (id_draft, _slug_draft) = seed_statement(&db, user_id, "draft", false).await;
    let (id_closed, _slug_closed) = seed_statement(&db, user_id, "published", true).await;

    let (status, body) = create_contest(&db, &token, 1, 5, json!({ "slug": "p31-probs" })).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = slug_of(&body);

    // ---- add while draft ----
    let (status, body) = add_problem(&db, &token, &slug, id_a).await;
    assert_eq!(status, StatusCode::CREATED, "add problem failed: {body}");
    assert_eq!(body["problem_count"], 1);
    assert_eq!(body["problems"].as_array().unwrap().len(), 1);
    assert_eq!(
        body["problems"][0]["position"], 0,
        "the first problem appends at 0"
    );
    assert_eq!(body["problems"][0]["statement_id"], id_a.to_string());
    assert_no_hidden_data(&body);

    // Append semantics: the second lands at position 1.
    let (status, body) = add_problem(&db, &token, &slug, id_b).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["problem_count"], 2);
    assert_eq!(body["problems"][1]["position"], 1);

    // A duplicate → 409 (even with an explicit position — the duplicate
    // check precedes anything else).
    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/contests/{slug}/problems"),
        Some(json!({ "statement_id": id_a, "position": 10 })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "duplicate → 409: {body}");

    // A draft statement → 404 (the collections' rule — invisible items).
    let (status, body) = add_problem(&db, &token, &slug, id_draft).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "draft statement → 404: {body}"
    );
    // A closed statement → 404.
    let (status, body) = add_problem(&db, &token, &slug, id_closed).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "closed statement → 404: {body}"
    );
    // A missing statement → 404.
    let (status, _) = add_problem(&db, &token, &slug, Uuid::new_v4()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "missing statement → 404");
    // A negative position → 400.
    let (status, _) = request(
        app(&db),
        Method::POST,
        &format!("/api/contests/{slug}/problems"),
        Some(json!({ "statement_id": Uuid::new_v4(), "position": -1 })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "negative position → 400");

    // The problems list is ordered (position ASC) and carries the PUBLIC
    // statement summary.
    let (_status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/contests/{slug}"),
        None,
        Some(&token),
    )
    .await;
    let problems = body["problems"].as_array().unwrap();
    assert_eq!(problems.len(), 2);
    assert_eq!(problems[0]["statement"]["slug"], slug_a);
    assert_eq!(problems[1]["statement"]["slug"], slug_b);
    assert_eq!(problems[0]["statement"]["status"], "published");
    assert_eq!(problems[0]["statement"]["hidden_subtask_count"], 0);

    // ---- remove while draft ----
    let (status, _) = request(
        app(&db),
        Method::DELETE,
        &format!("/api/contests/{slug}/problems/{id_a}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "remove problem failed");
    let (_status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/contests/{slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(body["problem_count"], 1);
    assert_eq!(body["problems"][0]["statement"]["slug"], slug_b);
    // Removing again → 404.
    let (status, _) = request(
        app(&db),
        Method::DELETE,
        &format!("/api/contests/{slug}/problems/{id_a}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "removing a missing problem → 404"
    );

    // ---- published: the problem set is LOCKED ----
    transition(&db, &token, &slug, "publish").await;
    let (status, body) = add_problem(&db, &token, &slug, Uuid::new_v4()).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "adding to a published contest → 409: {body}"
    );
    let (status, body) = request(
        app(&db),
        Method::DELETE,
        &format!("/api/contests/{slug}/problems/{id_b}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "removing from a published contest → 409: {body}"
    );

    db.cleanup().await;
}

// ---------------------------------------------------------------- participation tagging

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
    let (token, user_id, _handle) = register_user(&db).await;
    let (stranger_token, _stranger_id, _stranger_handle) = register_user(&db).await;
    let (id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;
    let (_id_b, slug_b) = seed_statement(&db, user_id, "published", false).await;

    // The live public contest over A only.
    let live_slug = make_live_contest(&db, &token, &[id_a]).await;
    let live_id = contest_id_of(&db, &token, &live_slug).await;
    let (_status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/contests/{live_slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(body["window_state"], "open");

    // A private live contest over A (the creator's).
    let (status, body) =
        create_contest(&db, &token, -1, 2, json!({ "visibility": "private" })).await;
    assert_eq!(status, StatusCode::CREATED);
    let priv_slug = slug_of(&body);
    add_problem(&db, &token, &priv_slug, id_a).await;
    transition(&db, &token, &priv_slug, "publish").await;
    let priv_id = contest_id_of(&db, &token, &priv_slug).await;

    // A draft contest over A.
    let (status, body) = create_contest(&db, &token, -1, 2, json!({})).await;
    assert_eq!(status, StatusCode::CREATED);
    let draft_slug = slug_of(&body);
    add_problem(&db, &token, &draft_slug, id_a).await;
    let draft_id = id_of(&body);

    // A FINISHED live contest over A.
    let fin_slug = make_live_contest(&db, &token, &[id_a]).await;
    transition(&db, &token, &fin_slug, "finish").await;
    let fin_id = contest_id_of(&db, &token, &fin_slug).await;

    // A PUBLISHED contest whose window has ended (the pre-auto-finish
    // state — SQL-driven: the API locks published windows, but the
    // lifecycle's own passage of time produces exactly this row).
    let (status, body) = create_contest(&db, &token, -1, 2, json!({})).await;
    assert_eq!(status, StatusCode::CREATED);
    let ended_slug = slug_of(&body);
    add_problem(&db, &token, &ended_slug, id_a).await;
    transition(&db, &token, &ended_slug, "publish").await;
    sqlx::query(
        "UPDATE contests SET starts_at = now() - interval '3 hours', \
                            ends_at = now() - interval '1 hour' \
          WHERE slug = $1",
    )
    .bind(&ended_slug)
    .execute(&db.pool)
    .await
    .unwrap();
    let ended_id = contest_id_of(&db, &token, &ended_slug).await;

    // A published contest whose window has NOT opened yet.
    let (status, body) = create_contest(&db, &token, 2, 5, json!({})).await;
    assert_eq!(status, StatusCode::CREATED);
    let future_slug = slug_of(&body);
    add_problem(&db, &token, &future_slug, id_a).await;
    transition(&db, &token, &future_slug, "publish").await;
    let future_id = contest_id_of(&db, &token, &future_slug).await;

    let submissions_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM submissions")
        .fetch_one(&db.pool)
        .await
        .unwrap();

    // ---- the VALID live tag: 201 ----
    let (status, _) =
        submit_with_tags(app(&db), &slug_a, &token, None, Some(&live_id.to_string())).await;
    assert_eq!(status, StatusCode::CREATED, "the valid tag must submit");

    // ---- a missing contest → 404 ----
    let (status, _) = submit_with_tags(
        app(&db),
        &slug_a,
        &token,
        None,
        Some(&Uuid::new_v4().to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "missing contest → 404");

    // ---- a private contest, stranger → 404 (existence hidden) ----
    let (status, _) = submit_with_tags(
        app(&db),
        &slug_a,
        &stranger_token,
        None,
        Some(&priv_id.to_string()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "stranger private contest → 404"
    );
    // ...but the CREATOR can tag their own private contest.
    let (status, _) =
        submit_with_tags(app(&db), &slug_a, &token, None, Some(&priv_id.to_string())).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "the creator tags their private contest"
    );

    // ---- a malformed id → 400 ----
    let (status, _) = submit_with_tags(app(&db), &slug_a, &token, None, Some("not-a-uuid")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "malformed id → 400");

    // ---- the contest does not include the statement → 400 ----
    let (status, body) =
        submit_with_tags(app(&db), &slug_b, &token, None, Some(&live_id.to_string())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "not-in-contest → 400");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("does not include"),
        "the 400 must explain: {body}"
    );

    // ---- a DRAFT contest → 409 (the lifecycle state) ----
    let (status, _) =
        submit_with_tags(app(&db), &slug_a, &token, None, Some(&draft_id.to_string())).await;
    assert_eq!(status, StatusCode::CONFLICT, "draft contest → 409");

    // ---- a FINISHED contest → 409 ----
    let (status, _) =
        submit_with_tags(app(&db), &slug_a, &token, None, Some(&fin_id.to_string())).await;
    assert_eq!(status, StatusCode::CONFLICT, "finished contest → 409");

    // ---- a published contest OUTSIDE the window → 409 (both sides) ----
    let (status, _) =
        submit_with_tags(app(&db), &slug_a, &token, None, Some(&ended_id.to_string())).await;
    assert_eq!(status, StatusCode::CONFLICT, "ended window → 409");
    let (status, _) = submit_with_tags(
        app(&db),
        &slug_a,
        &token,
        None,
        Some(&future_id.to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "not-yet-open window → 409");

    // ---- an empty-string tag → untagged (201; the Phase 30 shape) ----
    let (status, _) = submit_with_tags(app(&db), &slug_a, &token, None, Some("")).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "an empty tag is untagged, not an error"
    );

    // ---- every rejected submit created NO submission row (the validation
    // runs before the rate limit + the INSERT — the Phase 10 ordering).
    // Accepted: the live tag, the creator's private tag, the empty tag = 3.
    let submissions_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM submissions")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(
        submissions_after - submissions_before,
        3,
        "exactly the three accepted submits create rows"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn submission_tagging_round_trip_and_both_tags() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    if std::env::var("REDIS_URL").unwrap_or_default().is_empty() {
        eprintln!("skipping: REDIS_URL is not set (the submit path enqueues)");
        return;
    }
    let (token, user_id, _handle) = register_user(&db).await;
    let (id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;

    let live_slug = make_live_contest(&db, &token, &[id_a]).await;
    let live_id = contest_id_of(&db, &token, &live_slug).await;

    let scores_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM scores")
        .fetch_one(&db.pool)
        .await
        .unwrap();

    // ---- the tagged submission: the row carries contest_id ----
    let (status, body) =
        submit_with_tags(app(&db), &slug_a, &token, None, Some(&live_id.to_string())).await;
    assert_eq!(status, StatusCode::CREATED, "tagged submit failed: {body}");
    let submission_id: Uuid = body["id"].as_str().unwrap().parse().unwrap();
    let tagged: Option<Uuid> =
        sqlx::query_scalar("SELECT contest_id FROM submissions WHERE id = $1")
            .bind(submission_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(
        tagged,
        Some(live_id),
        "the submission row carries the contest tag"
    );

    // ---- `scores` NEVER touched (the Phase 29/30 handoff — contests tag
    // SUBMISSIONS, not the all-time best/latest cache) ----
    let scores_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM scores")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(
        scores_before, scores_after,
        "the submit path must never write scores"
    );

    // ---- untagged submissions unaffected ----
    let (status, body) = submit_with_tags(app(&db), &slug_a, &token, None, None).await;
    assert_eq!(status, StatusCode::CREATED);
    let untagged_id: Uuid = body["id"].as_str().unwrap().parse().unwrap();
    let untagged: Option<Uuid> =
        sqlx::query_scalar("SELECT contest_id FROM submissions WHERE id = $1")
            .bind(untagged_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(untagged, None, "an untagged submission stays untagged");

    // ---- BOTH tags: a practice session AND a contest (the documented
    // decision — the columns are independent, the consumers are
    // independent) ----
    let (status, body) = request(
        app(&db),
        Method::POST,
        "/api/practice/sessions",
        Some(json!({ "time_budget_minutes": 30, "statement_slugs": [slug_a] })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "session start failed: {body}");
    let session_id = body["id"].as_str().unwrap().to_string();
    let (status, body) = submit_with_tags(
        app(&db),
        &slug_a,
        &token,
        Some(&session_id),
        Some(&live_id.to_string()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "the both-tags submit failed: {body}"
    );
    let both_id: Uuid = body["id"].as_str().unwrap().parse().unwrap();
    let (session_tag, contest_tag): (Option<Uuid>, Option<Uuid>) =
        sqlx::query_as("SELECT practice_session_id, contest_id FROM submissions WHERE id = $1")
            .bind(both_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(session_tag.unwrap().to_string(), session_id);
    assert_eq!(contest_tag, Some(live_id), "both tags ride the submission");

    // ---- the detail's participation state reflects the tags ----
    let (_status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/contests/{live_slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(
        body["you"]["submission_count"], 2,
        "the caller's tagged submissions (the tagged + the both-tags ones)"
    );
    // Anonymous: you = null.
    let (_status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/contests/{live_slug}"),
        None,
        None,
    )
    .await;
    assert!(body["you"].is_null());

    db.cleanup().await;
}

// ---------------------------------------------------------------- statement-scoped surface

#[tokio::test]
async fn statement_contests_live_surface() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, user_id, _handle) = register_user(&db).await;
    let (id_a, slug_a) = seed_statement(&db, user_id, "published", false).await;
    let (_id_draft, slug_draft) = seed_statement(&db, user_id, "draft", false).await;

    // A live public contest over A.
    let live_slug = make_live_contest(&db, &token, &[id_a]).await;
    // A live PRIVATE contest over A (the creator's).
    let (status, body) =
        create_contest(&db, &token, -1, 2, json!({ "visibility": "private" })).await;
    assert_eq!(status, StatusCode::CREATED);
    let priv_slug = slug_of(&body);
    add_problem(&db, &token, &priv_slug, id_a).await;
    transition(&db, &token, &priv_slug, "publish").await;
    // A DRAFT contest over A (not live — excluded).
    let (status, body) = create_contest(&db, &token, -1, 2, json!({})).await;
    assert_eq!(status, StatusCode::CREATED);
    let draft_slug = slug_of(&body);
    add_problem(&db, &token, &draft_slug, id_a).await;
    // A live contest NOT over A (excluded by inclusion).
    let other_live = make_live_contest(&db, &token, &[]).await;

    // ---- anonymous: only the public live contest ----
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug_a}/contests"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let slugs = listing_slugs(&body);
    assert!(
        slugs.contains(&live_slug),
        "the live public contest lists: {body}"
    );
    assert!(
        !slugs.contains(&priv_slug),
        "the private contest must not leak"
    );
    assert!(!slugs.contains(&draft_slug), "a draft is not live");
    assert!(!slugs.contains(&other_live), "inclusion filters");
    for row in body.as_array().unwrap() {
        assert!(row["id"].as_str().is_some(), "the ref carries the tag id");
        assert!(row["title"].as_str().is_some());
        assert!(row["starts_at"].as_str().is_some());
        assert!(row["ends_at"].as_str().is_some());
    }

    // ---- the creator: own private contest too ----
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug_a}/contests"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        listing_slugs(&body).contains(&priv_slug),
        "the creator sees their own private live contest"
    );

    // ---- a stranger: the private contest stays hidden ----
    let (stranger_token, _stranger_id, _stranger_handle) = register_user(&db).await;
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug_a}/contests"),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !listing_slugs(&body).contains(&priv_slug),
        "a stranger must not see the private contest"
    );

    // ---- a draft statement → 404 (the uniform rule) ----
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug_draft}/contests"),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a draft statement has no contest surface"
    );
    // A missing statement → 404.
    let (status, _) = request(
        app(&db),
        Method::GET,
        "/api/statements/p31-nope/contests",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // ---- cancelling the live contest drops it from the surface ----
    transition(&db, &token, &live_slug, "cancel").await;
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug_a}/contests"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !listing_slugs(&body).contains(&live_slug),
        "a cancelled contest is not live"
    );

    db.cleanup().await;
}

// ---------------------------------------------------------------- reviewer pin:
// the partial-window merge validation (review round 1 — the create path pins
// the inverted-window 400 and the published path pins the window LOCK, but
// the DRAFT partial-window merge — one side of the pair untouched — had no
// pin: `update_contest` validates the MERGED pair, and a rejected merge must
// write nothing.)

#[tokio::test]
async fn contest_partial_window_patch_merges_and_validates() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _user_id, _handle) = register_user(&db).await;

    // A draft with the window [+2h, +6h].
    let (status, body) = create_contest(&db, &token, 2, 6, json!({ "slug": "p31-merge" })).await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let slug = slug_of(&body);
    let created_starts = body["starts_at"].as_str().unwrap().to_string();
    let created_ends = body["ends_at"].as_str().unwrap().to_string();

    // A PARTIAL window touch whose MERGED pair is inverted (starts_at moves
    // to +10h while ends_at keeps +6h) → 400: the merged window is
    // validated as a PAIR, not per field.
    let (status, body) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/contests/{slug}"),
        Some(json!({ "starts_at": offset_rfc3339(10) })),
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the merged window must be validated as a pair: {body}"
    );
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("ends_at must be after starts_at"),
        "the 400 must explain: {body}"
    );

    // The rejected PATCH wrote NOTHING (the window is unchanged).
    let (_status, body) = request(
        app(&db),
        Method::GET,
        &format!("/api/contests/{slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(
        body["starts_at"].as_str().unwrap(),
        created_starts,
        "the rejected merge must not write starts_at"
    );
    assert_eq!(
        body["ends_at"].as_str().unwrap(),
        created_ends,
        "the rejected merge must not write ends_at"
    );

    // A partial touch with a VALID merged pair (ends_at to +20h against the
    // untouched starts_at +2h) → 200; the untouched side keeps its value.
    let (status, body) = request(
        app(&db),
        Method::PATCH,
        &format!("/api/contests/{slug}"),
        Some(json!({ "ends_at": offset_rfc3339(20) })),
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a valid partial window edit must apply: {body}"
    );
    assert_eq!(
        body["starts_at"].as_str().unwrap(),
        created_starts,
        "the untouched starts_at keeps its value"
    );
    assert_ne!(
        body["ends_at"].as_str().unwrap(),
        created_ends,
        "the touched ends_at moved"
    );

    // The merged pair is still ordered (the migration's CHECK backstop
    // agrees with the API-side 400).
    let starts: chrono::DateTime<chrono::Utc> =
        chrono::DateTime::parse_from_rfc3339(body["starts_at"].as_str().unwrap())
            .unwrap()
            .with_timezone(&chrono::Utc);
    let ends: chrono::DateTime<chrono::Utc> =
        chrono::DateTime::parse_from_rfc3339(body["ends_at"].as_str().unwrap())
            .unwrap()
            .with_timezone(&chrono::Utc);
    assert!(ends > starts, "the merged window must stay ordered");

    db.cleanup().await;
}
