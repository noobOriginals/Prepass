//! Phase 26 integration tests — favourites & collections.
//!
//! The acceptance bar (AGENTS.md §4 Phase 26):
//!   * favourite round-trip: the toggle (idempotent on/off), the state on
//!     the detail DTO (`is_favourited` — the documented fold-in, no
//!     separate state endpoint), the favourites list, the browse filter
//!     (`favourited=true` returns only the caller's favourites; anonymous
//!     gets the documented empty page; invalid values 400);
//!   * collections CRUD with owner authz; visibility enforcement (private
//!     → 404 for non-owners, public visible); items add/remove/reorder
//!     (duplicate → 409; ordering); official collections (curator/admin-
//!     only flag; official ⇒ public + visible);
//!   * the hidden-subtask rule: favourites/collection items surface ONLY
//!     the public statement DTO (leak-scan pins);
//!   * the statement-deletion CASCADE stance (migration 0013): a deleted
//!     statement's favourites/items vanish; the collection survives.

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

/// The test harness: the router (no queue needed — favourites/collections
/// never enqueue).
struct TestHarness {
    router: Router,
}

fn app(db: &TestDb) -> TestHarness {
    let config = Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: TEST_SECRET.to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        redis_url: String::new(),
        redis_queue: format!("prepass:judge:test-phase26-{}", Uuid::new_v4().simple()),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-phase26-test-{}", Uuid::new_v4()))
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
    }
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

// ---------------------------------------------------------------- helpers

fn unique_email() -> String {
    format!("user-{}@example.com", Uuid::new_v4())
}

fn unique_handle() -> String {
    format!("user{}", &Uuid::new_v4().simple().to_string()[..12])
}

