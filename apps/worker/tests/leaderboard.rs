//! Phase 29 tests: the score upsert's BEST + LATEST tracking
//! (migration 0016 — `db::upsert_score`, the SOLE writer of `scores`).
//!
//! The acceptance bar, pinned here:
//!   * the best only RAISES (`GREATEST` — a lower latest never lowers the
//!     best);
//!   * `best_achieved_at` is set (moved to now) when — and ONLY when — the
//!     best is strictly raised (ties keep the EARLIEST achievement — the
//!     leaderboard tie-break depends on it);
//!   * the latest ALWAYS updates;
//!   * the first score seeds BOTH (a first score is its own best).
//!
//! Determinism: the "raised" assertion seeds the row's best_achieved_at to
//! a FIXED old timestamp via direct SQL, so "now" is unambiguously later
//! (no microsecond-resolution races). The "unchanged" assertions compare
//! the stored timestamps for EXACT equality.
//!
//! Like the other DB-backed worker suites, these skip (with a warning)
//! when DATABASE_URL is unset/unreachable. NO Docker/sandbox needed —
//! they run under plain `make test`.

mod common;

use common::TestDb;
use uuid::Uuid;

/// Seed a user + a published statement; returns their ids.
async fn seed_user_and_statement(db: &TestDb) -> (Uuid, Uuid) {
    let user_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, handle, role) VALUES ($1, 'hash', $2, 'user') RETURNING id",
    )
    .bind(format!("{}@test.local", Uuid::new_v4().simple()))
    .bind(format!("t{}", &Uuid::new_v4().simple().to_string()[..12]))
    .fetch_one(&db.pool)
    .await
    .expect("insert user");

    let statement_id: Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, category, status, author_id) \
         VALUES ($1, 'Test', 'test', 'python', 'stdin', 'user_uploaded', 'published', $2) RETURNING id",
    )
    .bind(format!("lb-test-{}", &Uuid::new_v4().simple().to_string()[..12]))
    .bind(user_id)
    .fetch_one(&db.pool)
    .await
    .expect("insert statement");

    (user_id, statement_id)
}

#[derive(sqlx::FromRow, Debug, Clone)]
struct ScoreRow {
    latest_score: f64,
    best_score: f64,
    best_achieved_at: chrono::DateTime<chrono::Utc>,
    latest_achieved_at: chrono::DateTime<chrono::Utc>,
}

async fn read_score(db: &TestDb, user_id: Uuid, statement_id: Uuid) -> ScoreRow {
    sqlx::query_as::<_, ScoreRow>(
        "SELECT latest_score, best_score, best_achieved_at, latest_achieved_at
         FROM scores WHERE user_id = $1 AND statement_id = $2",
    )
    .bind(user_id)
    .bind(statement_id)
    .fetch_one(&db.pool)
    .await
    .expect("read score row")
}

