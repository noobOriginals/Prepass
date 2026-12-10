//! Phase 32 integration tests: contests — standings & rules.
//!
//! Covers the acceptance bar (AGENTS.md §4 Phase 32):
//!   * standings correctness over seeded submissions — the Phase 30
//!     aggregation shape (latest-run-per-submission, MAX-per-problem,
//!     ties → earliest); user total = the SUM of the per-problem bests;
//!     the cross-user tie-break (total DESC → first_best ASC → handle);
//!     the caller's rank; out-of-window exclusions (the tagging-race case:
//!     a tagged submission OUTSIDE the window is EXCLUDED at compute
//!     time); untagged / other-contest decoys never count; a taken-down
//!     problem's bests stop counting (the compute-time takedown rule);
//!   * the CLOSED-interval window (`starts_at <= submitted_at <= ends_at` —
//!     the boundary timestamps count, one-second-outside never does);
//!   * the live/final states — a published contest before `ends_at` →
//!     LIVE; after `ends_at` → FINAL (the LAZY auto-finish: computed on
//!     read; the status stays `published` — NO flip, NO worker job);
//!     finished/cancelled → FINAL; draft → the empty board;
//!   * visibility — public contest → public standings (anonymous included);
//!     private → creator/admin only (404 for others — existence hidden);
//!   * opt-out — the Phase 29 pattern on the contest board (excluded from
//!     other callers' rows; self/admin views; ranks never move;
//!     participants counts the full population);
//!   * the F1 carry-over — the status guards: a concurrent transition
//!     landing between a mutation's load-check and its write is now BLOCKED
//!     (the lock-held race below: the guarded UPDATE re-evaluates the
//!     status guard after the transition commits → 0 rows → the 409).
//!
//! The standings are computed LIVE over the window (no stored snapshot),
//! so these tests seed `submissions` + `judge_runs` directly and read the
//! board through `GET /api/contests/{slug}/standings`.

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use chrono::{DateTime, Duration, Utc};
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
        redis_url: std::env::var("REDIS_URL").unwrap_or_default(),
        redis_queue: format!("prepass:judge:test-phase32-{}", Uuid::new_v4().simple()),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-phase32-test-{}", Uuid::new_v4()))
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
/// phase31 pattern; the opt-out/admin-view tests need an admin caller).
async fn register_admin(db: &TestDb) -> (String, Uuid) {
    let (_token, id, _handle) = register_user(db).await;
    sqlx::query("UPDATE users SET role = 'admin' WHERE id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap();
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

/// Seed a statement directly (the lifecycle itself is covered elsewhere —
/// the standings tests only need the visibility states).
async fn seed_statement(
    db: &TestDb,
    author_id: Uuid,
    status: &str,
    closed: bool,
) -> (Uuid, String) {
    let slug = format!("p32-{}", &Uuid::new_v4().simple().to_string()[..12]);
    let title = format!("P32 {}", &Uuid::new_v4().simple().to_string()[..8]);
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
    let moment = Utc::now() + Duration::hours(offset_hours);
    moment.to_rfc3339()
}

/// Create a contest through the API with the given window offsets (hours
/// from now). `extra` merges over the base body. Returns (status, body).
async fn create_contest(
    db: &TestDb,
    token: &str,
    starts_offset: i64,
    ends_offset: i64,
    extra: Value,
) -> (StatusCode, Value) {
    let mut body = json!({
        "title": format!("P32 contest {}", &Uuid::new_v4().simple().to_string()[..8]),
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

fn slug_of(body: &Value) -> String {
    body["slug"].as_str().expect("contest slug").to_string()
}

fn id_of(body: &Value) -> Uuid {
    body["id"]
        .as_str()
        .expect("contest id")
        .parse()
        .expect("uuid")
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

/// Create + publish a LIVE public contest (window now-2h .. now+2h) holding
/// the given statement ids. Returns the slug.
async fn make_live_contest(db: &TestDb, token: &str, statement_ids: &[Uuid]) -> String {
    let (status, body) = create_contest(db, token, -2, 2, json!({})).await;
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

/// The contest's stored window (the EXACT timestamps — the boundary tests
/// seed submissions AT them).
async fn contest_window(db: &TestDb, slug: &str) -> (DateTime<Utc>, DateTime<Utc>) {
    sqlx::query_as::<_, (DateTime<Utc>, DateTime<Utc>)>(
        "SELECT starts_at, ends_at FROM contests WHERE slug = $1",
    )
    .bind(slug)
    .fetch_one(&db.pool)
    .await
    .expect("contest window")
}

/// Seed a submission tagged with a contest (or untagged — `contest_id`
/// None) with an EXPLICIT `created_at` (the window-boundary tests need the
/// exact timestamp; the rest use offsets).
#[allow(clippy::too_many_arguments)]
async fn seed_submission(
    db: &TestDb,
    user_id: Uuid,
    statement_id: Uuid,
    contest_id: Option<Uuid>,
    status: &str,
    created_at: DateTime<Utc>,
) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO submissions (id, statement_id, user_id, language, source_file, status, \
                                  contest_id, created_at) \
         VALUES ($1, $2, $3, 'python', 'x.py', $4::submission_status, $5, $6)",
    )
    .bind(id)
    .bind(statement_id)
    .bind(user_id)
    .bind(status)
    .bind(contest_id)
    .bind(created_at)
    .execute(&db.pool)
    .await
    .expect("seed submission");
    id
}

/// A submission `minutes_ago` old, tagged with the contest (the common case
/// — the offsets, not exact timestamps, carry the intent).
async fn seed_tagged_submission(
    db: &TestDb,
    user_id: Uuid,
    statement_id: Uuid,
    contest_id: Uuid,
    status: &str,
    minutes_ago: i64,
) -> Uuid {
    let created_at = Utc::now() - Duration::minutes(minutes_ago);
    seed_submission(
        db,
        user_id,
        statement_id,
        Some(contest_id),
        status,
        created_at,
    )
    .await
}

/// Seed a judge run for a submission with the given aggregate (NULL = the
/// run never scored) + an explicit age (the latest-run + tie rules read
/// created_at — the phase30 pattern).
async fn seed_judge_run(
    db: &TestDb,
    submission_id: Uuid,
    aggregate: Option<f64>,
    minutes_ago: i64,
) {
    sqlx::query(
        "INSERT INTO judge_runs (submission_id, status, aggregate_score, duration_ms, created_at) \
         VALUES ($1, 'scored', $2, 100, now() - make_interval(mins => $3))",
    )
    .bind(submission_id)
    .bind(aggregate)
    .bind(minutes_ago as i32)
    .execute(&db.pool)
    .await
    .expect("seed judge run");
}

/// GET the standings (best-effort auth — `token` None = anonymous).
async fn standings(db: &TestDb, token: Option<&str>, slug: &str) -> (StatusCode, Value) {
    request(
        app(db),
        Method::GET,
        &format!("/api/contests/{slug}/standings"),
        None,
        token,
    )
    .await
}

/// A user's best on one problem (the entry's SPARSE bests array — aligned
/// to the board's problem columns by statement_id).
fn best_of(entry: &Value, statement_id: Uuid) -> Option<f64> {
    entry["problems"]
        .as_array()
        .expect("entry problems array")
        .iter()
        .find(|b| b["statement_id"] == serde_json::to_value(statement_id).unwrap())
        .map(|b| b["best_score"].as_f64().expect("best_score"))
}

/// The entry of a handle on a standings response.
fn entry_of<'a>(board: &'a Value, handle: &str) -> &'a Value {
    board["entries"]
        .as_array()
        .expect("entries array")
        .iter()
        .find(|e| e["handle"] == handle)
        .unwrap_or_else(|| panic!("entry {handle} not on the board: {board}"))
}

// ---------------------------------------------------------------- leak pins

/// The pinned top-level key set of the standings DTO (the leak rule:
/// state/problems/entries/you/participants ONLY — no hidden subtask data,
/// no user data beyond the public handles/roles).
fn assert_standings_keys(board: &Value) {
    let mut keys: Vec<&str> = board
        .as_object()
        .expect("standings object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec!["entries", "participants", "problems", "state", "you"],
        "the standings key set must not drift (the leak pin)"
    );
}

fn assert_entry_keys(entry: &Value) {
    let mut keys: Vec<&str> = entry
        .as_object()
        .expect("entry object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "first_best",
            "handle",
            "is_you",
            "problems",
            "rank",
            "role",
            "total"
        ],
        "the standings entry key set must not drift (the leak pin)"
    );
}

/// Recursive scan for hidden-subtask / private keys in any standings
/// response (the phase-29/30 pattern, generalized: the whole tree is
/// scanned — the board carries scores/titles/handles only).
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
                    "hidden/private key {key} must never ride a standings response"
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

// ---------------------------------------------------------------- tests

/// The aggregation ACCURACY over a seeded scenario — one pin for EACH rule
/// (the phase30 summary test's shape, generalized to the contest board):
///   * A — the LATEST-run-per-submission rule (a superseded 30 → 80 run:
///     80 wins, NOT the max across runs) + an unscored attempt (counts for
///     nothing — no best) + a lower in-window submission (60 < 80);
///   * B — the LATEST-run rule starkly (90 → 10: the latest wins) AND the
///     per-problem TIE → EARLIEST (two submissions at 50 — the earlier one
///     is the best, pinned via achieved_at);
///   * C — no submissions (the column exists; no best; 0 in the total);
///   * D — the TAKEDOWN rule: a scored in-window best that STOPS counting
///     when the statement leaves the public surface (the column disappears
///     + the total drops it — compute time);
///   * OUT-OF-WINDOW (the tagging race): tagged submissions BEFORE
///     starts_at and AFTER ends_at at 100 are EXCLUDED at compute time;
///   * DECOYS: an untagged submission + a submission tagged to a DIFFERENT
///     contest — both at 100 — never count;
///   * TOTALS = the sum of the per-problem bests; the CROSS-USER tie-break
///     (equal totals → the EARLIER first_best ranks first); the caller's
///     rank + `you`; participants counts the full population; a user
///     without a best is not on the board (no zero rows).
#[tokio::test]
async fn standings_are_accurate_over_seeded_submissions() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (creator_token, creator_id, _creator_handle) = register_user(&db).await;
    let (id_a, slug_a) = seed_statement(&db, creator_id, "published", false).await;
    let (id_b, slug_b) = seed_statement(&db, creator_id, "published", false).await;
    let (id_c, slug_c) = seed_statement(&db, creator_id, "published", false).await;
    let (id_d, _slug_d) = seed_statement(&db, creator_id, "published", false).await;

    let (status, body) = create_contest(&db, &creator_token, -2, 2, json!({})).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = slug_of(&body);
    let contest_id = id_of(&body);
    for stmt in [id_a, id_b, id_c, id_d] {
        let (status, body) = add_problem(&db, &creator_token, &slug, stmt).await;
        assert_eq!(status, StatusCode::CREATED, "add problem failed: {body}");
    }
    let (status, body) = transition(&db, &creator_token, &slug, "publish").await;
    assert_eq!(status, StatusCode::OK, "publish failed: {body}");
    let (starts_at, ends_at) = contest_window(&db, &slug).await;

    // ---- ALICE — the scenario user.
    let (alice_token, alice_id, alice_handle) = register_user(&db).await;

    // A: sub1's LATEST run is 80 (a superseded 30 came first — the latest
    // wins, NOT the max across runs); sub2 never scored (an attempt that
    // raises no best); sub3 scored 60 (< 80). A's best = 80.
    let sub_a1 = seed_tagged_submission(&db, alice_id, id_a, contest_id, "scored", 50).await;
    seed_judge_run(&db, sub_a1, Some(30.0), 49).await;
    seed_judge_run(&db, sub_a1, Some(80.0), 48).await;
    seed_tagged_submission(&db, alice_id, id_a, contest_id, "queued", 40).await; // unscored attempt
    let sub_a3 = seed_tagged_submission(&db, alice_id, id_a, contest_id, "scored", 35).await;
    seed_judge_run(&db, sub_a3, Some(60.0), 34).await;

    // B: sub_b1's runs went 90 → 10 (the LATEST wins — 10, NOT 90); sub_b2
    // scored 50. B's best candidate set: {10 (sub_b1), 50 (sub_b2)}.
    let sub_b1 = seed_tagged_submission(&db, alice_id, id_b, contest_id, "scored", 30).await;
    seed_judge_run(&db, sub_b1, Some(90.0), 31).await;
    seed_judge_run(&db, sub_b1, Some(10.0), 29).await;
    // The TIE — sub_b2 (50 @ t-25) and sub_b3 (50 @ t-20): the EARLIEST
    // (sub_b2) is the best (pinned via achieved_at below).
    let sub_b2 = seed_tagged_submission(&db, alice_id, id_b, contest_id, "scored", 25).await;
    seed_judge_run(&db, sub_b2, Some(50.0), 24).await;
    let sub_b3 = seed_tagged_submission(&db, alice_id, id_b, contest_id, "scored", 20).await;
    seed_judge_run(&db, sub_b3, Some(50.0), 19).await;

    // C: no submissions at all (the column exists; no best; 0 in the total).

    // D: a scored in-window best at 100 — TAKEN DOWN below (it must stop
    // counting at compute time: the column + the total drop it).
    let sub_d1 = seed_tagged_submission(&db, alice_id, id_d, contest_id, "scored", 15).await;
    seed_judge_run(&db, sub_d1, Some(100.0), 14).await;

    // OUT-OF-WINDOW (the tagging race — a contest ends between validation
    // and INSERT): tagged BEFORE starts_at and AFTER ends_at, both at 100.
    // The aggregation's window filter EXCLUDES them at compute time.
    let sub_oow_before = seed_submission(
        &db,
        alice_id,
        id_a,
        Some(contest_id),
        "scored",
        starts_at - Duration::hours(1),
    )
    .await;
    seed_judge_run(&db, sub_oow_before, Some(100.0), 1).await;
    let sub_oow_after = seed_submission(
        &db,
        alice_id,
        id_b,
        Some(contest_id),
        "scored",
        ends_at + Duration::hours(1),
    )
    .await;
    seed_judge_run(&db, sub_oow_after, Some(100.0), 1).await;

    // DECOYS — an untagged submission + a submission tagged to a DIFFERENT
    // contest, both at 100 on statement A: they never count.
    let untagged = seed_submission(
        &db,
        alice_id,
        id_a,
        None,
        "scored",
        Utc::now() - Duration::minutes(10),
    )
    .await;
    seed_judge_run(&db, untagged, Some(100.0), 9).await;
    let (status, other_body) = create_contest(&db, &creator_token, -2, 2, json!({})).await;
    assert_eq!(status, StatusCode::CREATED);
    let other_contest = id_of(&other_body);
    let other_tagged = seed_submission(
        &db,
        alice_id,
        id_a,
        Some(other_contest),
        "scored",
        Utc::now() - Duration::minutes(8),
    )
    .await;
    seed_judge_run(&db, other_tagged, Some(100.0), 7).await;

    // ---- BOB — the tie-break user: the SAME total as Alice (80 + 50) but
    // an EARLIER first best → Bob ranks FIRST (total DESC → first_best ASC).
    let (_bob_token, bob_id, bob_handle) = register_user(&db).await;
    let sub_bob_a = seed_tagged_submission(&db, bob_id, id_a, contest_id, "scored", 60).await;
    seed_judge_run(&db, sub_bob_a, Some(80.0), 59).await;
    let sub_bob_b = seed_tagged_submission(&db, bob_id, id_b, contest_id, "scored", 55).await;
    seed_judge_run(&db, sub_bob_b, Some(50.0), 54).await;

    // ---- CAROL — a lower total (100) → third.
    let (_carol_token, carol_id, carol_handle) = register_user(&db).await;
    let sub_carol = seed_tagged_submission(&db, carol_id, id_a, contest_id, "scored", 45).await;
    seed_judge_run(&db, sub_carol, Some(100.0), 44).await;

    // ---- DAVE — registered, NO submissions: not on the board (no zero
    // rows) and `you: null` when he asks for it.
    let (dave_token, _dave_id, _dave_handle) = register_user(&db).await;

    // ---- The takedown: statement D leaves the public surface (the
    // compute-time rule — the standings must drop its column + its best).
    sqlx::query("UPDATE statements SET closed_at = now() WHERE id = $1")
        .bind(id_d)
        .execute(&db.pool)
        .await
        .unwrap();

    // ---- The board (as Alice — the caller's rank + `you`).
    let (status, board) = standings(&db, Some(&alice_token), &slug).await;
    assert_eq!(status, StatusCode::OK, "standings failed: {board}");
    assert_eq!(board["state"], "live", "the window is open → LIVE");

    // The problem COLUMNS: A, B, C (D's takedown dropped its column — the
    // same item-visibility rule as the detail's problem list).
    let problems = board["problems"].as_array().unwrap();
    assert_eq!(
        problems.len(),
        3,
        "the taken-down problem's column must be gone"
    );
    let problem_slugs: Vec<&str> = problems
        .iter()
        .map(|p| p["statement_slug"].as_str().unwrap())
        .collect();
    assert_eq!(
        problem_slugs,
        vec![slug_a.as_str(), slug_b.as_str(), slug_c.as_str()]
    );

    // Alice's entry — the aggregation rules, one pin each.
    let alice_entry = entry_of(&board, &alice_handle);
    assert_eq!(
        alice_entry["rank"], 2,
        "Bob's earlier first_best ranks first"
    );
    assert!(alice_entry["is_you"].as_bool().unwrap());
    assert!(
        (alice_entry["total"].as_f64().unwrap() - 130.0).abs() < 1e-9,
        "total = 80 (A) + 50 (B) — the out-of-window/untagged/other-contest/taken-down 100s never count: {}",
        alice_entry["total"]
    );
    // A: the LATEST run wins (80 — not the superseded 30, not sub3's 60,
    // not the out-of-window/untagged/other-contest 100s).
    assert_eq!(best_of(alice_entry, id_a), Some(80.0));
    // B: the best is 50 — the latest-run rule (sub_b1's 10, not 90) + the
    // TIE → EARLIEST (sub_b2 @ t-25 over sub_b3 @ t-20 — pinned via
    // achieved_at).
    assert_eq!(best_of(alice_entry, id_b), Some(50.0));
    let b_best = alice_entry["problems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["statement_id"] == serde_json::to_value(id_b).unwrap())
        .unwrap();
    let sub_b2_created: DateTime<Utc> =
        sqlx::query_scalar("SELECT created_at FROM submissions WHERE id = $1")
            .bind(sub_b2)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    let achieved: DateTime<Utc> = serde_json::from_value(b_best["achieved_at"].clone()).unwrap();
    assert_eq!(
        achieved, sub_b2_created,
        "the per-problem tie keeps the EARLIEST submission (sub_b2)"
    );
    // C: no best (the column exists; the entry is sparse — C absent).
    assert_eq!(best_of(alice_entry, id_c), None);
    // D: taken down — no column, no best (the sparse entry omits it).
    assert_eq!(best_of(alice_entry, id_d), None);

    // Bob: the same total, the earlier first_best → rank 1.
    let bob_entry = entry_of(&board, &bob_handle);
    assert_eq!(bob_entry["rank"], 1);
    assert!((bob_entry["total"].as_f64().unwrap() - 130.0).abs() < 1e-9);
    // Carol: 100 → rank 3.
    let carol_entry = entry_of(&board, &carol_handle);
    assert_eq!(carol_entry["rank"], 3);
    assert!((carol_entry["total"].as_f64().unwrap() - 100.0).abs() < 1e-9);
    // The entry order on the board = the rank order.
    let ranks: Vec<i64> = board["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["rank"].as_i64().unwrap())
        .collect();
    assert_eq!(ranks, vec![1, 2, 3], "the board renders in rank order");
    // Participants = the FULL scored population (3 — Dave has no best).
    assert_eq!(board["participants"], 3);

    // Alice's `you` — the caller's standing.
    let you = &board["you"];
    assert_eq!(you["rank"], 2);
    assert!((you["total"].as_f64().unwrap() - 130.0).abs() < 1e-9);
    assert_eq!(you["problems_scored"], 2);
    assert!(!you["opted_out"].as_bool().unwrap());

    // The leak pins (the key sets + the recursive hidden-data scan).
    assert_standings_keys(&board);
    assert_entry_keys(alice_entry);
    assert_no_hidden_data(&board);

    // Dave (no best) — `you: null` (nothing to rank; no zero rows).
    let (status, dave_board) = standings(&db, Some(&dave_token), &slug).await;
    assert_eq!(status, StatusCode::OK);
    assert!(dave_board["you"].is_null());
    assert_eq!(dave_board["entries"].as_array().unwrap().len(), 3);

    // Anonymous — the board is public; `you: null`.
    let (status, anon_board) = standings(&db, None, &slug).await;
    assert_eq!(status, StatusCode::OK);
    assert!(anon_board["you"].is_null());
    assert_eq!(anon_board["entries"].as_array().unwrap().len(), 3);
    assert_no_hidden_data(&anon_board);

    db.cleanup().await;
}

/// The window filter is the CLOSED interval (`starts_at <= submitted_at <=
/// ends_at` — consistent with the Phase 31 tagging/surface/window_state):
/// a submission AT either boundary counts; one second outside never does.
#[tokio::test]
async fn standings_window_is_the_closed_interval() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (creator_token, creator_id, _h) = register_user(&db).await;
    let (id_p1, _s1) = seed_statement(&db, creator_id, "published", false).await;
    let (id_p2, _s2) = seed_statement(&db, creator_id, "published", false).await;
    let slug = make_live_contest(&db, &creator_token, &[id_p1, id_p2]).await;
    let contest_id: Uuid = sqlx::query_scalar("SELECT id FROM contests WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let (starts_at, ends_at) = contest_window(&db, &slug).await;

    let (_token, user_id, handle) = register_user(&db).await;
    // AT starts_at (70) — INCLUDED (a `>` filter would drop it).
    let sub_start =
        seed_submission(&db, user_id, id_p1, Some(contest_id), "scored", starts_at).await;
    seed_judge_run(&db, sub_start, Some(70.0), 1).await;
    // ONE SECOND before starts_at (100) — EXCLUDED.
    let sub_before = seed_submission(
        &db,
        user_id,
        id_p1,
        Some(contest_id),
        "scored",
        starts_at - Duration::seconds(1),
    )
    .await;
    seed_judge_run(&db, sub_before, Some(100.0), 1).await;
    // AT ends_at (50) — INCLUDED (a `<` filter would drop it).
    let sub_end = seed_submission(&db, user_id, id_p2, Some(contest_id), "scored", ends_at).await;
    seed_judge_run(&db, sub_end, Some(50.0), 1).await;
    // ONE SECOND after ends_at (100) — EXCLUDED.
    let sub_after = seed_submission(
        &db,
        user_id,
        id_p2,
        Some(contest_id),
        "scored",
        ends_at + Duration::seconds(1),
    )
    .await;
    seed_judge_run(&db, sub_after, Some(100.0), 1).await;

    let (status, board) = standings(&db, None, &slug).await;
    assert_eq!(status, StatusCode::OK);
    let entry = entry_of(&board, &handle);
    assert_eq!(
        best_of(entry, id_p1),
        Some(70.0),
        "the starts_at boundary counts; the second before never does"
    );
    assert_eq!(
        best_of(entry, id_p2),
        Some(50.0),
        "the ends_at boundary counts; the second after never does"
    );
    assert!((entry["total"].as_f64().unwrap() - 120.0).abs() < 1e-9);

    db.cleanup().await;
}

/// The live/final states — the LAZY auto-finish (the Phase 32 decision —
/// documented in handlers/contests.rs): the standings report LIVE until
/// `ends_at` and FINAL after, computed AT READ TIME; a published contest
/// past its window stays `published` (NO status flip, NO worker job); the
/// manual finish remains available; finished/cancelled report FINAL; a
/// draft answers the empty board.
#[tokio::test]
async fn standings_report_live_and_final_states() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (creator_token, creator_id, _h) = register_user(&db).await;
    let (id_a, _s) = seed_statement(&db, creator_id, "published", false).await;

    // ---- LIVE: published, window open (now-1h .. now+2h).
    let slug_live = make_live_contest(&db, &creator_token, &[id_a]).await;
    let (status, board) = standings(&db, None, &slug_live).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(board["state"], "live");

    // ---- FINAL (the lazy auto-finish): published, window BACKDATED past
    // ends_at (the window is locked through the API once published — the
    // test moves it directly, the same way the clock would). The board
    // reports FINAL while the STATUS STAYS `published` (no flip — the
    // decision's pin) and the detail's window_state says `ended`.
    let (status, body) = create_contest(&db, &creator_token, 1, 2, json!({})).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug_past = slug_of(&body);
    let past_id = id_of(&body);
    let (status, _body) = add_problem(&db, &creator_token, &slug_past, id_a).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _body) = transition(&db, &creator_token, &slug_past, "publish").await;
    assert_eq!(status, StatusCode::OK);
    sqlx::query(
        "UPDATE contests SET starts_at = now() - interval '2 hours', \
                             ends_at = now() - interval '1 hour'
          WHERE id = $1",
    )
    .bind(past_id)
    .execute(&db.pool)
    .await
    .unwrap();
    let (status, board) = standings(&db, None, &slug_past).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        board["state"], "final",
        "a published contest past its window reports FINAL"
    );
    // The LAZY decision's pin: the status did NOT flip (the manual finish
    // remains available; the record is untouched).
    let status_now: String = sqlx::query_scalar("SELECT status::text FROM contests WHERE id = $1")
        .bind(past_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(
        status_now, "published",
        "the lazy auto-finish must NOT flip the status"
    );
    let (status, detail) = request(
        app(&db),
        Method::GET,
        &format!("/api/contests/{slug_past}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["window_state"], "ended");
    assert_eq!(detail["status"], "published");
    // The manual finish still works on the past-window contest.
    let (status, _) = transition(&db, &creator_token, &slug_past, "finish").await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the manual finish remains available"
    );

    // ---- FINAL: manually finished.
    let slug_finished = make_live_contest(&db, &creator_token, &[id_a]).await;
    let (status, _) = transition(&db, &creator_token, &slug_finished, "finish").await;
    assert_eq!(status, StatusCode::OK);
    let (status, board) = standings(&db, None, &slug_finished).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(board["state"], "final");

    // ---- FINAL: cancelled (terminal — the frozen record).
    let slug_cancelled = make_live_contest(&db, &creator_token, &[id_a]).await;
    let (status, _) = transition(&db, &creator_token, &slug_cancelled, "cancel").await;
    assert_eq!(status, StatusCode::OK);
    let (status, board) = standings(&db, None, &slug_cancelled).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(board["state"], "final");

    // ---- DRAFT: the empty board (nothing can be tagged before
    // publication — the board arrives with the publish).
    let (status, body) = create_contest(&db, &creator_token, 1, 3, json!({})).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug_draft = slug_of(&body);
    let (status, board) = standings(&db, None, &slug_draft).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(board["problems"].as_array().unwrap().len(), 0);
    assert_eq!(board["entries"].as_array().unwrap().len(), 0);
    assert_eq!(board["participants"], 0);
    assert!(board["you"].is_null());

    db.cleanup().await;
}

/// Visibility — the standings follow the contest's visibility (the Phase
/// 31 rule): public → everyone (anonymous included); private → the
/// creator/admin only (404 for others — existence hidden; the same
/// 404-vs-403 choice as the detail).
#[tokio::test]
async fn standings_visibility_follows_the_contest() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (creator_token, creator_id, _h) = register_user(&db).await;
    let (id_a, _s) = seed_statement(&db, creator_id, "published", false).await;
    let (admin_token, _admin_id) = register_admin(&db).await;
    let (stranger_token, stranger_id, _sh) = register_user(&db).await;

    // ---- PUBLIC: everyone reads it.
    let slug_public = make_live_contest(&db, &creator_token, &[id_a]).await;
    let public_contest: Uuid = sqlx::query_scalar("SELECT id FROM contests WHERE slug = $1")
        .bind(&slug_public)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let sub = seed_tagged_submission(&db, creator_id, id_a, public_contest, "scored", 30).await;
    seed_judge_run(&db, sub, Some(100.0), 29).await;

    let (status, _) = standings(&db, None, &slug_public).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a public contest's standings are public"
    );
    let (status, _) = standings(&db, Some(&stranger_token), &slug_public).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = standings(&db, Some(&creator_token), &slug_public).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = standings(&db, Some(&admin_token), &slug_public).await;
    assert_eq!(status, StatusCode::OK);

    // ---- PRIVATE: the creator + admins only; everyone else 404 (the
    // existence stays hidden — the same 404 as a missing contest).
    let (status, body) = create_contest(
        &db,
        &creator_token,
        -2,
        2,
        json!({ "visibility": "private" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let slug_private = slug_of(&body);
    let (status, _body) = add_problem(&db, &creator_token, &slug_private, id_a).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = transition(&db, &creator_token, &slug_private, "publish").await;
    assert_eq!(status, StatusCode::OK);
    let private_contest: Uuid = sqlx::query_scalar("SELECT id FROM contests WHERE slug = $1")
        .bind(&slug_private)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let sub2 = seed_tagged_submission(&db, stranger_id, id_a, private_contest, "scored", 20).await;
    seed_judge_run(&db, sub2, Some(80.0), 19).await;

    let (status, _) = standings(&db, Some(&creator_token), &slug_private).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the creator reads their private board"
    );
    let (status, _) = standings(&db, Some(&admin_token), &slug_private).await;
    assert_eq!(status, StatusCode::OK, "an admin reads the private board");
    let (status, _) = standings(&db, Some(&stranger_token), &slug_private).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a stranger gets the same 404 as a missing contest"
    );
    let (status, _) = standings(&db, None, &slug_private).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "anonymous gets the 404");

    db.cleanup().await;
}