/// Register a fresh user; returns (token, handle).
async fn register_user(db: &TestDb) -> (String, String) {
    let handle = unique_handle();
    let email = unique_email();
    let (status, body) = request(
        app(db).router,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": email, "password": "password123", "handle": handle })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "register failed: {body}");
    (body["token"].as_str().unwrap().to_string(), handle)
}

/// Register a user with an explicit role (direct SQL — the Phase 25/18 pattern).
async fn register_user_with_role(db: &TestDb, role: &str) -> (String, String) {
    let (token, handle) = register_user(db).await;
    sqlx::query("UPDATE users SET role = $1::user_role WHERE handle = $2")
        .bind(role)
        .bind(&handle)
        .execute(&db.pool)
        .await
        .unwrap();
    (token, handle)
}

/// A minimal valid stdin-mode statement body (example + one hidden subtask).
fn statement_body(title: &str) -> Value {
    json!({
        "title": title,
        "statement_md": "Read a line and echo it.",
        "language": "python",
        "io_mode": "stdin",
        "subtasks": [
            {
                "is_example": true,
                "input_text": "1\n",
                "expected_output": "1\n",
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "exact"
            },
            {
                "is_example": false,
                "input_text": "2\n",
                "expected_output": "2\n",
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "exact"
            }
        ]
    })
}

/// Create a statement (draft); returns the slug.
async fn create_statement(db: &TestDb, token: &str, title: &str) -> String {
    let (status, resp) = request(
        app(db).router,
        Method::POST,
        "/api/statements",
        Some(statement_body(title)),
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {resp}");
    resp["slug"].as_str().unwrap().to_string()
}

/// Create + publish a statement; returns (slug, statement id).
async fn create_published_statement(db: &TestDb, token: &str, title: &str) -> (String, Uuid) {
    let slug = create_statement(db, token, title).await;
    let (status, resp) = request(
        app(db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "publish failed: {resp}");
    let id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    (slug, id)
}

/// The statement id by slug.
async fn statement_id(db: &TestDb, slug: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(slug)
        .fetch_one(&db.pool)
        .await
        .unwrap()
}

/// Create a collection; returns the detail body.
async fn create_collection(db: &TestDb, token: &str, body: Value) -> Value {
    let (status, resp) = request(
        app(db).router,
        Method::POST,
        "/api/collections",
        Some(body),
        Some(token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "collection create failed: {resp}"
    );
    resp
}

/// Toggle a favourite; asserts 200; returns the new state.
async fn toggle_favourite(db: &TestDb, token: &str, slug: &str) -> bool {
    let (status, resp) = request(
        app(db).router,
        Method::POST,
        &format!("/api/statements/{slug}/favourite"),
        None,
        Some(token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "toggle failed: {resp}");
    resp["is_favourited"].as_bool().unwrap()
}

/// The statement detail's `is_favourited`.
async fn detail_is_favourited(db: &TestDb, slug: &str, token: Option<&str>) -> bool {
    let (status, resp) = request(
        app(db).router,
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "detail failed: {resp}");
    resp["is_favourited"].as_bool().unwrap()
}

// ---------------------------------------------------------------- favourites

#[tokio::test]
async fn favourite_toggle_round_trip() {
    let db = TestDb::new().await.expect("database");
    let (token, _handle) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &token, "Fav round trip").await;

    // Toggle ON — the new state rides the response.
    assert!(toggle_favourite(&db, &token, &slug).await);
    // The detail DTO carries the state (the documented fold-in — no
    // separate state endpoint).
    assert!(detail_is_favourited(&db, &slug, Some(&token)).await);
    // The favourites list carries the PUBLIC DTO + the favourite state.
    let (status, list) = request(
        app(&db).router,
        Method::GET,
        "/api/me/favourites",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["total"], json!(1));
    let item = &list["items"][0];
    assert_eq!(item["slug"], json!(slug));
    assert_eq!(item["is_favourited"], json!(true));
    assert!(item["favourited_at"].as_str().is_some());
    // The public summary shape (the hidden-subtask rule): the item is the
    // browse card, nothing more.
    assert_eq!(item["title"], json!("Fav round trip"));
    assert_eq!(item["hidden_subtask_count"], json!(1));
    assert!(item.get("statement_md").is_none());

    // Toggle OFF — idempotent cycle.
    assert!(!toggle_favourite(&db, &token, &slug).await);
    assert!(!detail_is_favourited(&db, &slug, Some(&token)).await);
    let (_, list) = request(
        app(&db).router,
        Method::GET,
        "/api/me/favourites",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(list["total"], json!(0));

    // Toggle ON again (the same call twice lands back where it started).
    assert!(toggle_favourite(&db, &token, &slug).await);
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM favorites WHERE user_id = (SELECT id FROM users WHERE handle = $1)",
    )
    .bind(&_handle)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(count, 1);

    db.cleanup().await;
}

#[tokio::test]
async fn favourite_requires_auth() {
    let db = TestDb::new().await.expect("database");
    let (token, _handle) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &token, "Fav auth").await;

    // Toggle without a token → 401 (the statement exists — the auth check
    // is what fails).
    let (status, _) = request(
        app(&db).router,
        Method::POST,
        &format!("/api/statements/{slug}/favourite"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // The favourites list without a token → 401.
    let (status, _) = request(
        app(&db).router,
        Method::GET,
        "/api/me/favourites",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    db.cleanup().await;
}

#[tokio::test]
async fn favourite_unknown_or_draft_statement_404() {
    let db = TestDb::new().await.expect("database");
    let (token, _handle) = register_user(&db).await;

    // Unknown slug → 404.
    let (status, _) = request(
        app(&db).router,
        Method::POST,
        "/api/statements/no-such-statement/favourite",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A DRAFT statement → 404 (the public-detail rule — the heart only
    // ever appears on a published statement page).
    let draft_slug = create_statement(&db, &token, "Fav draft target").await;
    let (status, _) = request(
        app(&db).router,
        Method::POST,
        &format!("/api/statements/{draft_slug}/favourite"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

#[tokio::test]
async fn detail_is_favourited_is_per_caller() {
    let db = TestDb::new().await.expect("database");
    let (alice, _) = register_user(&db).await;
    let (bob, _) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &alice, "Fav per caller").await;

    // Anonymous → false (best-effort auth — never an error).
    assert!(!detail_is_favourited(&db, &slug, None).await);
    // Authenticated but not favourited → false.
    assert!(!detail_is_favourited(&db, &slug, Some(&bob)).await);
    // Alice favourites → only her view flips.
    assert!(toggle_favourite(&db, &alice, &slug).await);
    assert!(detail_is_favourited(&db, &slug, Some(&alice)).await);
    assert!(!detail_is_favourited(&db, &slug, Some(&bob)).await);
    assert!(!detail_is_favourited(&db, &slug, None).await);

    db.cleanup().await;
}

#[tokio::test]
async fn browse_filter_favourited_returns_only_the_callers_favourites() {
    let db = TestDb::new().await.expect("database");
    let (alice, _) = register_user(&db).await;
    let (bob, _) = register_user(&db).await;
    let (fav_slug, _) = create_published_statement(&db, &alice, "Alice fav").await;
    let (_other_slug, _) = create_published_statement(&db, &bob, "Bob other").await;

    assert!(toggle_favourite(&db, &alice, &fav_slug).await);

    // favourited=true → only Alice's favourite.
    let (status, list) = request(
        app(&db).router,
        Method::GET,
        "/api/statements?favourited=true",
        None,
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["total"], json!(1));
    assert_eq!(list["items"][0]["slug"], json!(fav_slug));

    // The filter combines with the other browse filters (category).
    let (_, list) = request(
        app(&db).router,
        Method::GET,
        "/api/statements?favourited=true&category=user_uploaded",
        None,
        Some(&alice),
    )
    .await;
    assert_eq!(list["total"], json!(1));

    // favourited=false / absent → no filter (Bob sees everything).
    let (_, list) = request(
        app(&db).router,
        Method::GET,
        "/api/statements",
        None,
        Some(&bob),
    )
    .await;
    assert_eq!(list["total"], json!(2));
    let (_, list) = request(
        app(&db).router,
        Method::GET,
        "/api/statements?favourited=false",
        None,
        Some(&bob),
    )
    .await;
    assert_eq!(list["total"], json!(2));

    // Invalid values → 400 (the strict-API / forgiving-page split).
    let (status, resp) = request(
        app(&db).router,
        Method::GET,
        "/api/statements?favourited=maybe",
        None,
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{resp}");

    db.cleanup().await;
}

#[tokio::test]
async fn browse_filter_favourited_anonymous_gets_the_empty_page() {
    let db = TestDb::new().await.expect("database");
    let (alice, _) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &alice, "Fav anon filter").await;
    assert!(toggle_favourite(&db, &alice, &slug).await);

    // The documented decision: anonymous + favourited=true → an EMPTY
    // page (200), never an error — a shared/crafted URL must not break
    // the public browse page (the UI hints at sign-in instead).
    let (status, list) = request(
        app(&db).router,
        Method::GET,
        "/api/statements?favourited=true",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["total"], json!(0));
    assert_eq!(list["items"], json!([]));

    db.cleanup().await;
}

#[tokio::test]
async fn favourites_list_filters_unpublished_and_closed_statements() {
    let db = TestDb::new().await.expect("database");
    let (token, _handle) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &token, "Fav scope").await;
    assert!(toggle_favourite(&db, &token, &slug).await);

    // Unpublish → the favourite leaves the list (the browse/profile
    // visibility rule — a personal surface must not resurrect an
    // unpublished statement).
    let (status, _) = request(
        app(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/unpublish"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = request(
        app(&db).router,
        Method::GET,
        "/api/me/favourites",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(list["total"], json!(0));

    // Republish → back (the row survives; only the visibility filter moves).
    let (status, _) = request(
        app(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = request(
        app(&db).router,
        Method::GET,
        "/api/me/favourites",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(list["total"], json!(1));

    db.cleanup().await;
}

// ---------------------------------------------------------------- collections: CRUD + visibility

#[tokio::test]
async fn collection_crud_owner_round_trip() {
    let db = TestDb::new().await.expect("database");
    let (token, handle) = register_user(&db).await;

    // Create (auto slug from the title).
    let created = create_collection(
        &db,
        &token,
        json!({ "title": "  My Study Pack  ", "description": " curated-ish " }),
    )
    .await;
    let slug = created["slug"].as_str().unwrap().to_string();
    assert_eq!(slug, "my-study-pack");
    assert_eq!(created["title"], json!("My Study Pack"));
    assert_eq!(created["description"], json!("curated-ish"));
    assert_eq!(created["visibility"], json!("public"));
    assert_eq!(created["is_official"], json!(false));
    assert_eq!(created["owner_handle"], json!(handle));
    assert_eq!(created["is_owner"], json!(true));
    assert_eq!(created["item_count"], json!(0));
    assert_eq!(created["items"], json!([]));

    // Read (anonymous — public collections are public).
    let (status, detail) = request(
        app(&db).router,
        Method::GET,
        &format!("/api/collections/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["slug"], json!(slug));
    assert_eq!(detail["is_owner"], json!(false));

    // Update (owner).
    let (status, updated) = request(
        app(&db).router,
        Method::PATCH,
        &format!("/api/collections/{slug}"),
        Some(json!({ "title": "Renamed pack", "visibility": "private" })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["title"], json!("Renamed pack"));
    assert_eq!(updated["visibility"], json!("private"));
    assert_eq!(updated["description"], json!("curated-ish"));

    // Delete (owner) → 204, then gone.
    let (status, _) = request(
        app(&db).router,
        Method::DELETE,
        &format!("/api/collections/{slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = request(
        app(&db).router,
        Method::GET,
        &format!("/api/collections/{slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

#[tokio::test]
async fn collection_create_slug_and_text_rules() {
    let db = TestDb::new().await.expect("database");
    let (token, _handle) = register_user(&db).await;

    // Explicit slug (normalized).
    let created = create_collection(
        &db,
        &token,
        json!({ "title": "Explicit", "slug": "  My-Pack " }),
    )
    .await;
    assert_eq!(created["slug"], json!("my-pack"));

    // Invalid slug → 400.
    let (status, resp) = request(
        app(&db).router,
        Method::POST,
        "/api/collections",
        Some(json!({ "title": "Bad", "slug": "x" })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{resp}");

    // Duplicate slug → 409.
    let (status, resp) = request(
        app(&db).router,
        Method::POST,
        "/api/collections",
        Some(json!({ "title": "Dup", "slug": "my-pack" })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{resp}");

    // Empty title → 400; over-long title → 400; over-long description → 400.
    let (status, _) = request(
        app(&db).router,
        Method::POST,
        "/api/collections",
        Some(json!({ "title": "   " })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = request(
        app(&db).router,
        Method::POST,
        "/api/collections",
        Some(json!({ "title": "t".repeat(121) })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = request(
        app(&db).router,
        Method::POST,
        "/api/collections",
        Some(json!({ "title": "Long desc", "description": "d".repeat(2001) })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Create without auth → 401.
    let (status, _) = request(
        app(&db).router,
        Method::POST,
        "/api/collections",
        Some(json!({ "title": "Anon" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    db.cleanup().await;
}

#[tokio::test]
async fn collection_visibility_private_404s_for_non_owners() {
    let db = TestDb::new().await.expect("database");
    let (alice, _) = register_user(&db).await;
    let (bob, _) = register_user(&db).await;

    let created = create_collection(
        &db,
        &alice,
        json!({ "title": "Private pack", "visibility": "private" }),
    )
    .await;
    let slug = created["slug"].as_str().unwrap().to_string();

    // The owner sees their private collection.
    let (status, _) = request(
        app(&db).router,
        Method::GET,
        &format!("/api/collections/{slug}"),
        None,
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // A stranger gets the SAME 404 as a missing collection (the documented
    // 404-vs-403 choice — existence is hidden, not forbidden).
    let (status, _) = request(
        app(&db).router,
        Method::GET,
        &format!("/api/collections/{slug}"),
        None,
        Some(&bob),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = request(
        app(&db).router,
        Method::GET,
        &format!("/api/collections/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // ...identical to the missing-collection shape.
    let (_, missing) = request(
        app(&db).router,
        Method::GET,
        "/api/collections/no-such-collection",
        None,
        Some(&bob),
    )
    .await;
    let (_, private) = request(
        app(&db).router,
        Method::GET,
        &format!("/api/collections/{slug}"),
        None,
        Some(&bob),
    )
    .await;
    assert_eq!(missing["error"], private["error"]);

    // A PUBLIC collection is visible to everyone.
    let created = create_collection(&db, &alice, json!({ "title": "Public pack" })).await;
    let pub_slug = created["slug"].as_str().unwrap().to_string();
    let (status, _) = request(
        app(&db).router,
        Method::GET,
        &format!("/api/collections/{pub_slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    db.cleanup().await;
}

#[tokio::test]
async fn collection_list_is_visibility_filtered() {
    let db = TestDb::new().await.expect("database");
    let (alice, _) = register_user(&db).await;
    let (bob, _) = register_user(&db).await;

    create_collection(
        &db,
        &alice,
        json!({ "title": "Alice public", "slug": "alice-public" }),
    )
    .await;
    create_collection(
        &db,
        &alice,
        json!({ "title": "Alice private", "slug": "alice-private", "visibility": "private" }),
    )
    .await;
    create_collection(
        &db,
        &bob,
        json!({ "title": "Bob public", "slug": "bob-public" }),
    )
    .await;

    // Anonymous: public collections only (neither Alice's private nor
    // identity-filtered extras).
    let (status, list) =
        request(app(&db).router, Method::GET, "/api/collections", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let slugs: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["slug"].as_str().unwrap())
        .collect();
    assert!(slugs.contains(&"alice-public"));
    assert!(slugs.contains(&"bob-public"));
    assert!(!slugs.contains(&"alice-private"));

    // Alice: her private one joins hers.
    let (_, list) = request(
        app(&db).router,
        Method::GET,
        "/api/collections",
        None,
        Some(&alice),
    )
    .await;
    let slugs: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["slug"].as_str().unwrap())
        .collect();
    assert!(slugs.contains(&"alice-private"));
    // Bob's private-ness is irrelevant here (his is public); the rule that
    // matters: OTHERS' private collections never surface.
    assert!(!slugs.contains(&"bob-private"));

    // Bob does NOT see Alice's private collection.
    let (_, list) = request(
        app(&db).router,
        Method::GET,
        "/api/collections",
        None,
        Some(&bob),
    )
    .await;
    let slugs: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["slug"].as_str().unwrap())
        .collect();
    assert!(!slugs.contains(&"alice-private"));

    db.cleanup().await;
}

#[tokio::test]
async fn collection_mutations_are_owner_only() {
    let db = TestDb::new().await.expect("database");
    let (alice, _) = register_user(&db).await;
    let (bob, _) = register_user(&db).await;
    let (_slug, stmt_id) = create_published_statement(&db, &alice, "Mut target").await;

    // PUBLIC collection: a non-owner's mutation is a 403 (the existence is
    // already public — a 404 would be misleading).
    let created = create_collection(
        &db,
        &alice,
        json!({ "title": "Pub mutate", "slug": "pub-mutate" }),
    )
    .await;
    let pub_slug = created["slug"].as_str().unwrap().to_string();
    for (method, uri, body) in [
        (
            Method::PATCH,
            format!("/api/collections/{pub_slug}"),
            Some(json!({ "title": "Hijack" })),
        ),
        (Method::DELETE, format!("/api/collections/{pub_slug}"), None),
        (
            Method::POST,
            format!("/api/collections/{pub_slug}/items"),
            Some(json!({ "statement_id": stmt_id })),
        ),
        (
            Method::PUT,
            format!("/api/collections/{pub_slug}/items/order"),
            Some(json!({ "statement_ids": [] })),
        ),
    ] {
        let (status, _) = request(app(&db).router, method.clone(), &uri, body, Some(&bob)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
    }
    // The item DELETE likewise.
    let (status, _) = request(
        app(&db).router,
        Method::DELETE,
        &format!("/api/collections/{pub_slug}/items/{stmt_id}"),
        None,
        Some(&bob),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // PRIVATE collection: a non-owner's mutation is a 404 (existence
    // hidden — the same shape as a missing collection).
    let created = create_collection(
        &db,
        &alice,
        json!({ "title": "Priv mutate", "slug": "priv-mutate", "visibility": "private" }),
    )
    .await;
    let priv_slug = created["slug"].as_str().unwrap().to_string();
    for (method, uri, body) in [
        (
            Method::PATCH,
            format!("/api/collections/{priv_slug}"),
            Some(json!({ "title": "Hijack" })),
        ),
        (
            Method::DELETE,
            format!("/api/collections/{priv_slug}"),
            None,
        ),
        (
            Method::POST,
            format!("/api/collections/{priv_slug}/items"),
            Some(json!({ "statement_id": stmt_id })),
        ),
    ] {
        let (status, _) = request(app(&db).router, method.clone(), &uri, body, Some(&bob)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
    }
    let (status, _) = request(
        app(&db).router,
        Method::DELETE,
        &format!("/api/collections/{priv_slug}/items/{stmt_id}"),
        None,
        Some(&bob),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Unauthenticated mutations → 401.
    let (status, _) = request(
        app(&db).router,
        Method::PATCH,
        &format!("/api/collections/{pub_slug}"),
        Some(json!({ "title": "Anon" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    db.cleanup().await;
}

// ---------------------------------------------------------------- collections: items

#[tokio::test]
async fn collection_items_add_remove_and_order() {
    let db = TestDb::new().await.expect("database");
    let (alice, _) = register_user(&db).await;
    let (slug_a, id_a) = create_published_statement(&db, &alice, "Item A").await;
    let (slug_b, id_b) = create_published_statement(&db, &alice, "Item B").await;
    let draft_slug = create_statement(&db, &alice, "Item draft").await;
    let draft_id = statement_id(&db, &draft_slug).await;

    let created = create_collection(
        &db,
        &alice,
        json!({ "title": "Items pack", "slug": "items-pack" }),
    )
    .await;
    let coll = created["slug"].as_str().unwrap().to_string();

    // Add (append): positions 0, then 1.
    let (status, detail) = request(
        app(&db).router,
        Method::POST,
        &format!("/api/collections/{coll}/items"),
        Some(json!({ "statement_id": id_a })),
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(detail["item_count"], json!(1));
    assert_eq!(detail["items"][0]["position"], json!(0));
    assert_eq!(detail["items"][0]["statement"]["slug"], json!(slug_a));

    let (status, detail) = request(
        app(&db).router,
        Method::POST,
        &format!("/api/collections/{coll}/items"),
        Some(json!({ "statement_id": id_b })),
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(detail["item_count"], json!(2));
    assert_eq!(detail["items"][1]["position"], json!(1));

    // Duplicate → 409.
    let (status, resp) = request(
        app(&db).router,
        Method::POST,
        &format!("/api/collections/{coll}/items"),
        Some(json!({ "statement_id": id_a })),
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{resp}");

    // A draft statement → 404 (never create invisible items).
    let (status, _) = request(
        app(&db).router,
        Method::POST,
        &format!("/api/collections/{coll}/items"),
        Some(json!({ "statement_id": draft_id })),
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Negative position → 400.
    let (status, _) = request(
        app(&db).router,
        Method::POST,
        &format!("/api/collections/{coll}/items"),
        Some(json!({ "statement_id": id_a, "position": -1 })),
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // An explicit position on an ALREADY-MEMBER statement still 409s (the
    // membership invariant beats the position).
    let (status, _) = request(
        app(&db).router,
        Method::POST,
        &format!("/api/collections/{coll}/items"),
        Some(json!({ "statement_id": id_b, "position": 7 })),
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Reorder: the FULL visible list, renumbered 0..n-1.
    let (status, detail) = request(
        app(&db).router,
        Method::PUT,
        &format!("/api/collections/{coll}/items/order"),
        Some(json!({ "statement_ids": [id_b, id_a] })),
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["items"][0]["statement"]["slug"], json!(slug_b));
    assert_eq!(detail["items"][0]["position"], json!(0));
    assert_eq!(detail["items"][1]["statement"]["slug"], json!(slug_a));
    assert_eq!(detail["items"][1]["position"], json!(1));

    // A partial/wrong set → 400; duplicates → 400.
    let (status, _) = request(
        app(&db).router,
        Method::PUT,
        &format!("/api/collections/{coll}/items/order"),
        Some(json!({ "statement_ids": [id_a] })),
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = request(
        app(&db).router,
        Method::PUT,
        &format!("/api/collections/{coll}/items/order"),
        Some(json!({ "statement_ids": [id_a, id_a] })),
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Remove → 204; removing again → 404.
    let (status, _) = request(
        app(&db).router,
        Method::DELETE,
        &format!("/api/collections/{coll}/items/{id_b}"),
        None,
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = request(
        app(&db).router,
        Method::DELETE,
        &format!("/api/collections/{coll}/items/{id_b}"),
        None,
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The detail reflects the remaining item.
    let (_, detail) = request(
        app(&db).router,
        Method::GET,
        &format!("/api/collections/{coll}"),
        None,
        Some(&alice),
    )
    .await;
    assert_eq!(detail["item_count"], json!(1));
    assert_eq!(detail["items"][0]["statement"]["slug"], json!(slug_a));

    db.cleanup().await;
}

#[tokio::test]
async fn collection_items_hide_when_the_statement_leaves_the_public_surface() {
    let db = TestDb::new().await.expect("database");
    let (alice, _) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &alice, "Item visibility").await;
    let created = create_collection(
        &db,
        &alice,
        json!({ "title": "Vis pack", "slug": "vis-pack" }),
    )
    .await;
    let coll = created["slug"].as_str().unwrap().to_string();

    request(
        app(&db).router,
        Method::POST,
        &format!("/api/collections/{coll}/items"),
        Some(json!({ "statement_id": id })),
        Some(&alice),
    )
    .await;

    // Unpublish → the item leaves the visible list + the count (a
    // takedown must not resurrect through a collection; the row survives).
    request(
        app(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/unpublish"),
        None,
        Some(&alice),
    )
    .await;
    let (_, detail) = request(
        app(&db).router,
        Method::GET,
        &format!("/api/collections/{coll}"),
        None,
        Some(&alice),
    )
    .await;
    assert_eq!(detail["item_count"], json!(0));
    assert_eq!(detail["items"], json!([]));
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM collection_items WHERE collection_id = (SELECT id FROM collections WHERE slug = $1)")
        .bind(&coll)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(
        rows, 1,
        "the item row survives (only statement DELETION cascades)"
    );

    // Republish → the item reappears in place.
    request(
        app(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(&alice),
    )
    .await;
    let (_, detail) = request(
        app(&db).router,
        Method::GET,
        &format!("/api/collections/{coll}"),
        None,
        Some(&alice),
    )
    .await;
    assert_eq!(detail["item_count"], json!(1));
    assert_eq!(detail["items"][0]["statement"]["slug"], json!(slug));

    db.cleanup().await;
}

// ---------------------------------------------------------------- collections: official

#[tokio::test]
async fn official_collections_are_staff_only() {
    let db = TestDb::new().await.expect("database");
    let (alice, _) = register_user(&db).await;
    let (curator, _) = register_user_with_role(&db, "curator").await;
    let (admin, _) = register_user_with_role(&db, "admin").await;

    // A plain user cannot create an official collection (400 — no silent
    // downgrade).
    let (status, resp) = request(
        app(&db).router,
        Method::POST,
        "/api/collections",
        Some(json!({ "title": "Fake official", "is_official": true })),
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{resp}");

    // A curator can.
    let created = create_collection(
        &db,
        &curator,
        json!({ "title": "Official pack", "is_official": true }),
    )
    .await;
    assert_eq!(created["is_official"], json!(true));
    assert_eq!(created["visibility"], json!("public"));
    let slug = created["slug"].as_str().unwrap().to_string();

    // ...and it is visible to EVERYONE (the listing rule — official
    // collections are public by definition).
    let (status, list) =
        request(app(&db).router, Method::GET, "/api/collections", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let slugs: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["slug"].as_str().unwrap())
        .collect();
    assert!(slugs.contains(&slug.as_str()));

    // is_official + explicit private → 400 (the contradiction).
    let (status, resp) = request(
        app(&db).router,
        Method::POST,
        "/api/collections",
        Some(json!({ "title": "Contradiction", "is_official": true, "visibility": "private" })),
        Some(&curator),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{resp}");

    // A plain user cannot PATCH the flag — not even on their own collection.
    let own = create_collection(
        &db,
        &alice,
        json!({ "title": "Alice pack", "slug": "alice-official-attempt" }),
    )
    .await;
    let own_slug = own["slug"].as_str().unwrap().to_string();
    let (status, resp) = request(
        app(&db).router,
        Method::PATCH,
        &format!("/api/collections/{own_slug}"),
        Some(json!({ "is_official": true })),
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{resp}");

    // An admin CAN set the flag on SOMEONE ELSE's collection (the staff
    // endorsement power).
    let (status, updated) = request(
        app(&db).router,
        Method::PATCH,
        &format!("/api/collections/{own_slug}"),
        Some(json!({ "is_official": true })),
        Some(&admin),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["is_official"], json!(true));
    assert_eq!(updated["visibility"], json!("public"));

    // Staff cannot flag a PRIVATE collection they don't own (private ones
    // are invisible to them — 404).
    let priv_created = create_collection(
        &db,
        &alice,
        json!({ "title": "Alice private", "slug": "alice-priv-official", "visibility": "private" }),
    )
    .await;
    let priv_slug = priv_created["slug"].as_str().unwrap().to_string();
    let (status, _) = request(
        app(&db).router,
        Method::PATCH,
        &format!("/api/collections/{priv_slug}"),
        Some(json!({ "is_official": true })),
        Some(&curator),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

#[tokio::test]
async fn official_flag_forces_public_visibility() {
    let db = TestDb::new().await.expect("database");
    let (curator, _) = register_user_with_role(&db, "curator").await;

    // The curator's OWN private collection, flagged official → the
    // visibility flips to public in the same update (the migration-0013
    // CHECK is the backstop; the API forces it).
    let created = create_collection(
        &db,
        &curator,
        json!({ "title": "Private official", "slug": "priv-official", "visibility": "private" }),
    )
    .await;
    assert_eq!(created["visibility"], json!("private"));
    let (status, updated) = request(
        app(&db).router,
        Method::PATCH,
        "/api/collections/priv-official",
        Some(json!({ "is_official": true })),
        Some(&curator),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["is_official"], json!(true));
    assert_eq!(updated["visibility"], json!("public"));

    // Un-flagging keeps the (now public) visibility; the row stays valid
    // under the CHECK either way.
    let (status, updated) = request(
        app(&db).router,
        Method::PATCH,
        "/api/collections/priv-official",
        Some(json!({ "is_official": false })),
        Some(&curator),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["is_official"], json!(false));
    assert_eq!(updated["visibility"], json!("public"));

    db.cleanup().await;
}

// ---------------------------------------------------------------- cross-cutting

#[tokio::test]
async fn statement_deletion_cascades_favourites_and_items_but_not_collections() {
    let db = TestDb::new().await.expect("database");
    let (token, _handle) = register_user(&db).await;

    // The Phase 17 delete rule (draft + zero submissions) vs the toggle's
    // published-only rule: publish → favourite → collect → unpublish →
    // delete (the only API path to a deletable, favourited statement).
    let (slug, id) = create_published_statement(&db, &token, "Cascade target").await;
    assert!(toggle_favourite(&db, &token, &slug).await);
    let created = create_collection(
        &db,
        &token,
        json!({ "title": "Cascade pack", "slug": "cascade-pack" }),
    )
    .await;
    let coll = created["slug"].as_str().unwrap().to_string();
    request(
        app(&db).router,
        Method::POST,
        &format!("/api/collections/{coll}/items"),
        Some(json!({ "statement_id": id })),
        Some(&token),
    )
    .await;

    request(
        app(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/unpublish"),
        None,
        Some(&token),
    )
    .await;
    let (status, _) = request(
        app(&db).router,
        Method::DELETE,
        &format!("/api/author/statements/{slug}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // The CASCADE stance (migration 0013): the statement's favourites and
    // collection items vanish with it...
    let fav_rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM favorites WHERE statement_id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    let item_rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM collection_items WHERE statement_id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(fav_rows, 0);
    assert_eq!(item_rows, 0);

    // ...while the COLLECTION survives (with an empty item list).
    let (status, detail) = request(
        app(&db).router,
        Method::GET,
        &format!("/api/collections/{coll}"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["item_count"], json!(0));
    assert_eq!(detail["items"], json!([]));

    db.cleanup().await;
}

#[tokio::test]
async fn phase26_surfaces_never_leak_hidden_statement_data() {
    let db = TestDb::new().await.expect("database");
    let (token, _handle) = register_user(&db).await;
    let (slug, id) = create_published_statement(&db, &token, "Leak scan").await;
    assert!(toggle_favourite(&db, &token, &slug).await);
    let created = create_collection(
        &db,
        &token,
        json!({ "title": "Leak pack", "slug": "leak-pack" }),
    )
    .await;
    let coll = created["slug"].as_str().unwrap().to_string();
    request(
        app(&db).router,
        Method::POST,
        &format!("/api/collections/{coll}/items"),
        Some(json!({ "statement_id": id })),
        Some(&token),
    )
    .await;

    // The hidden-subtask rule: favourites + collection items surface ONLY
    // the public statement DTO — scan every response body for the
    // author-only shapes (the Phase 25 leak-scan pattern). The needles are
    // JSON-key-shaped (`"hidden":`) so the PUBLIC `hidden_subtask_count`
    // field does not false-positive.
    let banned = [
        "\"statement_md\"",
        "\"evaluator_source\"",
        "\"reference_solutions\"",
        "\"generator_source\"",
        "\"input_text\"",
        "\"expected_output\"",
        "\"hidden\":",
    ];
    for uri in [
        "/api/me/favourites",
        &format!("/api/collections/{coll}"),
        "/api/collections",
    ] {
        let (_, body) = request(app(&db).router, Method::GET, uri, None, Some(&token)).await;
        let text = body.to_string();
        for needle in banned {
            assert!(!text.contains(needle), "{uri} leaks `{needle}`: {text}");
        }
    }

    db.cleanup().await;
}

// ---------------------------------------------------------------- REVIEWER-ADDED
//
// Phase-26 review pins (reviewer, round 1) — the cells the in-phase suite
// left open:
//   * the leak-safe authz ORDER of `update_collection` for a STRANGER
//     touching ONLY the official flag (the two in-phase pinning tests cover
//     owner×official and staff×foreign, but not stranger×{public,private}×
//     is_official-only — the exact interleaving where a field-level 400
//     firing before the visibility check would leak a private collection's
//     existence);
//   * the CLOSED case of the favourites list + the browse filter (the
//     in-phase test `favourites_list_filters_unpublished_and_closed_statements`
//     exercises unpublish/republish only — the `closed_at IS NULL` predicate
//     was untested on both surfaces);
//   * the documented owner-toggle-on-closed asymmetry (scrutiny point (i));
//   * the reorder-visible-set rule's hidden-item half (hidden items keep
//     their positions across a reorder — documented, previously unpinned);
//   * the concurrent-toggle race end-to-end (the UNIQUE constraint is pinned
//     in schema.rs; this pins the HANDLER's race answer: no 500, no
//     duplicates, and the response/state agreement).

/// Close a statement via direct SQL (the moderator close endpoint needs a
/// second admin identity; the column shape is the Phase 18 one — `closed_by`
/// is nullable, closed = `closed_at IS NOT NULL`).
async fn close_statement(db: &TestDb, slug: &str) {
    sqlx::query(
        "UPDATE statements SET closed_at = now(), closed_reason = 'takedown (test)' WHERE slug = $1",
    )
    .bind(slug)
    .execute(&db.pool)
    .await
    .unwrap();
}

/// Reopen a statement via direct SQL (clear the close fields).
async fn reopen_statement(db: &TestDb, slug: &str) {
    sqlx::query("UPDATE statements SET closed_at = NULL, closed_reason = NULL WHERE slug = $1")
        .bind(slug)
        .execute(&db.pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn reviewer_stranger_official_flag_patch_never_leaks_private_existence() {
    let db = TestDb::new().await.expect("database");
    let (alice, _) = register_user(&db).await;
    let (bob, _) = register_user(&db).await;

    let priv_created = create_collection(
        &db,
        &alice,
        json!({ "title": "Priv guard", "slug": "priv-guard", "visibility": "private" }),
    )
    .await;
    let priv_slug = priv_created["slug"].as_str().unwrap().to_string();
    let pub_created = create_collection(
        &db,
        &alice,
        json!({ "title": "Pub guard", "slug": "pub-guard" }),
    )
    .await;
    let pub_slug = pub_created["slug"].as_str().unwrap().to_string();

    // The leak-safe ORDER: the visibility check runs BEFORE any field-level
    // gate. A stranger touching ONLY `is_official` on a PRIVATE collection
    // gets the existence-hiding 404 — never the staff-only 400 (which would
    // prove the collection exists).
    let (status, resp) = request(
        app(&db).router,
        Method::PATCH,
        &format!("/api/collections/{priv_slug}"),
        Some(json!({ "is_official": true })),
        Some(&bob),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{resp}");

    // ...on a PUBLIC collection the stranger gets the 403 (existence is
    // public there) — again NOT the field-level 400.
    let (status, resp) = request(
        app(&db).router,
        Method::PATCH,
        &format!("/api/collections/{pub_slug}"),
        Some(json!({ "is_official": true })),
        Some(&bob),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{resp}");

    // A mixed payload (details + official flag) on the private collection
    // stays a 404 too — no field validation runs before the visibility
    // check for a stranger.
    let (status, _) = request(
        app(&db).router,
        Method::PATCH,
        &format!("/api/collections/{priv_slug}"),
        Some(json!({ "is_official": true, "title": "x" })),
        Some(&bob),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The 404 shape is IDENTICAL to the missing-collection shape (the
    // existence-hiding convention — same pin as the in-phase visibility
    // test, for the mutation path).
    let (_, missing) = request(
        app(&db).router,
        Method::PATCH,
        "/api/collections/no-such-collection",
        Some(json!({ "is_official": true })),
        Some(&bob),
    )
    .await;
    let (_, private) = request(
        app(&db).router,
        Method::PATCH,
        &format!("/api/collections/{priv_slug}"),
        Some(json!({ "is_official": true })),
        Some(&bob),
    )
    .await;
    assert_eq!(missing["error"], private["error"]);

    db.cleanup().await;
}

#[tokio::test]
async fn reviewer_closed_statements_leave_the_favourites_list_and_filter() {
    let db = TestDb::new().await.expect("database");
    let (token, _handle) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &token, "Fav closed scope").await;
    assert!(toggle_favourite(&db, &token, &slug).await);

    // Closed (the Phase 18 takedown) → the favourite leaves BOTH personal
    // surfaces: the favourites list AND the browse filter (the
    // `closed_at IS NULL` predicate — the in-phase suite only exercised
    // unpublish/republish).
    close_statement(&db, &slug).await;

    let (_, list) = request(
        app(&db).router,
        Method::GET,
        "/api/me/favourites",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(list["total"], json!(0));
    assert_eq!(list["items"], json!([]));

    let (_, filtered) = request(
        app(&db).router,
        Method::GET,
        "/api/statements?favourited=true",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(filtered["total"], json!(0));
    assert_eq!(filtered["items"], json!([]));

    // The favourite ROW survives (only the visibility filter moves) —
    // reopening brings it back on both surfaces (the COUNT/items agreement
    // rides along: total == items.len() on both pages).
    let rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM favorites WHERE user_id = (SELECT id FROM users WHERE handle = $1)",
    )
    .bind(&_handle)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(rows, 1, "the favourite row must survive a takedown");

    reopen_statement(&db, &slug).await;
    let (_, list) = request(
        app(&db).router,
        Method::GET,
        "/api/me/favourites",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(list["total"], json!(1));
    assert_eq!(list["items"].as_array().unwrap().len(), 1);

    let (_, filtered) = request(
        app(&db).router,
        Method::GET,
        "/api/statements?favourited=true",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(filtered["total"], json!(1));
    assert_eq!(filtered["items"].as_array().unwrap().len(), 1);

    db.cleanup().await;
}

#[tokio::test]
async fn reviewer_owner_can_favourite_their_own_closed_statement() {
    let db = TestDb::new().await.expect("database");
    let (alice, _) = register_user(&db).await;
    let (bob, _) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &alice, "Closed owner fav").await;

    // The documented asymmetry (scrutiny point (i)): a closed statement
    // keeps `status = 'published'`, so its OWNER can still toggle from the
    // owner-only detail page — the list/browse surfaces filter closed out
    // anyway (pinned by the reviewer's closed-scope test above).
    close_statement(&db, &slug).await;

    // The owner still sees the detail (Phase 18 owner access).
    let (status, _) = request(
        app(&db).router,
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // The owner's toggle works on the closed statement.
    assert!(toggle_favourite(&db, &alice, &slug).await);

    // A stranger still gets the Phase 18 404 (closed → existence hidden).
    let (status, _) = request(
        app(&db).router,
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        Some(&bob),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // ...and the favourite never surfaces on the caller's list (closed).
    let (_, list) = request(
        app(&db).router,
        Method::GET,
        "/api/me/favourites",
        None,
        Some(&alice),
    )
    .await;
    assert_eq!(list["total"], json!(0));

    db.cleanup().await;
}

#[tokio::test]
async fn reviewer_reorder_preserves_hidden_item_positions() {
    let db = TestDb::new().await.expect("database");
    let (alice, _) = register_user(&db).await;
    let (_slug_a, id_a) = create_published_statement(&db, &alice, "Reorder A").await;
    let (slug_b, id_b) = create_published_statement(&db, &alice, "Reorder B").await;
    let (_slug_c, id_c) = create_published_statement(&db, &alice, "Reorder C").await;

    let created = create_collection(
        &db,
        &alice,
        json!({ "title": "Reorder pack", "slug": "reorder-pack" }),
    )
    .await;
    let coll = created["slug"].as_str().unwrap().to_string();
    for id in [id_a, id_b, id_c] {
        let (status, _) = request(
            app(&db).router,
            Method::POST,
            &format!("/api/collections/{coll}/items"),
            Some(json!({ "statement_id": id })),
            Some(&alice),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }

    // Unpublish B (the owner path) → B's item row survives but leaves the
    // VISIBLE set; the reorder must operate on [A, C] only.
    let (status, _) = request(
        app(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug_b}/unpublish"),
        None,
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Reorder the visible set [C, A] → C=0, A=1; B (hidden) KEEPS its
    // position (1) untouched — the documented gap-allowing behaviour.
    let (status, detail) = request(
        app(&db).router,
        Method::PUT,
        &format!("/api/collections/{coll}/items/order"),
        Some(json!({ "statement_ids": [id_c, id_a] })),
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["items"][0]["statement"]["slug"], json!("reorder-c"));
    assert_eq!(detail["items"][0]["position"], json!(0));
    assert_eq!(detail["items"][1]["statement"]["slug"], json!("reorder-a"));
    assert_eq!(detail["items"][1]["position"], json!(1));

    let hidden_position: Option<i32> = sqlx::query_scalar(
        "SELECT position FROM collection_items WHERE collection_id = (SELECT id FROM collections WHERE slug = $1) AND statement_id = $2",
    )
    .bind(&coll)
    .bind(id_b)
    .fetch_optional(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        hidden_position,
        Some(1),
        "the hidden item must keep its position across a reorder"
    );

    // Republish B → it reappears (item_count 3); its position is still the
    // preserved one (the exact interleave among position ties is the
    // (position, id) tiebreak — not asserted here).
    let (status, _) = request(
        app(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug_b}/publish"),
        None,
        Some(&alice),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, detail) = request(
        app(&db).router,
        Method::GET,
        &format!("/api/collections/{coll}"),
        None,
        Some(&alice),
    )
    .await;
    assert_eq!(detail["item_count"], json!(3));
    let slugs: Vec<&str> = detail["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["statement"]["slug"].as_str().unwrap())
        .collect();
    assert_eq!(slugs.len(), 3);
    assert!(slugs.contains(&"reorder-b"));

    db.cleanup().await;
}

#[tokio::test]
async fn reviewer_concurrent_favourite_toggles_never_500_and_never_duplicate() {
    let db = TestDb::new().await.expect("database");
    let (token, _handle) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &token, "Race toggle").await;

    // Two toggles racing from the SAME initial state (not favourited).
    // The documented race answers (favourites.rs): a lost INSERT race means
    // "already favourited" → true; the DELETE path only fires on a seen
    // row. Whatever the interleaving, both calls answer 200, the UNIQUE
    // constraint holds (0 or 1 rows — never 2), and the responses agree
    // with the final state: both-true ⇒ 1 row; either-false ⇒ 0 rows.
    let uri = format!("/api/statements/{slug}/favourite");
    let (r1, r2) = tokio::join!(
        request(app(&db).router, Method::POST, &uri, None, Some(&token)),
        request(app(&db).router, Method::POST, &uri, None, Some(&token)),
    );
    assert_eq!(r1.0, StatusCode::OK, "{:?}", r1.1);
    assert_eq!(r2.0, StatusCode::OK, "{:?}", r2.1);
    let s1 = r1.1["is_favourited"].as_bool().unwrap();
    let s2 = r2.1["is_favourited"].as_bool().unwrap();

    let rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM favorites WHERE user_id = (SELECT id FROM users WHERE handle = $1)",
    )
    .bind(&_handle)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(
        rows <= 1,
        "the UNIQUE (user, statement) invariant must hold under the race (got {rows} rows)"
    );
    if s1 && s2 {
        assert_eq!(rows, 1, "both-true must leave exactly one favourite row");
    } else {
        assert_eq!(
            rows, 0,
            "an answered-false toggle must have removed the row"
        );
    }

    db.cleanup().await;
}

// Phase-26 review fixes (round 1, findings 1 + 2) — the pinning tests.

/// Finding 1 (the existence oracle): `toggle_favourite`'s published-only
/// lookup would let any authenticated user probe CLOSED-statement existence
/// (200 vs 404) while the detail endpoint hides closed existence from
/// non-owners (Phase 18). The fix applies the same rule: closed + non-owner
/// → the SAME 404 shape as a missing statement. The owner path (the
/// reviewer's `reviewer_owner_can_favourite_their_own_closed_statement`) and
/// every open statement stay unaffected.
#[tokio::test]
async fn favourite_toggle_closed_statement_404s_for_non_owners() {
    let db = TestDb::new().await.expect("database");
    let (alice, _) = register_user(&db).await;
    let (bob, _) = register_user(&db).await;
    let (slug, _id) = create_published_statement(&db, &alice, "Closed oracle").await;
    close_statement(&db, &slug).await;

    // A stranger's toggle → 404, in the SAME shape as a missing statement
    // (identical error body — no oracle, no existence leak).
    let (status, resp) = request(
        app(&db).router,
        Method::POST,
        &format!("/api/statements/{slug}/favourite"),
        None,
        Some(&bob),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{resp}");
    let (missing_status, missing_body) = request(
        app(&db).router,
        Method::POST,
        "/api/statements/no-such-statement/favourite",
        None,
        Some(&bob),
    )
    .await;
    assert_eq!(missing_status, StatusCode::NOT_FOUND);
    assert_eq!(
        resp["error"], missing_body["error"],
        "the closed-statement 404 must be shape-identical to the missing-statement 404"
    );

    // No favourite row was created by the probe.
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM favorites WHERE statement_id = (SELECT id FROM statements WHERE slug = $1)")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);

    // The OWNER's toggle still works (the Phase 18 owner access — the
    // reviewer's pin covers the full owner path; this re-pins it next to
    // the stranger cell).
    assert!(toggle_favourite(&db, &alice, &slug).await);

    // ...and an OPEN statement is unaffected for everyone (the published
    // rule alone).
    let (open_slug, _open_id) = create_published_statement(&db, &bob, "Open control").await;
    assert!(toggle_favourite(&db, &bob, &open_slug).await);
    assert!(!toggle_favourite(&db, &bob, &open_slug).await);

    db.cleanup().await;
}

/// Finding 2 (the slug cap): the `-2`..`-500` collision suffix can push an
/// auto-generated slug past the 64-char cap the explicit path enforces —
/// the fix truncates the candidate to the cap before the uniqueness check.
/// Pinned cheaply: two collections sharing a long title (a 63-char slug
/// base — the suffixed candidate would be 65 WITHOUT the fix) — the second
/// one's slug carries the suffix but stays within the cap + the charset.
#[tokio::test]
async fn auto_generated_collection_slug_stays_within_the_cap() {
    let db = TestDb::new().await.expect("database");
    let (token, _handle) = register_user(&db).await;

    // A title whose slug base is 63 chars — the suffixed candidate
    // ("{base}-2") would be 65 WITHOUT the truncation fix.
    let long_title = "a".repeat(63);
    let first = create_collection(&db, &token, json!({ "title": long_title })).await;
    let first_slug = first["slug"].as_str().unwrap().to_string();
    assert_eq!(
        first_slug.len(),
        63,
        "the unsuffixed base stays as generated"
    );

    let second = create_collection(&db, &token, json!({ "title": long_title })).await;
    let second_slug = second["slug"].as_str().unwrap().to_string();
    assert!(
        second_slug.chars().count() <= 64,
        "the auto slug must respect the 64-char cap: {second_slug}"
    );
    assert!(
        second_slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
        "the auto slug must stay within the charset rule: {second_slug}"
    );
    assert_ne!(first_slug, second_slug, "the collision must be resolved");

    db.cleanup().await;
}