#[tokio::test]
async fn upsert_score_tracks_best_and_latest() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (user_id, statement_id) = seed_user_and_statement(&db).await;

    // ---- 1. the FIRST score seeds BOTH (best = latest = the score).
    prepass_worker::db::upsert_score(&db.pool, user_id, statement_id, 80.0)
        .await
        .expect("first upsert");
    let row = read_score(&db, user_id, statement_id).await;
    assert!(
        (row.latest_score - 80.0).abs() < f64::EPSILON,
        "the first score is the latest (got {})",
        row.latest_score
    );
    assert!(
        (row.best_score - 80.0).abs() < f64::EPSILON,
        "the first score IS its own best (got {})",
        row.best_score
    );
    let first_best_at = row.best_achieved_at;
    assert!(
        row.latest_achieved_at >= first_best_at,
        "both timestamps are set on the insert path"
    );

    // Seed the row's best_achieved_at to a FIXED old timestamp (direct SQL —
    // simulating "the best was achieved long ago") so every later
    // "raised" assertion is deterministic (now() is unambiguously later).
    let old_ts = chrono::DateTime::parse_from_rfc3339("2020-01-02T03:04:05Z")
        .expect("parse fixed ts")
        .with_timezone(&chrono::Utc);
    sqlx::query("UPDATE scores SET best_achieved_at = $3 WHERE user_id = $1 AND statement_id = $2")
        .bind(user_id)
        .bind(statement_id)
        .bind(old_ts)
        .execute(&db.pool)
        .await
        .expect("seed old best_achieved_at");

    // ---- 2. a LOWER latest never lowers the best (GREATEST) and does NOT
    // move best_achieved_at (exact equality — the earliest achievement is
    // kept). The latest ALWAYS updates.
    prepass_worker::db::upsert_score(&db.pool, user_id, statement_id, 60.0)
        .await
        .expect("lower upsert");
    let row = read_score(&db, user_id, statement_id).await;
    assert!(
        (row.latest_score - 60.0).abs() < f64::EPSILON,
        "the latest always updates (got {})",
        row.latest_score
    );
    assert!(
        (row.best_score - 80.0).abs() < f64::EPSILON,
        "a lower latest must NOT lower the best (got {})",
        row.best_score
    );
    assert_eq!(
        row.best_achieved_at, old_ts,
        "a lower latest must NOT move best_achieved_at"
    );

    // ---- 3. a HIGHER latest raises the best AND moves best_achieved_at
    // (deterministic: now() > the fixed 2020 seed).
    prepass_worker::db::upsert_score(&db.pool, user_id, statement_id, 95.0)
        .await
        .expect("raising upsert");
    let row = read_score(&db, user_id, statement_id).await;
    assert!(
        (row.latest_score - 95.0).abs() < f64::EPSILON,
        "the raising score is the latest (got {})",
        row.latest_score
    );
    assert!(
        (row.best_score - 95.0).abs() < f64::EPSILON,
        "a higher latest raises the best (got {})",
        row.best_score
    );
    assert!(
        row.best_achieved_at > old_ts,
        "raising the best must move best_achieved_at to now (got {:?} vs {old_ts:?})",
        row.best_achieved_at
    );
    let raised_best_at = row.best_achieved_at;

    // ---- 4. a TIE keeps the EARLIEST achievement: best_achieved_at does
    // NOT move (exact equality — the leaderboard tie-break depends on it).
    prepass_worker::db::upsert_score(&db.pool, user_id, statement_id, 95.0)
        .await
        .expect("tie upsert");
    let row = read_score(&db, user_id, statement_id).await;
    assert!(
        (row.best_score - 95.0).abs() < f64::EPSILON,
        "the tie keeps the best (got {})",
        row.best_score
    );
    assert_eq!(
        row.best_achieved_at, raised_best_at,
        "a tie must NOT move best_achieved_at (earliest-achieved wins)"
    );

    // ---- 5. another LOWER latest: the best (and its timestamp) are
    // untouched; the latest updates again.
    prepass_worker::db::upsert_score(&db.pool, user_id, statement_id, 10.0)
        .await
        .expect("second lower upsert");
    let row = read_score(&db, user_id, statement_id).await;
    assert!(
        (row.latest_score - 10.0).abs() < f64::EPSILON,
        "the latest always updates (got {})",
        row.latest_score
    );
    assert!(
        (row.best_score - 95.0).abs() < f64::EPSILON,
        "the best survives any number of lower latests (got {})",
        row.best_score
    );
    assert_eq!(
        row.best_achieved_at, raised_best_at,
        "the best's timestamp survives lower latests"
    );
}

#[tokio::test]
async fn upsert_score_rows_are_isolated_per_user_and_statement() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (user_a, statement_id) = seed_user_and_statement(&db).await;
    let (user_b, _) = seed_user_and_statement(&db).await;

    prepass_worker::db::upsert_score(&db.pool, user_a, statement_id, 70.0)
        .await
        .expect("user A upsert");
    prepass_worker::db::upsert_score(&db.pool, user_b, statement_id, 90.0)
        .await
        .expect("user B upsert");

    let row_a = read_score(&db, user_a, statement_id).await;
    let row_b = read_score(&db, user_b, statement_id).await;
    assert!(
        (row_a.best_score - 70.0).abs() < f64::EPSILON
            && (row_b.best_score - 90.0).abs() < f64::EPSILON,
        "each (user, statement) pair tracks its own best (A={}, B={})",
        row_a.best_score,
        row_b.best_score
    );
}
