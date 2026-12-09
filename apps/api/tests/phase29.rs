//! Phase 29 integration tests: leaderboards.
//!
//! Covers the acceptance bar:
//!   * the per-statement board — top N by BEST (DESC), the
//!     earliest-achieved tie-break (ASC), the `?limit=` bound (400s),
//!     the "your rank" row (authenticated; `null` for anonymous AND for
//!     the unscored), the `is_you` highlight, and the LEAK PIN (the row
//!     key set carries no user id / email);
//!   * the opt-out rule — opted-out users are EXCLUDED from the public
//!     rows; the caller ALWAYS sees their own standing via `you` (self
//!     view, even opted out); ADMINS see everyone; ranks never move
//!     (opt-out only hides rows — the rank gap is documented); the
//!     PATCH /me round-trip;
//!   * the global board — the DOCUMENTED formula (the sum of the user's
//!     per-statement bests across PUBLISHED + OPEN statements only:
//!     closed/unpublished scores never count; attempted-only sum — users
//!     without a counted best are absent), the earliest-best tie-break,
//!     opt-out exclusion, "your rank", the leak pin;
//!   * the statement-visibility gate — the board follows the statement's
//!     own rule (published → everyone; closed → owner only; draft → 404).
//!
//! The score rows are seeded with direct SQL (the worker's `upsert_score`
//! best/latest tracking is pinned by apps/worker/tests/leaderboard.rs —
//! the same "seed the outcome, test the surface" stance as the curation
//! tests).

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
    // No queue involved in any Phase 29 endpoint — an empty redis_url keeps
    // the config valid; nothing enqueues.
    let config = Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: TEST_SECRET.to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        redis_url: String::new(),
        redis_queue: "prepass:judge:test-phase29".to_string(),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-phase29-test-{}", Uuid::new_v4()))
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

/// Promote a user to admin (direct SQL — the role machinery itself is
/// covered by the auth tests).
async fn promote_admin(db: &TestDb, user_id: Uuid) {
    sqlx::query("UPDATE users SET role = 'admin' WHERE id = $1")
        .bind(user_id)
        .execute(&db.pool)
        .await
        .unwrap();
}

/// Seed a statement directly (the lifecycle itself is covered by the
/// statements tests — the board tests only need the visibility states).
async fn seed_statement(db: &TestDb, author_id: Uuid, status: &str, closed: bool) -> Uuid {
    let slug = format!("lb-{}", &Uuid::new_v4().simple().to_string()[..12]);
    sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, category, status, \
                                  author_id, closed_at) \
         VALUES ($1, 'LB', 'lb', 'python', 'stdin', 'user_uploaded', $2::statement_status, $3, \
                 CASE WHEN $4 THEN now() END) \
         RETURNING id",
    )
    .bind(&slug)
    .bind(status)
    .bind(author_id)
    .bind(closed)
    .fetch_one(&db.pool)
    .await
    .expect("seed statement")
}

/// Seed a scores row with EXPLICIT best/latest values + timestamps (the
/// worker's upsert path is pinned by the worker tests; the boards read
/// these columns).
async fn seed_score(
    db: &TestDb,
    user_id: Uuid,
    statement_id: Uuid,
    best: f64,
    best_at: &str,
    latest: f64,
    latest_at: &str,
) {
    let best_at = chrono::DateTime::parse_from_rfc3339(best_at)
        .expect("parse best_at")
        .with_timezone(&chrono::Utc);
    let latest_at = chrono::DateTime::parse_from_rfc3339(latest_at)
        .expect("parse latest_at")
        .with_timezone(&chrono::Utc);
    sqlx::query(
        "INSERT INTO scores (user_id, statement_id, best_score, best_achieved_at, \
                              latest_score, latest_achieved_at) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(user_id)
    .bind(statement_id)
    .bind(best)
    .bind(best_at)
    .bind(latest)
    .bind(latest_at)
    .execute(&db.pool)
    .await
    .expect("seed score");
}

fn board_uri(slug: &str) -> String {
    format!("/api/statements/{slug}/leaderboard")
}

/// The pinned per-statement entry key set (the leak rule: rank/handle/
/// role/scores/timestamp/is_you ONLY — no user id, no email).
fn assert_entry_keys(entry: &Value) {
    let mut keys: Vec<&str> = entry
        .as_object()
        .expect("entry is an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "best_achieved_at",
            "best_score",
            "handle",
            "is_you",
            "latest_score",
            "rank",
            "role"
        ],
        "the board entry must carry ONLY the public surface (leak rule)"
    );
}

