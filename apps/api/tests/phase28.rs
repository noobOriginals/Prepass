//! Phase 28 integration tests: tags & difficulty ratings.
//!
//! Covers the acceptance bar — tagging (assign/create with
//! case-insensitive dedup, the cap, missing tags created; the DTOs carry
//! tags; the curator's tag-override on approval), difficulty (author-set
//! 1..=5 or null, 400 out-of-range, the DTOs carry it), the browse
//! filters (`?tag=` by slug + `?difficulty=` + the difficulty sort — all
//! combining with the existing filters), the tag endpoints (list + the
//! single tag + the documented NO-delete stance), and the schema-level
//! cascade stances (a deleted statement's links vanish; the tags survive).
//!
//! The curation approve tests seed the auto-check outcome with direct SQL
//! (the worker's job is covered by the worker's own tests) — the same
//! stance as curation_v2.rs.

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
    // No queue involved in any Phase 28 endpoint — an empty redis_url keeps
    // the config valid; nothing enqueues.
    let config = Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: TEST_SECRET.to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        redis_url: String::new(),
        redis_queue: "prepass:judge:test-phase28".to_string(),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-phase28-test-{}", Uuid::new_v4()))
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

/// Register a fresh user and return (token, handle, id).
async fn register_user(db: &TestDb) -> (String, String, Uuid) {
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
    (body["token"].as_str().unwrap().to_string(), handle, id)
}

/// Register a user and promote them to curator (direct SQL — the role
/// machinery itself is covered by the auth tests).
async fn register_curator(db: &TestDb) -> (String, String) {
    let (token, handle, _) = register_user(db).await;
    sqlx::query("UPDATE users SET role = 'curator' WHERE handle = $1")
        .bind(&handle)
        .execute(&db.pool)
        .await
        .unwrap();
    (token, handle)
}

