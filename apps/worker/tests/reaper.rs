//! Phase 8 tests: the in-flight reaper (worker restart handling).
//!
//! Seeded rows: one submission stuck in 'running' with a judge run in
//! 'running', one submission stuck in 'queued' (must be left alone), one
//! completed submission (must be left alone).

mod common;

use common::TestDb;

#[tokio::test]
async fn reaper_fails_only_stale_in_flight_submissions() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    // Seed a user, a statement and three submissions in different states.
    let user_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, handle, role) VALUES ($1, 'hash', $2, 'user') RETURNING id",
    )
    .bind(format!("{}@test.local", uuid::Uuid::new_v4().simple()))
    .bind(format!("t{}", &uuid::Uuid::new_v4().simple().to_string()[..12]))
    .fetch_one(&db.pool)
    .await
    .expect("insert user");

    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, category, status, author_id) \
         VALUES ($1, 'Test', 'test', 'python', 'stdin', 'user_uploaded', 'published', $2) RETURNING id",
    )
    .bind(format!("reaper-test-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]))
    .bind(user_id)
    .fetch_one(&db.pool)
    .await
    .expect("insert statement");

    async fn insert_submission(
        pool: &sqlx::PgPool,
        statement_id: uuid::Uuid,
        user_id: uuid::Uuid,
        status: &str,
    ) -> uuid::Uuid {
        sqlx::query_scalar(
            "INSERT INTO submissions (statement_id, user_id, language, source_file, status) \
             VALUES ($1, $2, 'python', 'submissions/x/source.py', $3::submission_status) RETURNING id",
        )
        .bind(statement_id)
        .bind(user_id)
        .bind(status)
        .fetch_one(pool)
        .await
        .expect("insert submission")
    }

    let running = insert_submission(&db.pool, statement_id, user_id, "running").await;
    let queued = insert_submission(&db.pool, statement_id, user_id, "queued").await;
    let completed = insert_submission(&db.pool, statement_id, user_id, "scored").await;

    // In-flight judge run on the running submission.
    sqlx::query(
        "INSERT INTO judge_runs (submission_id, status) VALUES ($1, 'running'::submission_status)",
    )
    .bind(running)
    .execute(&db.pool)
    .await
    .expect("insert judge run");

    prepass_worker::queue::fail_stale_in_flight(&db.pool)
        .await
        .expect("reaper must not fail");

    async fn status_of(pool: &sqlx::PgPool, submission_id: uuid::Uuid) -> String {
        sqlx::query_scalar::<_, String>("SELECT status::text FROM submissions WHERE id = $1")
            .bind(submission_id)
            .fetch_one(pool)
            .await
            .expect("fetch status")
    }

    assert_eq!(status_of(&db.pool, running).await, "failed");
    assert_eq!(status_of(&db.pool, queued).await, "queued");
    assert_eq!(status_of(&db.pool, completed).await, "scored");

    let reason: String = sqlx::query_scalar("SELECT failure_reason FROM submissions WHERE id = $1")
        .bind(running)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    assert!(
        reason.contains("interrupted"),
        "reaper must explain the interruption: {reason}"
    );

    let run_status: String =
        sqlx::query_scalar("SELECT status::text FROM judge_runs WHERE submission_id = $1")
            .bind(running)
            .fetch_one(&db.pool)
            .await
            .expect("fetch judge run status");
    assert_eq!(run_status, "failed");

    db.cleanup().await;
}