fn assert_global_entry_keys(entry: &Value) {
    let mut keys: Vec<&str> = entry
        .as_object()
        .expect("entry is an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "handle",
            "is_you",
            "rank",
            "role",
            "statements_scored",
            "total"
        ],
        "the global board entry must carry ONLY the public surface (leak rule)"
    );
}

// ---------------------------------------------------------------- per-statement board

#[tokio::test]
async fn statement_board_orders_by_best_then_earliest_achieved() {
    let db = TestDb::new().await.expect("test db");
    let (_t_a, alice, alice_id) = register_user(&db).await;
    let (_t_b, bob, bob_id) = register_user(&db).await;
    let (_t_c, carol, carol_id) = register_user(&db).await;
    let stmt = seed_statement(&db, alice_id, "published", false).await;

    // alice and bob TIE on best (100) — bob achieved EARLIER, so bob ranks
    // first (the spec's earliest-achieved tie-break). carol trails on best.
    seed_score(
        &db,
        alice_id,
        stmt,
        100.0,
        "2026-06-02T00:00:00Z",
        90.0,
        "2026-06-02T00:00:00Z",
    )
    .await;
    seed_score(
        &db,
        bob_id,
        stmt,
        100.0,
        "2026-06-01T00:00:00Z",
        100.0,
        "2026-06-01T00:00:00Z",
    )
    .await;
    seed_score(
        &db,
        carol_id,
        stmt,
        80.0,
        "2026-06-03T00:00:00Z",
        80.0,
        "2026-06-03T00:00:00Z",
    )
    .await;

    // Anonymous: the public board, no rank row.
    let (status, body) = request(
        app(&db),
        Method::GET,
        &board_uri(&slug_of(&db, stmt).await),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0]["handle"], bob, "the earlier best wins the tie");
    assert_eq!(entries[0]["rank"], 1);
    assert_eq!(entries[1]["handle"], alice);
    assert_eq!(entries[1]["rank"], 2);
    assert_eq!(entries[2]["handle"], carol);
    assert_eq!(entries[2]["rank"], 3);
    assert!(body["you"].is_null(), "anonymous callers get no rank row");
    assert_eq!(body["participants"], 3);
    for entry in entries {
        assert_entry_keys(entry);
        assert!(!entry["is_you"].as_bool().unwrap());
        assert!(entry["best_achieved_at"]
            .as_str()
            .unwrap()
            .contains("2026-06"));
    }
    // The best/latest values ride the row.
    assert_eq!(entries[0]["best_score"], 100.0);
    assert_eq!(entries[0]["latest_score"], 100.0);
    assert_eq!(entries[2]["best_score"], 80.0);
    db.cleanup().await;
}