/// A minimal valid stdin-mode statement body with one example + one hidden
/// subtask (the Phase 3 shape). `extra` merges into the top level (tags /
/// difficulty ride it).
fn statement_body(extra: Value) -> Value {
    let mut body = json!({
        "title": format!(
            "Sum two numbers-{}",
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

/// Insert a pending curation request directly (bypassing the queue, which
/// is the worker's job) with the auto-check outcome seeded — the
/// curation_v2.rs stance.
async fn insert_pending_request(db: &TestDb, statement_id: Uuid, submitter_id: Uuid) -> Uuid {
    sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO curation_requests (statement_id, submitter_id, decision, reference_solution_passed) \
         VALUES ($1, $2, 'pending', TRUE) RETURNING id",
    )
    .bind(statement_id)
    .bind(submitter_id)
    .fetch_one(&db.pool)
    .await
    .unwrap()
}

/// Flip the statement's curation_status to pending (the submit endpoint's
/// effect — the direct-SQL seed mirrors it).
async fn set_pending(db: &TestDb, statement_id: Uuid) {
    sqlx::query("UPDATE statements SET curation_status = 'pending' WHERE id = $1")
        .bind(statement_id)
        .execute(&db.pool)
        .await
        .unwrap();
}

/// The statement's tag slugs as stored (ordered by name — the DTO order).
async fn stored_tag_slugs(db: &TestDb, slug: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT t.slug FROM statement_tags st JOIN tags t ON t.id = st.tag_id \
         JOIN statements s ON s.id = st.statement_id WHERE s.slug = $1 ORDER BY t.name",
    )
    .bind(slug)
    .fetch_all(&db.pool)
    .await
    .unwrap()
}

// ------------------------------------------------------------------ tagging

#[tokio::test]
async fn create_assigns_and_creates_tags() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;

    let (status, body) = create_statement(
        &db,
        &token,
        statement_body(json!({ "tags": ["Algorithms", "Dynamic Programming"] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");

    // The author DTO carries the tags — name + slug (public metadata),
    // slugs auto-generated from the names.
    let tags = body["tags"].as_array().unwrap();
    assert_eq!(tags.len(), 2, "both tags ride the create DTO: {body}");
    let names: Vec<&str> = tags.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["Algorithms", "Dynamic Programming"]);
    let slugs: Vec<&str> = tags.iter().map(|t| t["slug"].as_str().unwrap()).collect();
    assert_eq!(slugs, vec!["algorithms", "dynamic-programming"]);

    // The tags were CREATED — the list endpoint knows them, each with the
    // statement's count (the statement is still a draft: the count follows
    // the browse visibility rule — published + open — so it is 0 here).
    let (status, tags_body) = request(app(&db), Method::GET, "/api/tags", None, None).await;
    assert_eq!(status, StatusCode::OK, "tag list failed: {tags_body}");
    let listed = tags_body.as_array().unwrap();
    assert_eq!(listed.len(), 2, "both created tags are listed: {tags_body}");
    assert_eq!(listed[0]["name"], "Algorithms");
    assert_eq!(listed[0]["slug"], "algorithms");
    assert_eq!(
        listed[0]["statement_count"], 0,
        "the count follows the browse visibility rule (drafts never surface)"
    );

    // Publishing lifts the count AND the public detail DTO carries the
    // tags (name + slug — public metadata).
    let slug = body["slug"].as_str().unwrap().to_string();
    let (status, _) = publish_statement(&db, &token, &slug).await;
    assert_eq!(status, StatusCode::OK, "publish failed");
    let (status, detail) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "detail failed: {detail}");
    let detail_tags = detail["tags"].as_array().unwrap();
    assert_eq!(
        detail_tags.len(),
        2,
        "the public detail carries the tags: {detail}"
    );
    assert_eq!(detail_tags[0]["name"], "Algorithms");
    assert_eq!(detail_tags[0]["slug"], "algorithms");
    let (status, tags_body) = request(app(&db), Method::GET, "/api/tags", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let algo_count = tags_body
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["slug"] == "algorithms")
        .unwrap()["statement_count"]
        .as_i64()
        .unwrap();
    assert_eq!(algo_count, 1, "the published statement now counts");

    db.cleanup().await;
}

#[tokio::test]
async fn tag_creation_is_case_insensitive() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token_a, _, _) = register_user(&db).await;
    let (token_b, _, _) = register_user(&db).await;

    // Statement A creates the tag with one casing...
    let (status, body) = create_statement(
        &db,
        &token_a,
        statement_body(json!({ "tags": ["Algorithms"] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create A failed: {body}");
    let slug_a = body["slug"].as_str().unwrap().to_string();
    assert_eq!(body["tags"][0]["name"], "Algorithms");

    // ...statement B requests a CASE-VARIANT — it must REUSE the canonical
    // tag (no second row, no case-variant name).
    let (status, body) = create_statement(
        &db,
        &token_b,
        statement_body(json!({ "tags": ["algorithms"] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create B failed: {body}");
    assert_eq!(
        body["tags"][0]["name"], "Algorithms",
        "the canonical name (first creation's casing) is stored + returned"
    );
    assert_eq!(body["tags"][0]["slug"], "algorithms");

    // Exactly ONE tag row exists, carrying both statements.
    let (status, tags_body) = request(app(&db), Method::GET, "/api/tags", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let listed = tags_body.as_array().unwrap();
    assert_eq!(listed.len(), 1, "case-variant dedup: {tags_body}");
    assert_eq!(listed[0]["name"], "Algorithms");

    // Both statements carry the same tag (stored-link proof).
    assert_eq!(stored_tag_slugs(&db, &slug_a).await, vec!["algorithms"]);

    db.cleanup().await;
}

#[tokio::test]
async fn tag_names_are_trimmed_and_deduped() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;

    // Whitespace is trimmed; case-variants collapse (the first casing
    // wins); exact duplicates collapse.
    let (status, body) = create_statement(
        &db,
        &token,
        statement_body(json!({ "tags": ["  dp  ", "DP", "dp", "graphs"] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let tags = body["tags"].as_array().unwrap();
    assert_eq!(tags.len(), 2, "dedup collapsed the set: {body}");
    assert_eq!(tags[0]["name"], "dp", "the first casing wins");
    assert_eq!(tags[1]["name"], "graphs");

    db.cleanup().await;
}

#[tokio::test]
async fn create_rejects_over_cap_and_malformed_tags() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;

    // The per-statement cap: 11 distinct tags → 400 (the documented ≤10).
    let eleven: Vec<String> = (0..11).map(|i| format!("tag-{i}")).collect();
    let (status, body) =
        create_statement(&db, &token, statement_body(json!({ "tags": eleven }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "11 tags must 400: {body}");

    // Ten distinct tags are fine (the cap boundary).
    let ten: Vec<String> = (0..10).map(|i| format!("ok-{i}")).collect();
    let (status, body) =
        create_statement(&db, &token, statement_body(json!({ "tags": ten }))).await;
    assert_eq!(status, StatusCode::CREATED, "10 tags must pass: {body}");
    assert_eq!(body["tags"].as_array().unwrap().len(), 10);

    // An empty name → 400.
    let (status, body) = create_statement(
        &db,
        &token,
        statement_body(json!({ "tags": ["fine", "   "] })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "empty tag names must 400: {body}"
    );

    // An over-cap name (51 chars) → 400 (the documented ≤50).
    let (status, body) = create_statement(
        &db,
        &token,
        statement_body(json!({ "tags": ["x".repeat(51)] })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "51-char tag names must 400: {body}"
    );

    // A 50-char name passes (the cap boundary).
    let (status, body) = create_statement(
        &db,
        &token,
        statement_body(json!({ "tags": ["x".repeat(50)] })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "50-char tag names must pass: {body}"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn update_replaces_and_clears_tags() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;

    let (status, body) = create_statement(
        &db,
        &token,
        statement_body(json!({ "tags": ["alpha", "beta"] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let slug = body["slug"].as_str().unwrap().to_string();

    // The PUT is a FULL REPLACEMENT (the generator_source stance): a new
    // set replaces the old one — "alpha" is gone, "gamma" is created.
    let mut edited = statement_body(json!({ "tags": ["gamma"] }));
    edited["title"] = body["title"].clone();
    let (status, body) = put_statement(&db, &token, &slug, edited).await;
    assert_eq!(status, StatusCode::OK, "update failed: {body}");
    assert_eq!(body["tags"].as_array().unwrap().len(), 1);
    assert_eq!(body["tags"][0]["name"], "gamma");
    assert_eq!(stored_tag_slugs(&db, &slug).await, vec!["gamma"]);

    // An omitted tag list CLEARS the tags (documented full-replacement
    // semantics — the authoring form always sends the field explicitly).
    let mut edited = statement_body(json!({}));
    edited["title"] = body["title"].clone();
    let (status, body) = put_statement(&db, &token, &slug, edited).await;
    assert_eq!(status, StatusCode::OK, "update failed: {body}");
    assert_eq!(body["tags"].as_array().unwrap().len(), 0);
    assert_eq!(stored_tag_slugs(&db, &slug).await, Vec::<String>::new());

    // An EMPTY list clears too (the explicit form).
    let mut edited = statement_body(json!({ "tags": ["delta"] }));
    edited["title"] = body["title"].clone();
    let (status, _) = put_statement(&db, &token, &slug, edited).await;
    assert_eq!(status, StatusCode::OK);
    let mut edited = statement_body(json!({ "tags": [] }));
    edited["title"] = body["title"].clone();
    let (status, body) = put_statement(&db, &token, &slug, edited).await;
    assert_eq!(status, StatusCode::OK, "update failed: {body}");
    assert_eq!(stored_tag_slugs(&db, &slug).await, Vec::<String>::new());

    db.cleanup().await;
}

#[tokio::test]
async fn delete_statement_cascades_tag_links_but_tags_survive() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;

    let (status, body) = create_statement(
        &db,
        &token,
        statement_body(json!({ "tags": ["temporary"] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let slug = body["slug"].as_str().unwrap().to_string();

    // The Phase 17 delete rule: a draft with zero submissions deletes.
    let (status, _) = request(
        app(&db),
        Method::DELETE,
        &format!("/api/author/statements/{slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "delete failed");

    // The documented cascade: the statement's LINKS vanished...
    let links: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM statement_tags")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(links, 0, "the statement cascade must remove its tag links");
    // ...while the TAG itself SURVIVES (shared vocabulary — the tag page
    // would render it with a zero count).
    let tags: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tags WHERE slug = 'temporary'")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(
        tags, 1,
        "the tags themselves must survive a statement deletion"
    );

    db.cleanup().await;
}

// ------------------------------------------------------------------ difficulty

#[tokio::test]
async fn difficulty_roundtrips_on_all_surfaces() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;

    // Author-set at create (the author DTO carries it)...
    let (status, body) =
        create_statement(&db, &token, statement_body(json!({ "difficulty": 3 }))).await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    assert_eq!(body["difficulty"], 3);
    let slug = body["slug"].as_str().unwrap().to_string();

    // ...the public detail carries it...
    let (status, detail) = request(
        app(&db),
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "drafts stay hidden: {detail}"
    );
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
    assert_eq!(status, StatusCode::OK, "detail failed: {detail}");
    assert_eq!(
        detail["difficulty"], 3,
        "the public detail carries the difficulty"
    );

    // ...the browse summary carries it...
    let (status, browse) = request(app(&db), Method::GET, "/api/statements", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let card = browse["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["slug"] == slug)
        .unwrap();
    assert_eq!(
        card["difficulty"], 3,
        "the browse summary carries the difficulty"
    );

    // ...and the update replaces it (5), then clears it (null).
    let mut edited = statement_body(json!({ "difficulty": 5 }));
    edited["title"] = body["title"].clone();
    let (status, body) = put_statement(&db, &token, &slug, edited).await;
    assert_eq!(status, StatusCode::OK, "update failed: {body}");
    assert_eq!(body["difficulty"], 5);

    let mut edited = statement_body(json!({ "difficulty": null }));
    edited["title"] = body["title"].clone();
    let (status, body) = put_statement(&db, &token, &slug, edited).await;
    assert_eq!(status, StatusCode::OK, "update failed: {body}");
    assert!(
        body["difficulty"].is_null(),
        "difficulty must clear to null"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn create_rejects_out_of_range_difficulty() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;

    for bad in [json!(0), json!(6), json!(-1)] {
        let (status, body) =
            create_statement(&db, &token, statement_body(json!({ "difficulty": bad }))).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "difficulty {bad} must 400: {body}"
        );
    }
    // The scale bounds pass.
    for good in [json!(1), json!(5)] {
        let (status, body) =
            create_statement(&db, &token, statement_body(json!({ "difficulty": good }))).await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "difficulty {good} must pass: {body}"
        );
    }
    // Unset (omitted / null) is fine.
    let (status, body) = create_statement(&db, &token, statement_body(json!({}))).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "unset difficulty must pass: {body}"
    );
    assert!(body["difficulty"].is_null());

    db.cleanup().await;
}

// ------------------------------------------------------------------ browse filters

/// Create + publish a statement carrying the given tags + difficulty;
/// returns the slug.
async fn create_published(db: &TestDb, token: &str, tags: Value, difficulty: Value) -> String {
    let (status, body) = create_statement(
        db,
        token,
        statement_body(json!({ "tags": tags, "difficulty": difficulty })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let slug = body["slug"].as_str().unwrap().to_string();
    let (status, _) = publish_statement(db, token, &slug).await;
    assert_eq!(status, StatusCode::OK, "publish failed");
    slug
}

#[tokio::test]
async fn browse_filters_by_tag_slug() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;

    let tagged = create_published(&db, &token, json!(["graphs"]), json!(null)).await;
    let other = create_published(&db, &token, json!(["sorting"]), json!(null)).await;
    // A DRAFT carrying the tag never surfaces (the browse visibility rule).
    let (status, draft) = create_statement(
        &db,
        &token,
        statement_body(json!({ "tags": ["graphs-draft-only"] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "draft create failed: {draft}");
    let draft_slug = draft["slug"].as_str().unwrap().to_string();

    // The slug filter returns exactly the tagged statement...
    let (status, browse) = request(
        app(&db),
        Method::GET,
        "/api/statements?tag=graphs&category=user_uploaded",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "browse failed: {browse}");
    let slugs: Vec<&str> = browse["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["slug"].as_str().unwrap())
        .collect();
    assert_eq!(
        slugs,
        vec![tagged.as_str()],
        "the tag filter must isolate the tagged statement"
    );
    assert_eq!(browse["total"], 1);
    let _ = other;
    let _ = draft_slug;

    // ...and it COMBINES with the other filters (a language that matches +
    // a title query that matches; a mismatching pair empties the page).
    let (status, browse) = request(
        app(&db),
        Method::GET,
        "/api/statements?tag=graphs&language=python&q=Sum",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(browse["total"], 1, "tag + language + q combine");
    let (status, browse) = request(
        app(&db),
        Method::GET,
        "/api/statements?tag=graphs&language=cpp",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        browse["total"], 0,
        "a mismatching combination empties the page"
    );

    // Every carried summary ALSO carries the tags (the DTO contract).
    let (status, browse) = request(
        app(&db),
        Method::GET,
        "/api/statements?tag=graphs",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let card = &browse["items"][0];
    assert_eq!(card["tags"][0]["name"], "graphs");
    assert_eq!(card["tags"][0]["slug"], "graphs");

    db.cleanup().await;
}

#[tokio::test]
async fn browse_tag_filter_unknown_slug_is_empty() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;
    create_published(&db, &token, json!(["graphs"]), json!(null)).await;

    // The documented decision: an unknown slug answers the EMPTY page (the
    // Phase 26 favourites-anonymous precedent — a shared URL must never
    // 400-loop the public browse page).
    let (status, browse) = request(
        app(&db),
        Method::GET,
        "/api/statements?tag=no-such-tag",
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "unknown tag slugs must not 400: {browse}"
    );
    assert_eq!(browse["total"], 0);
    assert_eq!(browse["items"].as_array().unwrap().len(), 0);

    db.cleanup().await;
}

#[tokio::test]
async fn browse_filters_by_difficulty() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;

    let easy = create_published(&db, &token, json!([]), json!(1)).await;
    let medium = create_published(&db, &token, json!([]), json!(3)).await;
    let _hard = create_published(&db, &token, json!([]), json!(5)).await;
    let _unset = create_published(&db, &token, json!([]), json!(null)).await;

    let (status, browse) = request(
        app(&db),
        Method::GET,
        "/api/statements?difficulty=3",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "browse failed: {browse}");
    let slugs: Vec<&str> = browse["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["slug"].as_str().unwrap())
        .collect();
    assert_eq!(
        slugs,
        vec![medium.as_str()],
        "the difficulty filter must isolate the rating"
    );

    // Invalid values are clear 400s (the language/sort strictness).
    for bad in ["0", "6", "-1", "3.5", "abc", "03"] {
        let (status, body) = request(
            app(&db),
            Method::GET,
            &format!("/api/statements?difficulty={bad}"),
            None,
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "difficulty={bad} must 400: {body}"
        );
    }

    // The filter combines with the tag filter: only the graphs AND 1
    // statement matches (`easy` carries the rating but NO tag).
    let tagged_easy = create_published(&db, &token, json!(["graphs"]), json!(1)).await;
    let (status, browse) = request(
        app(&db),
        Method::GET,
        "/api/statements?tag=graphs&difficulty=1",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let slugs: Vec<&str> = browse["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["slug"].as_str().unwrap())
        .collect();
    assert_eq!(
        slugs,
        vec![tagged_easy.as_str()],
        "tag + difficulty combine (both predicates must hold)"
    );

    // The difficulty filter ALONE matches every difficulty-1 statement
    // (tagged or not — order-independent comparison).
    let (status, browse) = request(
        app(&db),
        Method::GET,
        "/api/statements?difficulty=1",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mut slugs: Vec<&str> = browse["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["slug"].as_str().unwrap())
        .collect();
    slugs.sort();
    let mut expected = vec![easy.as_str(), tagged_easy.as_str()];
    expected.sort();
    assert_eq!(
        slugs, expected,
        "difficulty=1 matches both rated statements"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn browse_sort_by_difficulty() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;

    // Created in an order that the difficulty sort must reorder: unset,
    // 5, 1, 3 — then 2. Ascending, UNSET LAST.
    let unset = create_published(&db, &token, json!([]), json!(null)).await;
    let five = create_published(&db, &token, json!([]), json!(5)).await;
    let one = create_published(&db, &token, json!([]), json!(1)).await;
    let three = create_published(&db, &token, json!([]), json!(3)).await;
    let two = create_published(&db, &token, json!([]), json!(2)).await;

    let (status, browse) = request(
        app(&db),
        Method::GET,
        "/api/statements?sort=difficulty",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "browse failed: {browse}");
    let slugs: Vec<String> = browse["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["slug"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        slugs,
        vec![&one, &two, &three, &five, &unset]
            .into_iter()
            .map(|s| s.to_string())
            .collect::<Vec<String>>(),
        "difficulty sort: ascending with unset last"
    );

    // The whitelist accepts the new option (an invalid sort still 400s —
    // the Phase 22 test pins the old values; this pins the addition).
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/statements?sort=bogus",
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "invalid sort must 400: {body}"
    );

    db.cleanup().await;
}

// ------------------------------------------------------------------ tag endpoints

#[tokio::test]
async fn tag_list_and_detail_endpoints() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;

    let published = create_published(&db, &token, json!(["graphs"]), json!(null)).await;
    let _also_published = create_published(&db, &token, json!(["graphs"]), json!(null)).await;
    // A draft + (simulated) closed statement carrying the tag never count.
    let (status, draft) =
        create_statement(&db, &token, statement_body(json!({ "tags": ["graphs"] }))).await;
    assert_eq!(status, StatusCode::CREATED);
    let draft_slug = draft["slug"].as_str().unwrap().to_string();
    let closed = create_published(&db, &token, json!(["graphs"]), json!(null)).await;
    sqlx::query("UPDATE statements SET closed_at = now() WHERE slug = $1")
        .bind(&closed)
        .execute(&db.pool)
        .await
        .unwrap();

    // The LIST endpoint: name + slug + the count under the browse
    // visibility rule (published + OPEN — the draft and the closed
    // statement do not count).
    let (status, body) = request(app(&db), Method::GET, "/api/tags", None, None).await;
    assert_eq!(status, StatusCode::OK, "tag list failed: {body}");
    let graphs = body
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["slug"] == "graphs")
        .unwrap();
    assert_eq!(graphs["name"], "graphs");
    assert_eq!(
        graphs["statement_count"], 2,
        "the count follows the browse visibility rule (draft + closed excluded): {body}"
    );
    let _ = (published, draft_slug);

    // The SINGLE-tag endpoint: 200 for a known slug...
    let (status, body) = request(app(&db), Method::GET, "/api/tags/graphs", None, None).await;
    assert_eq!(status, StatusCode::OK, "tag detail failed: {body}");
    assert_eq!(body["name"], "graphs");
    assert_eq!(body["statement_count"], 2);

    // ...404 for an unknown slug (the /tags/{slug} page's not-found state).
    let (status, _) = request(app(&db), Method::GET, "/api/tags/nope", None, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The documented NO-DELETE stance: there is NO tag-delete endpoint —
    // DELETE on the known path answers 405 (the path exists, the method
    // does not — axum's method-not-allowed) and the tag SURVIVES.
    let (status, _) = request(
        app(&db),
        Method::DELETE,
        "/api/tags/graphs",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::METHOD_NOT_ALLOWED,
        "no tag-delete endpoint exists"
    );
    let (status, body) = request(app(&db), Method::GET, "/api/tags/graphs", None, None).await;
    assert_eq!(status, StatusCode::OK, "the tag must survive: {body}");

    db.cleanup().await;
}

// ------------------------------------------------------------------ curator override

/// Author a tagged + published statement, seed a pending request (the
/// auto-check passed), and return (slug, statement_id, author_id).
async fn seed_pending_curation(db: &TestDb, token: &str) -> (String, Uuid, Uuid) {
    let (status, body) = create_statement(
        db,
        token,
        statement_body(json!({ "tags": ["author-tag"], "difficulty": 2 })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let slug = body["slug"].as_str().unwrap().to_string();
    let (status, _) = publish_statement(db, token, &slug).await;
    assert_eq!(status, StatusCode::OK, "publish failed");
    let statement_id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let author_id: Uuid = sqlx::query_scalar("SELECT author_id FROM statements WHERE id = $1")
        .bind(statement_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    insert_pending_request(db, statement_id, author_id).await;
    set_pending(db, statement_id).await;
    (slug, statement_id, author_id)
}

#[tokio::test]
async fn curator_tag_override_replaces_author_tags_on_approval() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;
    let (curator_token, _) = register_curator(&db).await;
    let (slug, statement_id, _) = seed_pending_curation(&db, &token).await;
    let request_id: Uuid =
        sqlx::query_scalar("SELECT id FROM curation_requests WHERE statement_id = $1")
            .bind(statement_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();

    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({ "tags": ["curator-tag", "Algorithms"] })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "approve failed: {body}");
    assert_eq!(body["request"]["decision"], "approved");

    // The curator's adjusted set REPLACED the author's (the spec's "curators
    // may adjust tags on approval") — and the approval itself landed.
    assert_eq!(
        stored_tag_slugs(&db, &slug).await,
        vec!["algorithms", "curator-tag"],
        "the curator's tag set replaces the author's on approval"
    );
    let category: String =
        sqlx::query_scalar("SELECT category::text FROM statements WHERE id = $1")
            .bind(statement_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(category, "curated");

    // The statement DTOs carry the adjusted set (the author view).
    let (status, view) = request(
        app(&db),
        Method::GET,
        &format!("/api/author/statements/{slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let names: Vec<&str> = view["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["Algorithms", "curator-tag"]);

    db.cleanup().await;
}

#[tokio::test]
async fn approve_without_tags_keeps_author_tags() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;
    let (curator_token, _) = register_curator(&db).await;
    let (slug, statement_id, _) = seed_pending_curation(&db, &token).await;
    let request_id: Uuid =
        sqlx::query_scalar("SELECT id FROM curation_requests WHERE statement_id = $1")
            .bind(statement_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();

    // No `tags` in the payload → the author's set stands (documented:
    // None/omitted keeps; Some replaces).
    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({ "note": "lgtm" })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "approve failed: {body}");
    assert_eq!(stored_tag_slugs(&db, &slug).await, vec!["author-tag"]);

    db.cleanup().await;
}

#[tokio::test]
async fn curator_can_clear_tags_with_empty_override() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;
    let (curator_token, _) = register_curator(&db).await;
    let (slug, statement_id, _) = seed_pending_curation(&db, &token).await;
    let request_id: Uuid =
        sqlx::query_scalar("SELECT id FROM curation_requests WHERE statement_id = $1")
            .bind(statement_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();

    // An EMPTY list is an explicit clear (distinct from omitting the field).
    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({ "tags": [] })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "approve failed: {body}");
    assert_eq!(
        stored_tag_slugs(&db, &slug).await,
        Vec::<String>::new(),
        "an empty override clears the author's tags"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn curator_tag_override_validates_before_state_change() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;
    let (curator_token, _) = register_curator(&db).await;
    let (slug, statement_id, _) = seed_pending_curation(&db, &token).await;
    let request_id: Uuid =
        sqlx::query_scalar("SELECT id FROM curation_requests WHERE statement_id = $1")
            .bind(statement_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();

    // Over the cap → 400, and NOTHING changed (the Phase 24 ordering — a
    // 400 costs nothing; the request is still pending, the tags untouched).
    let eleven: Vec<String> = (0..11).map(|i| format!("tag-{i}")).collect();
    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({ "tags": eleven })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "11 tags must 400: {body}");
    let decision: String =
        sqlx::query_scalar("SELECT decision::text FROM curation_requests WHERE id = $1")
            .bind(request_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(decision, "pending", "a 400'd approval must change nothing");
    assert_eq!(stored_tag_slugs(&db, &slug).await, vec!["author-tag"]);

    // An empty name → 400 (same rule as the authoring path).
    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/curation/requests/{request_id}/approve"),
        Some(json!({ "tags": ["ok", "  "] })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "empty tag names must 400: {body}"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn reject_ignores_the_tag_override() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _, _) = register_user(&db).await;
    let (curator_token, _) = register_curator(&db).await;
    let (slug, statement_id, _) = seed_pending_curation(&db, &token).await;
    let request_id: Uuid =
        sqlx::query_scalar("SELECT id FROM curation_requests WHERE statement_id = $1")
            .bind(statement_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();

    // A rejection is feedback, never a public act — the tags field is
    // IGNORED on the reject path (documented). The rejection needs a failed
    // checklist item (the Phase 24 rule).
    let checklist = json!({
        "clarity": { "passed": false, "note": "unclear" },
        "example_quality": { "passed": null, "note": null },
        "scorer_correctness": { "passed": null, "note": null },
        "test_coverage": { "passed": null, "note": null },
        "difficulty_fit": { "passed": null, "note": null }
    });
    let (status, body) = request(
        app(&db),
        Method::POST,
        &format!("/api/curation/requests/{request_id}/reject"),
        Some(json!({ "tags": ["should-be-ignored"], "checklist": checklist })),
        Some(&curator_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "reject failed: {body}");
    assert_eq!(stored_tag_slugs(&db, &slug).await, vec!["author-tag"]);

    db.cleanup().await;
}