/// Opt-out — the Phase 29 pattern on the contest board: an opted-out user's
/// row is excluded from OTHER callers' entries; the SELF view (the caller
/// always sees their own row) + the ADMIN view apply; ranks NEVER move
/// (computed over the full population); `participants` counts the full
/// population too.
#[tokio::test]
async fn standings_honor_leaderboard_opt_out() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (creator_token, creator_id, _h) = register_user(&db).await;
    let (id_a, _s) = seed_statement(&db, creator_id, "published", false).await;
    let (admin_token, _admin_id) = register_admin(&db).await;
    let slug = make_live_contest(&db, &creator_token, &[id_a]).await;
    let contest_id: Uuid = sqlx::query_scalar("SELECT id FROM contests WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    // Alice (100, rank 1), Bob (90, rank 2, OPTED OUT), Carol (80, rank 3).
    let (alice_token, alice_id, alice_handle) = register_user(&db).await;
    let sub_a = seed_tagged_submission(&db, alice_id, id_a, contest_id, "scored", 30).await;
    seed_judge_run(&db, sub_a, Some(100.0), 29).await;
    let (bob_token, bob_id, bob_handle) = register_user(&db).await;
    let sub_b = seed_tagged_submission(&db, bob_id, id_a, contest_id, "scored", 25).await;
    seed_judge_run(&db, sub_b, Some(90.0), 24).await;
    sqlx::query("UPDATE users SET leaderboard_opt_out = TRUE WHERE id = $1")
        .bind(bob_id)
        .execute(&db.pool)
        .await
        .unwrap();
    let (_carol_token, carol_id, carol_handle) = register_user(&db).await;
    let sub_c = seed_tagged_submission(&db, carol_id, id_a, contest_id, "scored", 20).await;
    seed_judge_run(&db, sub_c, Some(80.0), 19).await;

    // ---- As Alice: Bob's row is hidden; the RANKS never move (Bob's #2
    // is a gap, not a reshuffle); participants counts the full population.
    let (status, board) = standings(&db, Some(&alice_token), &slug).await;
    assert_eq!(status, StatusCode::OK);
    let handles: Vec<&str> = board["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["handle"].as_str().unwrap())
        .collect();
    assert_eq!(
        handles,
        vec![alice_handle.as_str(), carol_handle.as_str()],
        "the opted-out row is excluded from other callers' entries"
    );
    let ranks: Vec<i64> = board["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["rank"].as_i64().unwrap())
        .collect();
    assert_eq!(ranks, vec![1, 3], "ranks never move (Bob's #2 is a gap)");
    assert_eq!(
        board["participants"], 3,
        "participants counts the full population"
    );

    // ---- As Bob (the SELF view): his own row rides, flagged is_you; the
    // `you` object carries the opted_out flag.
    let (status, board) = standings(&db, Some(&bob_token), &slug).await;
    assert_eq!(status, StatusCode::OK);
    let bob_row = entry_of(&board, &bob_handle);
    assert!(bob_row["is_you"].as_bool().unwrap());
    assert_eq!(bob_row["rank"], 2);
    assert_eq!(board["entries"].as_array().unwrap().len(), 3);
    assert_eq!(board["you"]["rank"], 2);
    assert!(board["you"]["opted_out"].as_bool().unwrap());

    // ---- As an admin: admins see everyone.
    let (status, board) = standings(&db, Some(&admin_token), &slug).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(board["entries"].as_array().unwrap().len(), 3);

    // ---- Anonymous: the opted-out row stays hidden.
    let (status, board) = standings(&db, None, &slug).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(board["entries"].as_array().unwrap().len(), 2);

    db.cleanup().await;
}

/// Opt-out on a PRIVATE contest (the conservative reading — the module docs'
/// "the opt-out promise covers every board the app renders"): an opted-out
/// participant's row is hidden from a NON-admin viewer's private board too.
/// A private contest is visibility-gated for BOTH viewing and participation
/// (the tagging validation 404s a stranger — submissions.rs), so its
/// participants are the creator/admin themselves — the reachable shape is an
/// opted-out ADMIN participant hidden from the CREATOR's (plain-user) view.
/// The public opt-out test does NOT cover this (that one runs on a PUBLIC
/// contest); this pins the judgment call the module docs document.
#[tokio::test]
async fn standings_opt_out_applies_to_private_contests_too() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (creator_token, creator_id, _h) = register_user(&db).await;
    let (id_a, _s) = seed_statement(&db, creator_id, "published", false).await;

    // A PRIVATE contest (visibility: private) — creator/admin only.
    let (status, body) = create_contest(
        &db,
        &creator_token,
        -2,
        2,
        json!({ "visibility": "private" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = slug_of(&body);
    let (status, _b) = add_problem(&db, &creator_token, &slug, id_a).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _b) = transition(&db, &creator_token, &slug, "publish").await;
    assert_eq!(status, StatusCode::OK);
    let contest_id: Uuid = sqlx::query_scalar("SELECT id FROM contests WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    // Two ADMIN participants (admins CAN participate in a private contest):
    // Opt (100, OPTED OUT) + Plain (90, no opt-out).
    let (opt_token, opt_id) = register_admin(&db).await;
    let opt_handle: String = sqlx::query_scalar("SELECT handle FROM users WHERE id = $1")
        .bind(opt_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let sub_opt = seed_tagged_submission(&db, opt_id, id_a, contest_id, "scored", 30).await;
    seed_judge_run(&db, sub_opt, Some(100.0), 29).await;
    sqlx::query("UPDATE users SET leaderboard_opt_out = TRUE WHERE id = $1")
        .bind(opt_id)
        .execute(&db.pool)
        .await
        .unwrap();
    let (_plain_token, plain_id) = register_admin(&db).await;
    let plain_handle: String = sqlx::query_scalar("SELECT handle FROM users WHERE id = $1")
        .bind(plain_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let sub_plain = seed_tagged_submission(&db, plain_id, id_a, contest_id, "scored", 25).await;
    seed_judge_run(&db, sub_plain, Some(90.0), 24).await;

    // ---- As the CREATOR (a plain user — NOT an admin): the opted-out Opt's
    // row is hidden from the private board too (the conservative reading);
    // Plain's row shows; participants counts the full population.
    let (status, board) = standings(&db, Some(&creator_token), &slug).await;
    assert_eq!(status, StatusCode::OK);
    let handles: Vec<&str> = board["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["handle"].as_str().unwrap())
        .collect();
    assert_eq!(
        handles,
        vec![plain_handle.as_str()],
        "the opted-out row is hidden from the creator's private board too"
    );
    assert_eq!(
        board["participants"], 2,
        "participants counts the full population"
    );

    // ---- The opted-out participant themself (the SELF view): their own row
    // rides, flagged is_you, + the `you` object carries the opted_out flag —
    // the self/admin exception means an opted-out participant is never locked
    // out of their own row. (An admin viewer sees everyone anyway; this pins
    // the exception itself.)
    let (status, board) = standings(&db, Some(&opt_token), &slug).await;
    assert_eq!(status, StatusCode::OK);
    let opt_row = entry_of(&board, &opt_handle);
    assert!(opt_row["is_you"].as_bool().unwrap());
    assert_eq!(board["you"]["rank"], 1);
    assert!(board["you"]["opted_out"].as_bool().unwrap());

    db.cleanup().await;
}

/// The F1 carry-over (the Phase 31 reviewer's finding): the contest-mutation
/// writes are now STATUS-GUARDED — a concurrent transition landing between
/// the mutation's load-check and its write is BLOCKED (the guarded write
/// re-evaluates the status guard → 0 rows → the "state changed concurrently"
/// 409). The race is staged deterministically: a transaction holds the
/// contest row's lock with an UNCOMMITTED publish; the mutation loads the
/// contest while the transition is open (it reads the committed draft —
/// MVCC ignores the lock) and its guarded UPDATE blocks on the lock; when
/// the transition commits, the UPDATE re-evaluates `AND status = 'draft'`
/// → 0 rows → the 409. WITHOUT the guard the window edit would land on the
/// now-published contest (the bug this fix closes).
#[tokio::test]
async fn f1_status_guard_blocks_a_window_edit_racing_a_publish() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, user_id, _h) = register_user(&db).await;
    let (stmt_id, _slug) = seed_statement(&db, user_id, "published", false).await;

    // A draft contest with one problem.
    let (status, body) = create_contest(&db, &token, -1, 2, json!({})).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = slug_of(&body);
    let contest_id = id_of(&body);
    let (status, _body) = add_problem(&db, &token, &slug, stmt_id).await;
    assert_eq!(status, StatusCode::CREATED);

    // The ORIGINAL window (W0) — the racing edit must NOT land.
    let (w0_start, w0_end) = contest_window(&db, &slug).await;

    // The "concurrent transition": an UNCOMMITTED publish holds the row's
    // lock until the test commits it (below).
    let mut tx = db.pool.begin().await.unwrap();
    sqlx::query("UPDATE contests SET status = 'published' WHERE id = $1")
        .bind(contest_id)
        .execute(&mut *tx)
        .await
        .unwrap();

    // The racing mutation: a WINDOW edit (legal while draft — the
    // load-check passes on the stale committed read). It runs on its own
    // task so the test can commit the transition while the mutation's
    // guarded UPDATE waits on the lock.
    let pool = db.pool.clone();
    let url = db.url.clone();
    let patch_token = token.clone();
    let patch_slug = slug.clone();
    let w1_start = (w0_start + Duration::hours(5)).to_rfc3339();
    let w1_end = (w0_end + Duration::hours(5)).to_rfc3339();
    let patch = tokio::spawn(async move {
        let config = Config {
            database_url: url,
            api_host: "127.0.0.1".to_string(),
            api_port: 0,
            jwt_secret: TEST_SECRET.to_string(),
            jwt_access_ttl_secs: 900,
            harness_memory_max_mb: 2048,
            redis_url: std::env::var("REDIS_URL").unwrap_or_default(),
            redis_queue: format!(
                "prepass:judge:test-phase32-race-{}",
                Uuid::new_v4().simple()
            ),
            storage_dir: std::env::temp_dir()
                .join(format!("prepass-phase32-race-{}", Uuid::new_v4()))
                .to_string_lossy()
                .into_owned(),
            max_upload_bytes: 262_144,
            static_dir: None,
            environment: "test".to_string(),
            register_throttle_max: 5,
            register_throttle_window_secs: 3600,
        };
        let state = AppState::new(pool, config);
        let app = prepass_api::router(state);
        request(
            app,
            Method::PATCH,
            &format!("/api/contests/{patch_slug}"),
            Some(json!({ "starts_at": w1_start, "ends_at": w1_end })),
            Some(&patch_token),
        )
        .await
    });

    // Give the mutation time to load the (stale) draft + reach its guarded
    // UPDATE — which blocks on the open transaction's row lock (the load is
    // sub-millisecond; the sleep is generous). Then commit the transition.
    tokio::time::sleep(std::time::Duration::from_millis(750)).await;
    tx.commit().await.unwrap();

    let (status, body) = patch.await.unwrap();
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "the guarded write must 409 — the guard blocked the stale edit: {body}"
    );
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("concurrently"),
        "the 409 must be the guard's concurrent-state message: {body}"
    );

    // The transition stands; the window edit did NOT land (the guard
    // blocked it — WITHOUT the F1 fix the edit would have changed the
    // window here).
    let (db_status, db_start, db_end): (String, DateTime<Utc>, DateTime<Utc>) =
        sqlx::query_as("SELECT status::text, starts_at, ends_at FROM contests WHERE id = $1")
            .bind(contest_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(db_status, "published");
    assert_eq!(db_start, w0_start, "the window edit must NOT have landed");
    assert_eq!(db_end, w0_end);

    db.cleanup().await;
}