#[tokio::test]
async fn statement_board_limit_bounds_and_your_rank() {
    let db = TestDb::new().await.expect("test db");
    let (_, _author, author_id) = register_user(&db).await;
    let stmt = seed_statement(&db, author_id, "published", false).await;
    let slug = slug_of(&db, stmt).await;

    // Five users: scores 100, 90, 80, 70, 60.
    let mut users = Vec::new();
    for best in [100.0, 90.0, 80.0, 70.0, 60.0] {
        let (token, handle, id) = register_user(&db).await;
        seed_score(
            &db,
            id,
            stmt,
            best,
            "2026-06-01T00:00:00Z",
            best,
            "2026-06-01T00:00:00Z",
        )
        .await;
        users.push((token, handle, id, best));
    }
    let (third_token, third_handle, _, _) = users[2].clone();

    // limit=2 → top 2 only.
    let (status, body) = request(
        app(&db),
        Method::GET,
        &format!("{}?limit=2", board_uri(&slug)),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["entries"].as_array().unwrap().len(), 2);
    assert_eq!(
        body["participants"], 5,
        "participants counts the FULL population"
    );

    // The caller OUTSIDE the top N still gets their rank row (the self
    // view is independent of the top-N window).
    let (status, body) = request(
        app(&db),
        Method::GET,
        &board_uri(&slug),
        None,
        Some(&third_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(
        body["entries"].as_array().unwrap().len(),
        5,
        "every user fits inside the default limit of 10"
    );
    assert!(body["you"].is_object());
    assert_eq!(body["you"]["rank"], 3);
    assert_eq!(body["you"]["best_score"], 80.0);
    assert_eq!(body["you"]["opted_out"], false);

    // The `is_you` flag highlights the caller's row when they ARE on it.
    let you_row = body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["handle"] == third_handle)
        .expect("the caller's row rides the entries");
    assert!(you_row["is_you"].as_bool().unwrap());

    // limit bounds: 0 / 51 / non-numeric → 400.
    for bad in ["0", "51", "abc"] {
        let (status, _) = request(
            app(&db),
            Method::GET,
            &format!("{}?limit={bad}", board_uri(&slug)),
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "limit={bad} must 400");
    }
    // limit=50 (the cap) is fine.
    let (status, _) = request(
        app(&db),
        Method::GET,
        &format!("{}?limit=50", board_uri(&slug)),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // An authenticated user WITHOUT a score: you = null (nothing to rank).
    let (fresh_token, _fresh_handle, _fresh_id) = register_user(&db).await;
    let (status, body) = request(
        app(&db),
        Method::GET,
        &board_uri(&slug),
        None,
        Some(&fresh_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert!(body["you"].is_null(), "the unscored caller has no rank row");
    db.cleanup().await;
}

#[tokio::test]
async fn statement_board_opt_out_excludes_public_rows_but_never_the_self_view() {
    let db = TestDb::new().await.expect("test db");
    let (_, _author, author_id) = register_user(&db).await;
    let stmt = seed_statement(&db, author_id, "published", false).await;
    let slug = slug_of(&db, stmt).await;

    let (_alice_token, alice, alice_id) = register_user(&db).await;
    let (bob_token, bob, bob_id) = register_user(&db).await;
    let (carol_token, carol, carol_id) = register_user(&db).await;
    let (admin_token, _admin, admin_id) = register_user(&db).await;
    promote_admin(&db, admin_id).await;

    // Scores: alice 100, bob 95, carol 90.
    seed_score(
        &db,
        alice_id,
        stmt,
        100.0,
        "2026-06-01T00:00:00Z",
        100.0,
        "2026-06-01T00:00:00Z",
    )
    .await;
    seed_score(
        &db,
        bob_id,
        stmt,
        95.0,
        "2026-06-01T00:00:00Z",
        95.0,
        "2026-06-01T00:00:00Z",
    )
    .await;
    seed_score(
        &db,
        carol_id,
        stmt,
        90.0,
        "2026-06-01T00:00:00Z",
        90.0,
        "2026-06-01T00:00:00Z",
    )
    .await;

    // Bob opts out (the PATCH /me round-trip — the setting rides the
    // response AND /api/me).
    let (status, body) = request(
        app(&db),
        Method::PATCH,
        "/api/me",
        Some(json!({ "leaderboard_opt_out": true })),
        Some(&bob_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(
        body["leaderboard_opt_out"], true,
        "the PATCH response carries the setting"
    );
    let (status, body) = request(app(&db), Method::GET, "/api/me", None, Some(&bob_token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["leaderboard_opt_out"], true,
        "/api/me round-trips the setting"
    );

    // Anonymous: bob is EXCLUDED; the ranks never move (alice 1, bob 2 —
    // hidden, carol 3 — the documented rank gap).
    let (status, body) = request(app(&db), Method::GET, &board_uri(&slug), None, None).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(
        entries.len(),
        2,
        "the opted-out user is excluded from the public rows"
    );
    assert_eq!(entries[0]["handle"], alice);
    assert_eq!(entries[0]["rank"], 1);
    assert_eq!(entries[1]["handle"], carol);
    assert_eq!(
        entries[1]["rank"], 3,
        "ranks are population-based — the gap is documented"
    );
    assert_eq!(
        body["participants"], 3,
        "participants counts the full population"
    );

    // SELF VIEW: bob still sees his OWN row (flagged is_you) + his
    // standing (rank 2) with the opted-out flag — his own data, even
    // while hidden from everyone else (the documented recommendation).
    let (status, body) = request(
        app(&db),
        Method::GET,
        &board_uri(&slug),
        None,
        Some(&bob_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3, "bob's own view adds his hidden row back");
    let bob_row = entries
        .iter()
        .find(|e| e["handle"] == bob)
        .expect("bob's own row rides his self view");
    assert!(
        bob_row["is_you"].as_bool().unwrap(),
        "his own row is flagged"
    );
    assert_eq!(bob_row["rank"], 2);
    assert_eq!(body["you"]["rank"], 2);
    assert_eq!(body["you"]["best_score"], 95.0);
    assert_eq!(
        body["you"]["opted_out"], true,
        "the UI explains the hidden row"
    );

    // ADMIN VIEW: admins see everyone — bob rides the entries.
    let (status, body) = request(
        app(&db),
        Method::GET,
        &board_uri(&slug),
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3, "admins see the opted-out user");
    assert!(entries
        .iter()
        .any(|e| e["handle"] == bob && e["is_you"] == false));

    // Toggling back: carol opts out, then back in — the boards follow.
    let (status, _) = request(
        app(&db),
        Method::PATCH,
        "/api/me",
        Some(json!({ "leaderboard_opt_out": true })),
        Some(&carol_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = request(app(&db), Method::GET, &board_uri(&slug), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["entries"].as_array().unwrap().len(),
        1,
        "carol hidden after opting out"
    );
    let (status, _) = request(
        app(&db),
        Method::PATCH,
        "/api/me",
        Some(json!({ "leaderboard_opt_out": false })),
        Some(&carol_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = request(app(&db), Method::GET, &board_uri(&slug), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["entries"].as_array().unwrap().len(),
        2,
        "carol visible again"
    );
    db.cleanup().await;
}

#[tokio::test]
async fn statement_board_follows_the_statement_visibility_rule() {
    let db = TestDb::new().await.expect("test db");
    let (author_token, _author, author_id) = register_user(&db).await;
    let (stranger_token, _stranger, _stranger_id) = register_user(&db).await;

    // Published → everyone (incl. anonymous).
    let open = seed_statement(&db, author_id, "published", false).await;
    seed_score(
        &db,
        author_id,
        open,
        100.0,
        "2026-06-01T00:00:00Z",
        100.0,
        "2026-06-01T00:00:00Z",
    )
    .await;
    let (status, _) = request(
        app(&db),
        Method::GET,
        &board_uri(&slug_of(&db, open).await),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "published boards are public");

    // Draft → 404 for EVERYONE (the author reads drafts via the author
    // endpoints — the board follows the statement's own rule).
    let draft = seed_statement(&db, author_id, "draft", false).await;
    let (status, _) = request(
        app(&db),
        Method::GET,
        &board_uri(&slug_of(&db, draft).await),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "draft boards are hidden");
    let (status, _) = request(
        app(&db),
        Method::GET,
        &board_uri(&slug_of(&db, draft).await),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Closed → the owner only (the Phase 18 close rule).
    let closed = seed_statement(&db, author_id, "published", true).await;
    seed_score(
        &db,
        author_id,
        closed,
        100.0,
        "2026-06-01T00:00:00Z",
        100.0,
        "2026-06-01T00:00:00Z",
    )
    .await;
    let closed_slug = slug_of(&db, closed).await;
    let (status, _) = request(app(&db), Method::GET, &board_uri(&closed_slug), None, None).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "closed boards hide from anonymous"
    );
    let (status, _) = request(
        app(&db),
        Method::GET,
        &board_uri(&closed_slug),
        None,
        Some(&stranger_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "closed boards hide from strangers"
    );
    let (status, body) = request(
        app(&db),
        Method::GET,
        &board_uri(&closed_slug),
        None,
        Some(&author_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the owner keeps their closed statement's board"
    );
    assert!(!body["entries"].as_array().unwrap().is_empty());
    db.cleanup().await;
}

// ---------------------------------------------------------------- global board

#[tokio::test]
async fn global_board_sums_per_statement_bests_over_published_open_statements() {
    let db = TestDb::new().await.expect("test db");
    let (_, _author, author_id) = register_user(&db).await;

    // The statement landscape: two published+open (counted), one published
    // but CLOSED (taken down — never counts), one DRAFT (never counts).
    let s1 = seed_statement(&db, author_id, "published", false).await;
    let s2 = seed_statement(&db, author_id, "published", false).await;
    let s_closed = seed_statement(&db, author_id, "published", true).await;
    let s_draft = seed_statement(&db, author_id, "draft", false).await;

    let (alice_token, alice, alice_id) = register_user(&db).await;
    let (bob_token, bob, bob_id) = register_user(&db).await;
    let (_carol_token, _carol, carol_id) = register_user(&db).await;

    // alice: 100 + 50 on the counted statements = 150; her 80 on the
    // CLOSED statement and 20 on the DRAFT never count.
    seed_score(
        &db,
        alice_id,
        s1,
        100.0,
        "2026-06-01T00:00:00Z",
        100.0,
        "2026-06-01T00:00:00Z",
    )
    .await;
    seed_score(
        &db,
        alice_id,
        s2,
        50.0,
        "2026-06-02T00:00:00Z",
        50.0,
        "2026-06-02T00:00:00Z",
    )
    .await;
    seed_score(
        &db,
        alice_id,
        s_closed,
        80.0,
        "2026-06-03T00:00:00Z",
        80.0,
        "2026-06-03T00:00:00Z",
    )
    .await;
    seed_score(
        &db,
        alice_id,
        s_draft,
        20.0,
        "2026-06-04T00:00:00Z",
        20.0,
        "2026-06-04T00:00:00Z",
    )
    .await;
    // bob: 90 counted; his 100 on the DRAFT never counts.
    seed_score(
        &db,
        bob_id,
        s1,
        90.0,
        "2026-06-01T00:00:00Z",
        90.0,
        "2026-06-01T00:00:00Z",
    )
    .await;
    seed_score(
        &db,
        bob_id,
        s_draft,
        100.0,
        "2026-06-02T00:00:00Z",
        100.0,
        "2026-06-02T00:00:00Z",
    )
    .await;
    // carol: ONLY a score on the closed statement → absent (no counted
    // best — the attempted-only sum never shows zero rows).
    seed_score(
        &db,
        carol_id,
        s_closed,
        99.0,
        "2026-06-01T00:00:00Z",
        99.0,
        "2026-06-01T00:00:00Z",
    )
    .await;

    // Anonymous: alice 150 first, bob 90 second, carol absent.
    let (status, body) = request(app(&db), Method::GET, "/api/leaderboards", None, None).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "carol (no counted best) is absent");
    assert_eq!(entries[0]["handle"], alice);
    assert_eq!(entries[0]["rank"], 1);
    assert_eq!(
        entries[0]["total"], 150.0,
        "the sum spans ONLY published+open statements"
    );
    assert_eq!(entries[0]["statements_scored"], 2);
    assert_eq!(entries[1]["handle"], bob);
    assert_eq!(entries[1]["rank"], 2);
    assert_eq!(entries[1]["total"], 90.0, "the draft's 100 never counts");
    assert_eq!(entries[1]["statements_scored"], 1);
    assert!(body["you"].is_null());
    assert_eq!(body["participants"], 2);
    for entry in entries {
        assert_global_entry_keys(entry);
    }

    // "Your rank": alice sees rank 1 + her total.
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/leaderboards",
        None,
        Some(&alice_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["you"]["rank"], 1);
    assert_eq!(body["you"]["total"], 150.0);
    assert_eq!(body["you"]["statements_scored"], 2);
    assert_eq!(body["you"]["opted_out"], false);
    assert!(
        body["entries"].as_array().unwrap()[0]["is_you"]
            .as_bool()
            .unwrap(),
        "alice's row is highlighted"
    );

    // Opt-out: bob excluded from the public board; his self view + the
    // admin view keep him.
    let (status, _) = request(
        app(&db),
        Method::PATCH,
        "/api/me",
        Some(json!({ "leaderboard_opt_out": true })),
        Some(&bob_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = request(app(&db), Method::GET, "/api/leaderboards", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "the opted-out user is excluded");
    assert_eq!(entries[0]["handle"], alice);

    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/leaderboards",
        None,
        Some(&bob_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(
        body["you"]["rank"], 2,
        "bob's true rank (the gap is documented)"
    );
    assert_eq!(body["you"]["total"], 90.0);
    assert_eq!(body["you"]["opted_out"], true);

    let (admin_token, _admin, admin_id) = register_user(&db).await;
    promote_admin(&db, admin_id).await;
    let (status, body) = request(
        app(&db),
        Method::GET,
        "/api/leaderboards",
        None,
        Some(&admin_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["entries"].as_array().unwrap().len(),
        2,
        "admins see everyone"
    );
    db.cleanup().await;
}

#[tokio::test]
async fn global_board_tie_breaks_on_the_earliest_best() {
    let db = TestDb::new().await.expect("test db");
    let (_, _author, author_id) = register_user(&db).await;
    let s1 = seed_statement(&db, author_id, "published", false).await;
    let s2 = seed_statement(&db, author_id, "published", false).await;

    let (_, dave, dave_id) = register_user(&db).await;
    let (_, erin, erin_id) = register_user(&db).await;

    // Both total 150 (100 + 50). dave's FIRST best was achieved earlier →
    // dave ranks first (the documented global tie-break).
    seed_score(
        &db,
        dave_id,
        s1,
        100.0,
        "2026-05-01T00:00:00Z",
        100.0,
        "2026-05-01T00:00:00Z",
    )
    .await;
    seed_score(
        &db,
        dave_id,
        s2,
        50.0,
        "2026-05-02T00:00:00Z",
        50.0,
        "2026-05-02T00:00:00Z",
    )
    .await;
    seed_score(
        &db,
        erin_id,
        s1,
        100.0,
        "2026-06-01T00:00:00Z",
        100.0,
        "2026-06-01T00:00:00Z",
    )
    .await;
    seed_score(
        &db,
        erin_id,
        s2,
        50.0,
        "2026-06-02T00:00:00Z",
        50.0,
        "2026-06-02T00:00:00Z",
    )
    .await;

    let (status, body) = request(app(&db), Method::GET, "/api/leaderboards", None, None).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["handle"], dave, "the earlier best wins the tie");
    assert_eq!(entries[0]["total"], 150.0);
    assert_eq!(entries[1]["handle"], erin);
    db.cleanup().await;
}

#[tokio::test]
async fn register_and_me_carry_the_opt_out_default() {
    let db = TestDb::new().await.expect("test db");
    let (token, _handle, _id) = register_user(&db).await;
    let (status, body) = request(app(&db), Method::GET, "/api/me", None, Some(&token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["leaderboard_opt_out"], false,
        "new accounts default to NOT opted out (public by default)"
    );
    db.cleanup().await;
}

// ---------------------------------------------------------------- tiny helpers

/// Resolve a statement's slug (the seeds generate unique slugs).
async fn slug_of(db: &TestDb, statement_id: Uuid) -> String {
    sqlx::query_scalar("SELECT slug FROM statements WHERE id = $1")
        .bind(statement_id)
        .fetch_one(&db.pool)
        .await
        .expect("read slug")
}
