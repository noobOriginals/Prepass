//! Phase 28 REVIEWER pins (kept in-tree, the Phase 26/27 reviewer-pin pattern).
//!
//! Coverage gap found during the Phase 28 review:
//!
//!   * `unicode_case_variant_tags_never_500` — `normalize_tag_names`
//!     dedups with `eq_ignore_ascii_case` (ASCII-only folding), but tag
//!     resolution matches on the DB's `lower(name)` — which in a UTF-8
//!     locale (the deployment's: en_US.utf8) folds NON-ASCII case too
//!     (`lower('Ä') = lower('ä')`). A single request carrying two names
//!     that ASCII-folding keeps distinct but `lower()` collapses
//!     (e.g. ["Ä", "ä"]) therefore resolves BOTH names to the SAME tag
//!     id, and `set_statement_tags`'s plain INSERTs hit the
//!     UNIQUE (statement_id, tag_id) constraint → **500** — violating the
//!     module's documented "the UNIQUE constraint is the invariant, never
//!     a 500" stance (the Phase 26 favourites pattern) and the
//!     race-handling promise ("never 500s").
//!
//!     The pins below assert the DOCUMENTED behaviour instead: the two
//!     variants collapse to ONE tag (the first casing wins — the canonical
//!     name), the request succeeds, and the statement/page/filter surfaces
//!     stay consistent. The pre-existing-tag variant (a lone case-variant
//!     reusing an existing non-ASCII tag) is pinned too, so the fix must
//!     not regress the intended cross-casing reuse.
//!
//!     NOTE: these pins are RED until the fix lands — the expected fix is
//!     either a resolved-id dedup in `resolve_tag_ids`/`set_statement_tags`
//!     or `ON CONFLICT (statement_id, tag_id) DO NOTHING` on the link
//!     insert (both keep the documented collapse semantics; the authoring
//!     create/update AND the curator approve override share the helpers,
//!     so one fix covers every caller).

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
        redis_queue: "prepass:judge:test-phase28-review".to_string(),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-phase28-review-test-{}", Uuid::new_v4()))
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

async fn register_user(db: &TestDb) -> String {
    let handle = format!("user{}", &Uuid::new_v4().simple().to_string()[..12]);
    let (status, body) = request(
        app(db),
        Method::POST,
        "/api/auth/register",
        Some(json!({
            "email": format!("user-{}@example.com", Uuid::new_v4()),
            "password": "password123",
            "handle": handle
        })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "register failed: {body}");
    body["token"].as_str().unwrap().to_string()
}

fn statement_body(extra: Value) -> Value {
    let mut body = json!({
        "title": format!(
            "Unicode tags-{}",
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
    });
    if let (Some(map), Value::Object(extra)) = (body.as_object_mut(), extra) {
        for (k, v) in extra {
            map.insert(k, v);
        }
    }
    body
}

/// The statement's stored tag NAMES (ordered by name — the DTO order).
async fn stored_tag_names(db: &TestDb, slug: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT t.name FROM statement_tags st JOIN tags t ON t.id = st.tag_id \
         JOIN statements s ON s.id = st.statement_id WHERE s.slug = $1 ORDER BY t.name",
    )
    .bind(slug)
    .fetch_all(&db.pool)
    .await
    .unwrap()
}

/// The two Unicode case variants that ASCII-folding keeps distinct but the
/// DB's `lower()` collapses (verified on the deployment's en_US.utf8
/// collation: `lower('Ä') = lower('ä')`).
#[tokio::test]
async fn unicode_case_variant_tags_never_500() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let token = register_user(&db).await;

    // ---- CREATE: ["Ä", "ä"] in ONE request. Both names resolve to the
    // SAME tag id (the DB's lower() folds the variants; the API's
    // ASCII-only dedup keeps them) — the link set must collapse to ONE
    // tag, never a UNIQUE-violation 500 (the documented invariant).
    let (status, body) = request(
        app(&db),
        Method::POST,
        "/api/statements",
        Some(statement_body(json!({ "tags": ["Ä", "ä"] }))),
        Some(&token),
    )
    .await;
    assert_ne!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "Unicode case variants must never 500 (the lower(name) collapse): {body}"
    );
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let tags = body["tags"].as_array().unwrap();
    assert_eq!(
        tags.len(),
        1,
        "the two variants must collapse to ONE tag (first casing wins): {body}"
    );
    assert_eq!(
        tags[0]["name"], "Ä",
        "the first casing is canonical: {body}"
    );
    let slug = body["slug"].as_str().unwrap().to_string();
    assert_eq!(stored_tag_names(&db, &slug).await, vec!["Ä"]);

    // Exactly ONE tag row exists (no case-variant twin).
    let tag_rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM tags WHERE lower(name) = lower('Ä')")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(
        tag_rows, 1,
        "the variants must not create twin rows: {body}"
    );

    // ---- PUT (the full-replacement path shares the helpers): the same
    // pair must succeed again.
    let mut edited = statement_body(json!({ "tags": ["ä", "Ä"] }));
    edited["title"] = body["title"].clone();
    let (status, body) = request(
        app(&db),
        Method::PUT,
        &format!("/api/author/statements/{slug}"),
        Some(edited),
        Some(&token),
    )
    .await;
    assert_ne!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "the PUT path must never 500 either: {body}"
    );
    assert_eq!(status, StatusCode::OK, "update failed: {body}");
    assert_eq!(
        body["tags"].as_array().unwrap().len(),
        1,
        "the PUT collapses the pair too: {body}"
    );

    db.cleanup().await;
}

/// The intended cross-casing REUSE must keep working: a lone case-variant
/// of an EXISTING non-ASCII tag reuses it (no twin row, canonical name
/// returned) — the fix for the pair-collapse must not regress this.
#[tokio::test]
async fn unicode_case_variant_reuses_an_existing_tag() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let token_a = register_user(&db).await;
    let token_b = register_user(&db).await;

    // Statement A creates the lowercase variant...
    let (status, body) = request(
        app(&db),
        Method::POST,
        "/api/statements",
        Some(statement_body(json!({ "tags": ["ä"] }))),
        Some(&token_a),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create A failed: {body}");

    // ...statement B requests the UPPERCASE variant — it must REUSE the
    // canonical tag (the DB's lower() match), never create a twin.
    let (status, body) = request(
        app(&db),
        Method::POST,
        "/api/statements",
        Some(statement_body(json!({ "tags": ["Ä"] }))),
        Some(&token_b),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create B failed: {body}");
    let tags = body["tags"].as_array().unwrap();
    assert_eq!(tags.len(), 1, "reuse, not create: {body}");
    assert_eq!(
        tags[0]["name"], "ä",
        "the canonical (first creation's) casing is stored: {body}"
    );

    let tag_rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM tags WHERE lower(name) = lower('Ä')")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(tag_rows, 1, "no twin row may exist: {body}");

    db.cleanup().await;
}
