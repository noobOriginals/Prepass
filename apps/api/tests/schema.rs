//! Schema integration tests (Phase 1).
//!
//! These tests apply the repository migrations to a throwaway database and
//! assert the structural constraints the API and judge workers rely on
//! (unique keys, check constraints, enums, triggers, seeded defaults).
//!
//! They are skipped with a warning when `DATABASE_URL` is unset or unreachable.
//! Run them with `make test-schema` (requires a running Postgres, e.g. via
//! `make up`).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

struct TestDb {
    base_url: String,
    database: String,
    url: String,
    pool: sqlx::PgPool,
}

/// Rewrite the database name in a postgres URL, keeping user/info and the
/// scheme. We always connect to the maintenance database (`postgres`) to
/// create/drop the throwaway test database.
fn with_database(url: &str, database: &str) -> String {
    let (head, query) = match url.split_once('?') {
        Some((h, q)) => (h.to_string(), Some(q.to_string())),
        None => (url.to_string(), None),
    };
    let head = head.trim_end_matches('/');
    let rest = head
        .rsplit_once('/')
        .unwrap_or_else(|| panic!("DATABASE_URL must end with a database name: {url}"));
    format!(
        "{}/{}{}",
        rest.0,
        database,
        query.map(|q| format!("?{q}")).unwrap_or_default()
    )
}

fn migrations_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("migrations")
}

impl TestDb {
    /// Create a throwaway database with the migrations applied.
    /// Returns `None` when no database is available, so callers can skip.
    async fn new() -> Option<TestDb> {
        dotenvy::dotenv().ok();
        let base_url = std::env::var("DATABASE_URL").ok()?;

        let database = format!(
            "prepass_schema_test_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock is before UNIX epoch")
                .as_nanos()
        );

        let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
            .await
            .ok()?;
        sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
            .execute(&admin)
            .await
            .ok()?;
        drop(admin);

        let url = with_database(&base_url, &database);
        let pool = sqlx::PgPool::connect(&url).await.ok()?;
        sqlx::migrate::Migrator::new(migrations_dir())
            .await
            .ok()?
            .run(&pool)
            .await
            .ok()?;

        Some(TestDb {
            base_url,
            database,
            url: url.clone(),
            pool,
        })
    }

    async fn cleanup(&self) {
        if let Ok(admin) = sqlx::PgPool::connect(&with_database(&self.base_url, "postgres")).await {
            let _ = sqlx::query(&format!(
                r#"DROP DATABASE IF EXISTS "{}" WITH (FORCE)"#,
                self.database
            ))
            .execute(&admin)
            .await;
        }
    }

    /// Run a statement that must succeed, panicking with context otherwise.
    async fn exec(&self, sql: &str) {
        sqlx::query(sql)
            .execute(&self.pool)
            .await
            .unwrap_or_else(|e| panic!("expected schema to accept `{sql}`: {e}"));
    }

    /// Run a statement that the schema must reject.
    async fn expect_reject(&self, sql: &str) {
        let result = sqlx::query(sql).execute(&self.pool).await;
        assert!(
            result.is_err(),
            "expected schema to reject: {sql}\n(it was accepted!)"
        );
    }
}

#[tokio::test]
async fn migrations_apply_cleanly_and_are_idempotent() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    // Tables from the plan (docs/PLAN.md §3, AGENTS.md Phase 1).
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT tablename FROM pg_tables WHERE schemaname = 'public' ORDER BY tablename",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();
    for table in [
        "users",
        "statements",
        "subtasks",
        "submissions",
        "judge_runs",
        "subtask_results",
        "curation_requests",
        "scores",
        "rate_limit_configs",
        "audit_events",
        "practice_sessions",
        "practice_session_items",
        "contests",
        "contest_problems",
    ] {
        assert!(tables.contains(&table.to_string()), "missing table {table}");
    }

    // Second apply must be a no-op, not an error.
    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .unwrap()
        .run(&db.pool)
        .await
        .expect("re-running migrations should be idempotent");

    db.cleanup().await;
}

#[tokio::test]
async fn enum_labels_are_locked() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let enums: Vec<String> = sqlx::query_scalar(
        "SELECT t.typname || '.' || e.enumlabel
           FROM pg_type t
           JOIN pg_enum e ON t.oid = e.enumtypid
           ORDER BY t.typname, e.enumsortorder",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();

    let expected = [
        "user_role.user",
        "user_role.author",
        "user_role.curator",
        "user_role.moderator",
        "user_role.admin",
        "statement_category.curated",
        "statement_category.user_uploaded",
        "curation_status.none",
        "curation_status.pending",
        "curation_status.approved",
        "curation_status.rejected",
        "statement_status.draft",
        "statement_status.published",
        "statement_status.closed",
        "language.python",
        "language.cpp",
        "language.java",
        "language.rust",
        "language.c",
        "language.go",
        "io_mode.stdin",
        "io_mode.files",
        "io_mode.both",
        "comparison_type.exact",
        "comparison_type.numeric_tolerance",
        "comparison_type.unordered_lines",
        "comparison_type.file_diff",
        "comparison_type.custom_evaluator",
        "submission_status.queued",
        "submission_status.compiling",
        "submission_status.running",
        "submission_status.scored",
        "submission_status.failed",
        "subtask_verdict.correct",
        "subtask_verdict.wrong_answer",
        "subtask_verdict.time_limit_exceeded",
        "subtask_verdict.memory_limit_exceeded",
        "subtask_verdict.runtime_error",
        "subtask_verdict.crash",
        "subtask_verdict.compile_error",
        "curation_decision.pending",
        "curation_decision.approved",
        "curation_decision.rejected",
        "practice_session_status.active",
        "practice_session_status.summary",
        "practice_session_status.abandoned",
        "contest_status.draft",
        "contest_status.published",
        "contest_status.finished",
        "contest_status.cancelled",
        "contest_visibility.public",
        "contest_visibility.private",
    ];
    for label in expected {
        assert!(
            enums.contains(&label.to_string()),
            "missing enum label {label}"
        );
    }

    db.cleanup().await;
}

#[tokio::test]
async fn updated_at_triggers_exist_on_every_mutable_table() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    for table in [
        "users",
        "statements",
        "subtasks",
        "submissions",
        "judge_runs",
        "curation_requests",
        "rate_limit_configs",
    ] {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pg_trigger
              WHERE tgname = $1
                AND tgrelid = $2::regclass
                AND NOT tgisinternal",
        )
        .bind(format!("{table}_set_updated_at"))
        .bind(table)
        .fetch_one(&db.pool)
        .await
        .unwrap();
        assert_eq!(
            count, 1,
            "expected exactly one updated_at trigger on {table}"
        );
    }

    db.cleanup().await;
}

#[tokio::test]
async fn rate_limit_default_is_fifteen_per_hour() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let value: Option<i32> = sqlx::query_scalar(
        "SELECT value FROM rate_limit_configs WHERE key = 'submission_per_user_hour'",
    )
    .fetch_optional(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        value,
        Some(15),
        "default submission rate limit must be 15/hour"
    );

    db.exec("UPDATE rate_limit_configs SET value = 5 WHERE key = 'submission_per_user_hour'")
        .await;
    let value: Option<i32> = sqlx::query_scalar(
        "SELECT value FROM rate_limit_configs WHERE key = 'submission_per_user_hour'",
    )
    .fetch_optional(&db.pool)
    .await
    .unwrap();
    assert_eq!(value, Some(5), "rate limit config must be admin-editable");

    db.cleanup().await;
}

#[tokio::test]
async fn unique_constraints_are_enforced() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    db.exec(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('dup@example.com', 'hash', 'dup-user', 'user')",
    )
    .await;

    // unique email
    db.expect_reject(
        "INSERT INTO users (email, password_hash, handle)
         VALUES ('dup@example.com', 'hash', 'other-user')",
    )
    .await;
    // unique handle
    db.expect_reject(
        "INSERT INTO users (email, password_hash, handle)
         VALUES ('other@example.com', 'hash', 'dup-user')",
    )
    .await;

    db.exec(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('dup-slug', 't', '# t', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'dup@example.com'))",
    )
    .await;
    db.expect_reject(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('dup-slug', 't2', '# t', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'dup@example.com'))",
    )
    .await;

    db.cleanup().await;
}

#[tokio::test]
async fn subtask_rules_are_enforced() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    db.exec(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('author@example.com', 'hash', 'author', 'user')",
    )
    .await;
    db.exec(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('subtask-rules', 't', '# t', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'author@example.com'))",
    )
    .await;
    let statement_id: String =
        sqlx::query_scalar("SELECT id::text FROM statements WHERE slug = 'subtask-rules'")
            .fetch_one(&db.pool)
            .await
            .unwrap();

    let insert = |position: i32,
                  is_example: bool,
                  weight: f64,
                  comparison: &str,
                  input: &str,
                  output: &str| {
        let hidden = !is_example;
        format!(
            "INSERT INTO subtasks (statement_id, position, is_example, hidden, weight, comparison,
                                    input_text, expected_output, time_target_ms, time_limit_ms, memory_limit_mb)
             VALUES ('{statement_id}', {position}, {is_example}, {hidden}, {weight}, '{comparison}',
                     '{input}', '{output}', 1000, 5000, 128)"
        )
    };

    // A valid first subtask: the example (visible, with input + expected output).
    db.exec(&insert(0, true, 1.0, "exact", "data", "ok")).await;
    // A valid hidden graded subtask.
    db.exec(&insert(1, false, 1.0, "exact", "data", "x")).await;

    // unique position per statement
    db.expect_reject(&insert(1, false, 1.0, "exact", "data", "y"))
        .await;
    // negative position is invalid
    db.expect_reject(&insert(-1, false, 1.0, "exact", "data", "z"))
        .await;
    // zero weight is invalid
    db.expect_reject(&insert(2, false, 0.0, "exact", "data", "w"))
        .await;
    // invalid comparison enum value is rejected
    db.expect_reject(&insert(3, false, 1.0, "fuzzy_match", "data", "x"))
        .await;

    // numeric tolerance requires a tolerance value
    db.expect_reject(
        format!(
            "INSERT INTO subtasks (statement_id, position, comparison, expected_output,
                                    time_target_ms, time_limit_ms, memory_limit_mb)
             VALUES ('{statement_id}', 4, 'numeric_tolerance', 'x', 1000, 5000, 128)"
        )
        .as_str(),
    )
    .await;
    // ...but a tolerance value with another comparison is fine
    db.exec(&format!(
        "INSERT INTO subtasks (statement_id, position, comparison, tolerance, input_text,
                                expected_output, time_target_ms, time_limit_ms, memory_limit_mb)
         VALUES ('{statement_id}', 5, 'exact', 0.5, 'data', 'x', 1000, 5000, 128)"
    ))
    .await;

    // zero/negative time and memory limits are invalid
    for (target, limit, memory) in [
        (0, 5000, 128),
        (1000, 0, 128),
        (1000, 500, 128), // limit below target
        (1000, 5000, 0),
        (1000, 5000, -5),
    ] {
        db.expect_reject(&format!(
            "INSERT INTO subtasks (statement_id, position, time_target_ms, time_limit_ms, memory_limit_mb)
             VALUES ('{statement_id}', 6, {target}, {limit}, {memory})"
        ))
        .await;
    }

    // is_example and hidden must agree (the example is the visible one)
    db.expect_reject(&format!(
        "INSERT INTO subtasks (statement_id, position, is_example, hidden, expected_output,
                                time_target_ms, time_limit_ms, memory_limit_mb)
         VALUES ('{statement_id}', 7, true, true, 'x', 1000, 5000, 128)"
    ))
    .await;
    // a subtask must define both input and expected output
    db.expect_reject(&format!(
        "INSERT INTO subtasks (statement_id, position, time_target_ms, time_limit_ms, memory_limit_mb)
         VALUES ('{statement_id}', 8, 1000, 5000, 128)"
    ))
    .await;

    db.cleanup().await;
}

#[tokio::test]
async fn seed_bin_creates_admin_user() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_seed"))
        .env("DATABASE_URL", &db.url)
        .env("SEED_ADMIN_EMAIL", "seed-admin@example.com")
        .env("SEED_ADMIN_PASSWORD", "seed-pass")
        .output()
        .expect("failed to run seed bin");
    assert!(
        output.status.success(),
        "seed bin failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let (hash, role): (String, String) = sqlx::query_as(
        "SELECT password_hash, role::text FROM users WHERE email = 'seed-admin@example.com'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(
        hash.starts_with("$argon2id$"),
        "password must be stored as an argon2id hash"
    );
    assert_eq!(role, "admin");

    db.cleanup().await;
}

/// Phase 17: migration 0007 must apply cleanly to a database that already
/// holds data (the dev/prod upgrade path), not just a fresh one:
///   * every pre-existing subtask row is backfilled `is_current = TRUE`;
///   * the old per-statement position UNIQUE constraint is gone and the
///     partial unique index `WHERE is_current` replaces it — superseded rows
///     may share positions with the current set, current rows may not;
///   * the Phase 18 `closed_*` columns exist and are nullable.
#[tokio::test]
async fn migration_0007_applies_on_a_database_with_data() {
    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0007_test_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    // --- stage 1: apply migrations 0001–0006 only (the pre-Phase-17 schema)
    // into a temp dir, so the migrator sees exactly the old migration set.
    // Checksums are content-derived, so the full migrator below recognises
    // these six as already applied and runs only 0007.
    let staged_dir = std::env::temp_dir().join(format!(
        "prepass-schema-staged-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&staged_dir).expect("create staged migrations dir");
    for name in [
        "0001_init.sql",
        "0002_judging.sql",
        "0003_curation.sql",
        "0004_submissions_failure_reason.sql",
        "0005_sessions_audit_rate_limits.sql",
        "0006_languages_rust_c_go.sql",
    ] {
        std::fs::copy(migrations_dir().join(name), staged_dir.join(name))
            .unwrap_or_else(|e| panic!("copy {name}: {e}"));
    }
    sqlx::migrate::Migrator::new(staged_dir.clone())
        .await
        .expect("load staged migrations")
        .run(&pool)
        .await
        .expect("apply migrations 0001-0006");

    // --- stage 2: data that must survive the ALTER (the upgrade path).
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('upgrade@example.com', 'hash', 'upgrade-user', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert user");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('upgrade-target', 't', '# t', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'upgrade@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");
    for position in 0..3 {
        sqlx::query(
            "INSERT INTO subtasks (statement_id, position, is_example, hidden, input_text,
                                    expected_output, time_target_ms, time_limit_ms, memory_limit_mb)
             VALUES ($1, $2, $3, $4, 'data', 'ok', 1000, 5000, 128)",
        )
        .bind(statement_id)
        .bind(position)
        .bind(position == 0)
        .bind(position != 0)
        .execute(&pool)
        .await
        .expect("insert pre-17 subtask");
    }

    // --- stage 3: apply the full migration set — only 0007 runs.
    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migration 0007 on a database with data");

    // Backfill: every pre-existing row is current.
    let non_current: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subtasks WHERE statement_id = $1 AND is_current IS NOT TRUE",
    )
    .bind(statement_id)
    .fetch_one(&pool)
    .await
    .expect("count non-current");
    assert_eq!(
        non_current, 0,
        "0007 must backfill every existing row to is_current"
    );

    // The old constraint is gone; the partial index exists.
    let old_constraint: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pg_constraint WHERE conname = 'subtasks_statement_id_position_uniq'",
    )
    .fetch_one(&pool)
    .await
    .expect("check old constraint");
    assert_eq!(
        old_constraint, 0,
        "the old position UNIQUE constraint must be dropped"
    );
    let partial_index: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pg_indexes
         WHERE indexname = 'subtasks_statement_id_position_current_uniq'
           AND indexdef LIKE '%WHERE is_current%'",
    )
    .fetch_one(&pool)
    .await
    .expect("check partial index");
    assert_eq!(partial_index, 1, "the partial unique index must exist");

    // Phase 18 columns exist, nullable, no default.
    let closed_cols: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM information_schema.columns
         WHERE table_name = 'statements'
           AND column_name IN ('closed_by', 'closed_at', 'closed_reason')
           AND is_nullable = 'YES'",
    )
    .fetch_one(&pool)
    .await
    .expect("check closed columns");
    assert_eq!(
        closed_cols, 3,
        "closed_by/closed_at/closed_reason must exist and be nullable"
    );

    // --- stage 4: the supersede shape the edit path uses must work on the
    // upgraded rows — mark current FALSE, re-insert the same positions.
    sqlx::query(
        "UPDATE subtasks SET is_current = FALSE WHERE statement_id = $1 AND is_current = TRUE",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("supersede");
    for position in 0..3 {
        sqlx::query(
            "INSERT INTO subtasks (statement_id, position, is_example, hidden, input_text,
                                    expected_output, time_target_ms, time_limit_ms, memory_limit_mb)
             VALUES ($1, $2, $3, $4, 'new data', 'new ok', 1000, 5000, 128)",
        )
        .bind(statement_id)
        .bind(position)
        .bind(position == 0)
        .bind(position != 0)
        .execute(&pool)
        .await
        .unwrap_or_else(|e| {
            panic!("the new current set must fit the same positions after superseding: {e}")
        });
    }

    // A second current row at an existing current position is still rejected.
    let dup = sqlx::query(
        "INSERT INTO subtasks (statement_id, position, is_example, hidden, input_text,
                                expected_output, time_target_ms, time_limit_ms, memory_limit_mb)
         VALUES ($1, 0, false, true, 'x', 'y', 1000, 5000, 128)",
    )
    .bind(statement_id)
    .execute(&pool)
    .await;
    assert!(
        dup.is_err(),
        "the partial unique index must reject duplicate current positions"
    );

    // Superseded rows may share positions freely (history accumulates).
    sqlx::query(
        "INSERT INTO subtasks (statement_id, position, is_example, hidden, input_text,
                                expected_output, time_target_ms, time_limit_ms, memory_limit_mb,
                                is_current)
         VALUES ($1, 0, false, true, 'x', 'y', 1000, 5000, 128, FALSE)",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("superseded rows must not collide");

    let _ = std::fs::remove_dir_all(&staged_dir);
    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

/// Phase 19: migration 0008 must apply cleanly to a database that already
/// holds data (the dev/prod upgrade path), not just a fresh one:
///   * every pre-existing statement is backfilled with revision 1 = its
///     CURRENT content (superseded subtask rows are NOT in the snapshot);
///   * the snapshot carries the full review content and NO lifecycle fields
///     (Phase 18 handoff — revisions record content only);
///   * the SQL-built snapshot keys match the Rust `RevisionSnapshot` DTO
///     contract (language/io_mode/comparison serialize as their enum labels);
///   * `curation_requests.revision_no` exists and is nullable (legacy rows).
#[tokio::test]
async fn migration_0008_backfills_existing_statements() {
    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0008_test_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    // --- stage 1: apply migrations 0001–0007 only (the pre-Phase-19 schema).
    let staged_dir = std::env::temp_dir().join(format!(
        "prepass-schema-staged-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&staged_dir).expect("create staged migrations dir");
    for name in [
        "0001_init.sql",
        "0002_judging.sql",
        "0003_curation.sql",
        "0004_submissions_failure_reason.sql",
        "0005_sessions_audit_rate_limits.sql",
        "0006_languages_rust_c_go.sql",
        "0007_statement_integrity.sql",
    ] {
        std::fs::copy(migrations_dir().join(name), staged_dir.join(name))
            .unwrap_or_else(|e| panic!("copy {name}: {e}"));
    }
    sqlx::migrate::Migrator::new(staged_dir.clone())
        .await
        .expect("load staged migrations")
        .run(&pool)
        .await
        .expect("apply migrations 0001-0007");

    // --- stage 2: pre-Phase-19 data (the upgrade path): a statement with a
    // current set AND a superseded row (must NOT land in the snapshot).
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('upgrade19@example.com', 'hash', 'upgrade19', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert user");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id, reference_solutions)
         VALUES ('upgrade19-target', 't19', '# t19', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'upgrade19@example.com'),
                 '[{\"language\": \"python\", \"source\": \"print(1)\"}]'::jsonb)
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");
    for (position, expected) in [(0, "cur0"), (1, "cur1")] {
        sqlx::query(
            "INSERT INTO subtasks (statement_id, position, is_example, hidden, input_text,
                                    expected_output, time_target_ms, time_limit_ms, memory_limit_mb)
             VALUES ($1, $2, $3, $4, 'data', $5, 1000, 5000, 128)",
        )
        .bind(statement_id)
        .bind(position)
        .bind(position == 0)
        .bind(position != 0)
        .bind(expected)
        .execute(&pool)
        .await
        .expect("insert pre-19 subtask");
    }
    // A superseded row at position 0 — history, not current content.
    sqlx::query(
        "INSERT INTO subtasks (statement_id, position, is_example, hidden, input_text,
                                expected_output, time_target_ms, time_limit_ms, memory_limit_mb,
                                is_current)
         VALUES ($1, 0, false, true, 'old', 'superseded', 1000, 5000, 128, FALSE)",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert superseded subtask");

    // --- stage 3: apply the full migration set — only 0008 runs.
    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migration 0008 on a database with data");

    // The backfill: exactly one revision (number 1) for the statement.
    let revision_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM statement_revisions WHERE statement_id = $1")
            .bind(statement_id)
            .fetch_one(&pool)
            .await
            .expect("count revisions");
    assert_eq!(
        revision_count, 1,
        "0008 must backfill revision 1 per statement"
    );

    let (revision_no, snapshot): (i32, serde_json::Value) = sqlx::query_as(
        "SELECT revision_no, snapshot FROM statement_revisions WHERE statement_id = $1",
    )
    .bind(statement_id)
    .fetch_one(&pool)
    .await
    .expect("read backfilled revision");
    assert_eq!(revision_no, 1);

    // Snapshot keys = the Rust RevisionSnapshot contract — and NO lifecycle
    // fields (Phase 18 handoff: content only).
    let mut keys: Vec<_> = snapshot.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "io_mode",
            "language",
            "reference_solutions",
            "statement_md",
            "subtasks",
            "title"
        ]
    );

    // Current content only: 2 subtasks in position order, the superseded
    // row's expected output absent.
    let subtasks = snapshot["subtasks"].as_array().unwrap();
    assert_eq!(subtasks.len(), 2, "superseded rows must not be snapshotted");
    assert_eq!(subtasks[0]["position"], 0);
    assert_eq!(subtasks[1]["position"], 1);
    assert_eq!(subtasks[0]["expected_output"], "cur0");
    assert_eq!(subtasks[1]["expected_output"], "cur1");
    assert!(
        !snapshot.to_string().contains("superseded"),
        "the superseded row must not appear in the snapshot"
    );

    // Enum labels serialize exactly as the Rust DTOs expect (lowercase /
    // snake_case — migrations 0001/0006 labels match serde).
    assert_eq!(snapshot["language"], "python");
    assert_eq!(snapshot["io_mode"], "stdin");
    assert_eq!(snapshot["reference_solutions"][0]["language"], "python");

    // The curation pin column exists and is nullable (legacy rows).
    let pin: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM information_schema.columns
          WHERE table_name = 'curation_requests' AND column_name = 'revision_no'
            AND is_nullable = 'YES'",
    )
    .fetch_one(&pool)
    .await
    .expect("check revision_no column");
    assert_eq!(
        pin, 1,
        "curation_requests.revision_no must exist and be nullable"
    );

    let _ = std::fs::remove_dir_all(&staged_dir);
    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

/// Phase 19 (review addition): the SQL-built backfill snapshot must
/// deserialize into the Rust `RevisionSnapshot` DTO — the exact contract the
/// revision endpoints serve (`RevisionRow` decodes `snapshot` via
/// `SqlxJson<RevisionSnapshot>`). The sibling test pins the top-level key
/// set; this one pins the FULL shape against the DTO itself, on the WIDEST
/// possible content (every optional subtask column populated: io_mode
/// override + file payloads, numeric tolerance, custom evaluator
/// source/args; a post-0006 language to pin the 0006 enum labels too).
/// Without this, a key rename on either side would 500 every backfilled
/// statement's revision list/detail with no test coverage.
#[tokio::test]
async fn migration_0008_backfilled_snapshot_deserializes_into_the_rust_dto() {
    use prepass_api::models::{ComparisonType, IoMode, Language, RevisionSnapshot};

    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0008_dto_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    // --- stage 1: apply migrations 0001–0007 only (the pre-Phase-19 schema).
    let staged_dir = std::env::temp_dir().join(format!(
        "prepass-schema-staged-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&staged_dir).expect("create staged migrations dir");
    for name in [
        "0001_init.sql",
        "0002_judging.sql",
        "0003_curation.sql",
        "0004_submissions_failure_reason.sql",
        "0005_sessions_audit_rate_limits.sql",
        "0006_languages_rust_c_go.sql",
        "0007_statement_integrity.sql",
    ] {
        std::fs::copy(migrations_dir().join(name), staged_dir.join(name))
            .unwrap_or_else(|e| panic!("copy {name}: {e}"));
    }
    sqlx::migrate::Migrator::new(staged_dir.clone())
        .await
        .expect("load staged migrations")
        .run(&pool)
        .await
        .expect("apply migrations 0001-0007");

    // --- stage 2: pre-Phase-19 data with the WIDEST content shape: a
    // post-0006 language, a reference solution, and one subtask per optional
    // column combination (plain exact / files override + file payloads /
    // numeric tolerance / custom evaluator).
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('dto19@example.com', 'hash', 'dto19', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert user");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id, reference_solutions)
         VALUES ('dto19-target', 't19-dto', '# t19', 'rust', 'stdin',
                 (SELECT id FROM users WHERE email = 'dto19@example.com'),
                 '[{\"language\": \"rust\", \"source\": \"fn main() {}\"}]'::jsonb)
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");

    // Position 0 — example, plain stdin/exact (all optional columns NULL).
    sqlx::query(
        "INSERT INTO subtasks (statement_id, position, is_example, hidden, input_text,
                                expected_output, time_target_ms, time_limit_ms, memory_limit_mb)
         VALUES ($1, 0, true, false, 'seed\n', 'seed-out\n', 100, 500, 128)",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert plain subtask");
    // Position 1 — hidden, per-subtask io_mode override + file payloads,
    // file_diff comparison.
    sqlx::query(
        "INSERT INTO subtasks (statement_id, position, is_example, hidden, io_mode,
                                input_files, expected_files, comparison,
                                time_target_ms, time_limit_ms, memory_limit_mb)
         VALUES ($1, 1, false, true, 'files',
                 '[{\"path\": \"in/a.txt\", \"content_b64\": \"c2VlZA==\"}]'::jsonb,
                 '[{\"path\": \"out/a.txt\", \"content_b64\": \"b3V0\"}]'::jsonb,
                 'file_diff', 100, 500, 128)",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert files subtask");
    // Position 2 — hidden, numeric tolerance.
    sqlx::query(
        "INSERT INTO subtasks (statement_id, position, is_example, hidden, input_text,
                                expected_output, comparison, tolerance,
                                time_target_ms, time_limit_ms, memory_limit_mb)
         VALUES ($1, 2, false, true, '1.0\n', '1.0\n', 'numeric_tolerance', 0.001,
                 100, 500, 128)",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert tolerance subtask");
    // Position 3 — hidden, custom evaluator (source + args).
    sqlx::query(
        "INSERT INTO subtasks (statement_id, position, is_example, hidden, input_text,
                                expected_output, comparison, evaluator_source, evaluator_args,
                                time_target_ms, time_limit_ms, memory_limit_mb)
         VALUES ($1, 3, false, true, 'x\n', 'x\n', 'custom_evaluator',
                 'def check(actual, expected): return 1', '{\"weight\": 2}'::jsonb,
                 100, 500, 128)",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert evaluator subtask");

    // --- stage 3: apply the full migration set — only 0008 runs.
    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migration 0008 on a database with data");

    // The backfilled snapshot must deserialize into the DTO the endpoints
    // serve — this is the SQL-built ↔ Rust-contract seam.
    let snapshot: serde_json::Value =
        sqlx::query_scalar("SELECT snapshot FROM statement_revisions WHERE statement_id = $1")
            .bind(statement_id)
            .fetch_one(&pool)
            .await
            .expect("read backfilled snapshot");

    let dto: RevisionSnapshot = serde_json::from_value(snapshot.clone()).unwrap_or_else(|e| {
        panic!(
            "the SQL-built backfill snapshot must deserialize into RevisionSnapshot: {e}\n{snapshot}"
        )
    });

    // Statement-level fields.
    assert_eq!(dto.title, "t19-dto");
    assert_eq!(dto.statement_md, "# t19");
    assert_eq!(
        dto.language,
        Language::Rust,
        "0006 enum labels must match serde"
    );
    assert_eq!(dto.io_mode, IoMode::Stdin);
    assert_eq!(dto.reference_solutions.len(), 1);
    assert_eq!(dto.reference_solutions[0].language, Language::Rust);
    assert_eq!(dto.reference_solutions[0].source, "fn main() {}");

    // The subtask key set = the RevisionSubtask DTO contract (15 keys).
    let subtasks = snapshot["subtasks"].as_array().unwrap();
    assert_eq!(subtasks.len(), 4);
    let mut keys: Vec<_> = subtasks[0].as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "comparison",
            "evaluator_args",
            "evaluator_source",
            "expected_files",
            "expected_output",
            "input_files",
            "input_text",
            "io_mode",
            "is_example",
            "memory_limit_mb",
            "position",
            "time_limit_ms",
            "time_target_ms",
            "tolerance",
            "weight",
        ],
        "the backfilled subtask keys must match the RevisionSubtask DTO"
    );

    // Option handling: NULL columns → None; populated columns → Some.
    assert!(dto.subtasks[0].io_mode.is_none());
    assert!(dto.subtasks[0].input_files.is_none());
    assert!(dto.subtasks[0].expected_files.is_none());
    assert!(dto.subtasks[0].tolerance.is_none());
    assert!(dto.subtasks[0].evaluator_source.is_none());
    assert!(dto.subtasks[0].evaluator_args.is_none());
    assert_eq!(dto.subtasks[0].comparison, ComparisonType::Exact);
    assert_eq!(dto.subtasks[0].input_text.as_deref(), Some("seed\n"));
    assert_eq!(
        dto.subtasks[0].expected_output.as_deref(),
        Some("seed-out\n")
    );

    assert_eq!(dto.subtasks[1].io_mode, Some(IoMode::Files));
    assert_eq!(dto.subtasks[1].comparison, ComparisonType::FileDiff);
    let input_files = dto.subtasks[1].input_files.as_ref().unwrap();
    assert_eq!(input_files.len(), 1);
    assert_eq!(input_files[0].path, "in/a.txt");
    assert_eq!(input_files[0].content_b64, "c2VlZA==");
    let expected_files = dto.subtasks[1].expected_files.as_ref().unwrap();
    assert_eq!(expected_files[0].path, "out/a.txt");
    assert_eq!(expected_files[0].content_b64, "b3V0");

    assert_eq!(dto.subtasks[2].comparison, ComparisonType::NumericTolerance);
    assert_eq!(dto.subtasks[2].tolerance, Some(0.001));

    assert_eq!(dto.subtasks[3].comparison, ComparisonType::CustomEvaluator);
    assert_eq!(
        dto.subtasks[3].evaluator_source.as_deref(),
        Some("def check(actual, expected): return 1")
    );
    assert_eq!(
        dto.subtasks[3].evaluator_args,
        Some(serde_json::json!({ "weight": 2 }))
    );

    let _ = std::fs::remove_dir_all(&staged_dir);
    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

// ---------------------------------------------------------------- Phase 20 (migration 0009)

#[tokio::test]
async fn migration_0009_applies_on_a_database_with_data_and_enforces_its_rules() {
    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0009_test_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    // --- stage 1: apply migrations 0001–0008 only (the pre-Phase-20 schema).
    let staged_dir = std::env::temp_dir().join(format!(
        "prepass-schema-staged-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&staged_dir).expect("create staged migrations dir");
    for name in [
        "0001_init.sql",
        "0002_judging.sql",
        "0003_curation.sql",
        "0004_submissions_failure_reason.sql",
        "0005_sessions_audit_rate_limits.sql",
        "0006_languages_rust_c_go.sql",
        "0007_statement_integrity.sql",
        "0008_revisions.sql",
    ] {
        std::fs::copy(migrations_dir().join(name), staged_dir.join(name))
            .unwrap_or_else(|e| panic!("copy {name}: {e}"));
    }
    sqlx::migrate::Migrator::new(staged_dir.clone())
        .await
        .expect("load staged migrations")
        .run(&pool)
        .await
        .expect("apply migrations 0001-0008");

    // --- stage 2: pre-Phase-20 data (a statement that 0009 must not touch).
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v20@example.com', 'hash', 'v20', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert user");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v20-target', 't20', '# t20', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v20@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");

    // --- stage 3: apply the full migration set — only 0009 runs.
    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migration 0009 on a database with data");

    // The enum exists with exactly the four documented labels.
    let labels: Vec<String> = sqlx::query_scalar(
        "SELECT e.enumlabel FROM pg_enum e \
         JOIN pg_type t ON t.oid = e.enumtypid WHERE t.typname = 'statement_validation_status' \
         ORDER BY e.enumsortorder",
    )
    .fetch_all(&pool)
    .await
    .expect("read enum labels");
    assert_eq!(labels, vec!["running", "passed", "failed", "error"]);

    // The rate-limit key is seeded (the validate endpoint's budget).
    let limit: Option<i32> = sqlx::query_scalar(
        "SELECT value FROM rate_limit_configs WHERE key = 'statement_validate_per_user_hour'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read rate-limit key");
    assert_eq!(limit, Some(10));

    // A running row inserts fine...
    sqlx::query(
        "INSERT INTO statement_validations (statement_id, status, requested_by)
         VALUES ($1, 'running', (SELECT id FROM users WHERE email = 'v20@example.com'))",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert running validation");

    // ...but a SECOND running row for the same statement violates the
    // partial unique index (the API's 409 race backstop).
    let dup = sqlx::query(
        "INSERT INTO statement_validations (statement_id, status, requested_by)
         VALUES ($1, 'running', (SELECT id FROM users WHERE email = 'v20@example.com'))",
    )
    .bind(statement_id)
    .execute(&pool)
    .await;
    assert!(
        dup.is_err(),
        "the one-running-per-statement index must reject the second row"
    );

    // ...while a terminal row alongside a running one is fine (the index
    // only covers status = 'running').
    sqlx::query(
        "INSERT INTO statement_validations (statement_id, status, passed, requested_by)
         VALUES ($1, 'passed', true, (SELECT id FROM users WHERE email = 'v20@example.com'))",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert passed validation alongside running");

    // The "latest per statement" index exists (the polling endpoint's
    // ORDER BY created_at DESC LIMIT 1 is an index scan).
    let idx: Option<String> = sqlx::query_scalar(
        "SELECT indexname FROM pg_indexes \
         WHERE tablename = 'statement_validations' AND indexname = 'statement_validations_statement_created_idx'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read indexes");
    assert!(
        idx.is_some(),
        "the (statement_id, created_at DESC) index must exist"
    );

    // The statement cascade removes the validation rows (no orphans).
    sqlx::query("DELETE FROM statements WHERE id = $1")
        .bind(statement_id)
        .execute(&pool)
        .await
        .expect("delete statement");
    let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM statement_validations")
        .fetch_one(&pool)
        .await
        .expect("count validations");
    assert_eq!(remaining, 0);

    let _ = std::fs::remove_dir_all(&staged_dir);
    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

#[tokio::test]
async fn migration_0009_validation_jsonb_deserializes_into_the_rust_dto() {
    use prepass_api::models::{SubtaskVerdict, ValidationDetail, ValidationSubtaskResult};

    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0009_dto_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migrations");

    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v20dto@example.com', 'hash', 'v20dto', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert user");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v20dto-target', 't20-dto', '# t20', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v20dto@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");

    // A validation row carrying the SQL-built jsonb in the EXACT shapes the
    // worker persists (check.rs build_validation_detail /
    // build_validation_per_subtask) — the SQL-built ↔ Rust-contract seam
    // that protects every validation row from a key rename.
    sqlx::query(
        r#"INSERT INTO statement_validations (statement_id, status, passed, detail, per_subtask, requested_by)
           VALUES (
             $1, 'failed', false,
             '{
                "failures": [
                  {
                    "solution_index": 0,
                    "language": "python",
                    "position": 1,
                    "is_example": false,
                    "verdict": "wrong_answer",
                    "reason": "output mismatch (expected 3 bytes, got 5)"
                  }
                ],
                "reason": null
              }'::jsonb,
             '[
                {
                  "position": 0,
                  "is_example": true,
                  "time_target_ms": 100,
                  "results": [
                    {
                      "solution_index": 0,
                      "language": "python",
                      "verdict": "correct",
                      "time_ms": 42,
                      "memory_kb": 1024,
                      "exceeds_time_target": false
                    }
                  ]
                }
              ]'::jsonb,
             (SELECT id FROM users WHERE email = 'v20dto@example.com')
           )"#,
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert validation row");

    let detail_json: serde_json::Value =
        sqlx::query_scalar("SELECT detail FROM statement_validations WHERE statement_id = $1")
            .bind(statement_id)
            .fetch_one(&pool)
            .await
            .expect("read detail json");

    let detail: ValidationDetail =
        serde_json::from_value(detail_json.clone()).unwrap_or_else(|e| {
            panic!("the worker-shaped detail jsonb must deserialize into ValidationDetail: {e}\n{detail_json}")
        });
    assert_eq!(detail.failures.len(), 1);
    assert_eq!(detail.failures[0].solution_index, 0);
    assert_eq!(detail.failures[0].position, 1);
    assert_eq!(detail.failures[0].verdict, SubtaskVerdict::WrongAnswer);
    assert!(detail.reason.is_none());

    let per_subtask_json: serde_json::Value =
        sqlx::query_scalar("SELECT per_subtask FROM statement_validations WHERE statement_id = $1")
            .bind(statement_id)
            .fetch_one(&pool)
            .await
            .expect("read per_subtask json");

    let per_subtask: Vec<ValidationSubtaskResult> =
        serde_json::from_value(per_subtask_json.clone()).unwrap_or_else(|e| {
            panic!(
                "the worker-shaped per_subtask jsonb must deserialize into the DTOs: {e}\n{per_subtask_json}"
            )
        });
    assert_eq!(per_subtask.len(), 1);
    assert_eq!(per_subtask[0].position, 0);
    assert_eq!(per_subtask[0].time_target_ms, 100);
    assert_eq!(per_subtask[0].results.len(), 1);
    assert_eq!(per_subtask[0].results[0].time_ms, Some(42));
    assert_eq!(per_subtask[0].results[0].memory_kb, Some(1024));
    assert!(!per_subtask[0].results[0].exceeds_time_target);

    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

// ---------------------------------------------------------------- Phase 23 (migration 0010)

#[tokio::test]
async fn migration_0010_applies_on_a_database_with_data_and_enforces_its_rules() {
    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0010_test_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    // --- stage 1: apply migrations 0001–0009 only (the pre-Phase-23 schema).
    let staged_dir = std::env::temp_dir().join(format!(
        "prepass-schema-staged-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&staged_dir).expect("create staged migrations dir");
    for name in [
        "0001_init.sql",
        "0002_judging.sql",
        "0003_curation.sql",
        "0004_submissions_failure_reason.sql",
        "0005_sessions_audit_rate_limits.sql",
        "0006_languages_rust_c_go.sql",
        "0007_statement_integrity.sql",
        "0008_revisions.sql",
        "0009_statement_validations.sql",
    ] {
        std::fs::copy(migrations_dir().join(name), staged_dir.join(name))
            .unwrap_or_else(|e| panic!("copy {name}: {e}"));
    }
    sqlx::migrate::Migrator::new(staged_dir.clone())
        .await
        .expect("load staged migrations")
        .run(&pool)
        .await
        .expect("apply migrations 0001-0009");

    // --- stage 2: pre-Phase-23 data (a statement that 0010 must not touch).
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v23@example.com', 'hash', 'v23', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert user");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v23-target', 't23', '# t23', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v23@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");

    // --- stage 3: apply the full migration set — only 0010 runs.
    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migration 0010 on a database with data");

    // The generator columns exist and are nullable (additive — the
    // pre-existing statement keeps NULLs).
    let (gen_source, gen_args): (Option<String>, Option<serde_json::Value>) =
        sqlx::query_as("SELECT generator_source, generator_args FROM statements WHERE id = $1")
            .bind(statement_id)
            .fetch_one(&pool)
            .await
            .expect("read generator columns");
    assert!(gen_source.is_none());
    assert!(gen_args.is_none());

    // Both enums exist with exactly the documented labels.
    let status_labels: Vec<String> = sqlx::query_scalar(
        "SELECT e.enumlabel FROM pg_enum e \
         JOIN pg_type t ON t.oid = e.enumtypid WHERE t.typname = 'statement_generation_status' \
         ORDER BY e.enumsortorder",
    )
    .fetch_all(&pool)
    .await
    .expect("read status enum labels");
    assert_eq!(
        status_labels,
        vec!["running", "completed", "failed", "error"]
    );
    let kind_labels: Vec<String> = sqlx::query_scalar(
        "SELECT e.enumlabel FROM pg_enum e \
         JOIN pg_type t ON t.oid = e.enumtypid WHERE t.typname = 'statement_generation_kind' \
         ORDER BY e.enumsortorder",
    )
    .fetch_all(&pool)
    .await
    .expect("read kind enum labels");
    assert_eq!(kind_labels, vec!["generate", "stress"]);

    // The rate-limit key is seeded (the generator endpoints' budget).
    let limit: Option<i32> = sqlx::query_scalar(
        "SELECT value FROM rate_limit_configs WHERE key = 'statement_generate_per_user_hour'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read rate-limit key");
    assert_eq!(limit, Some(5));

    // The seed_count CHECK rejects out-of-cap counts (the API's 1..=50 as
    // a DB backstop — the subtasks_time_window_chk stance).
    for bad_count in [0i32, 51] {
        let bad = sqlx::query(
            "INSERT INTO statement_generations (statement_id, kind, status, seed_count, requested_by) \
             VALUES ($1, 'generate', 'running', $2, (SELECT id FROM users WHERE email = 'v23@example.com'))",
        )
        .bind(statement_id)
        .bind(bad_count)
        .execute(&pool)
        .await;
        assert!(
            bad.is_err(),
            "seed_count {bad_count} must violate the 1..=50 CHECK"
        );
    }

    // A running row inserts fine...
    sqlx::query(
        "INSERT INTO statement_generations (statement_id, kind, status, seed_count, requested_by) \
         VALUES ($1, 'generate', 'running', 3, (SELECT id FROM users WHERE email = 'v23@example.com'))",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert running generation");

    // ...but a SECOND running row for the same statement violates the
    // partial unique index — for EITHER kind (one generator pipeline at a
    // time per statement; the API's 409 race backstop).
    let dup = sqlx::query(
        "INSERT INTO statement_generations (statement_id, kind, status, seed_count, requested_by) \
         VALUES ($1, 'stress', 'running', 3, (SELECT id FROM users WHERE email = 'v23@example.com'))",
    )
    .bind(statement_id)
    .execute(&pool)
    .await;
    assert!(
        dup.is_err(),
        "the one-running-per-statement index must reject the second row (either kind)"
    );

    // ...while a terminal row alongside a running one is fine (the index
    // only covers status = 'running').
    sqlx::query(
        "INSERT INTO statement_generations (statement_id, kind, status, seed_count, requested_by) \
         VALUES ($1, 'stress', 'completed', 3, (SELECT id FROM users WHERE email = 'v23@example.com'))",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert completed generation alongside running");

    // The "latest per statement" index exists (the polling endpoint's
    // ORDER BY created_at DESC LIMIT 1 is an index scan).
    let idx: Option<String> = sqlx::query_scalar(
        "SELECT indexname FROM pg_indexes \
         WHERE tablename = 'statement_generations' AND indexname = 'statement_generations_statement_created_idx'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read indexes");
    assert!(
        idx.is_some(),
        "the (statement_id, created_at DESC) index must exist"
    );

    // The statement cascade removes the generation rows (no orphans).
    sqlx::query("DELETE FROM statements WHERE id = $1")
        .bind(statement_id)
        .execute(&pool)
        .await
        .expect("delete statement");
    let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM statement_generations")
        .fetch_one(&pool)
        .await
        .expect("count generations");
    assert_eq!(remaining, 0);

    let _ = std::fs::remove_dir_all(&staged_dir);
    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

#[tokio::test]
async fn migration_0010_generation_jsonb_deserializes_into_the_rust_dto() {
    use prepass_api::models::{GenerationDetail, GenerationResult};

    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0010_dto_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migrations");

    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v23dto@example.com', 'hash', 'v23dto', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert user");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id, generator_source)
         VALUES ('v23dto-target', 't23-dto', '# t23', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v23dto@example.com'), 'print(1)')
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");

    // A generation row carrying the SQL-built jsonb in the EXACT shapes the
    // worker persists (generation.rs build_result) — the SQL-built ↔
    // Rust-contract seam that protects every generation row from a key
    // rename. Stress shape (cases + summary present).
    sqlx::query(
        r#"INSERT INTO statement_generations (statement_id, kind, status, seed_count, stress_solution_index, detail, result, requested_by)
           VALUES (
             $1, 'stress', 'completed', 2, 0,
             '{"reason": null}'::jsonb,
             '{
                "candidate_count": 2,
                "seeds": [
                  {
                    "seed": 0,
                    "status": "ok",
                    "reason": null,
                    "generator_exit_code": 0,
                    "input": "3 4",
                    "expected_output": "7",
                    "solutions": [
                      { "solution_index": 0, "language": "python", "ok": true,
                        "time_ms": 42, "memory_kb": 1024, "reason": null }
                    ]
                  },
                  {
                    "seed": 1,
                    "status": "failed",
                    "reason": "generator timed out after 10000 ms (budget 10000 ms)",
                    "generator_exit_code": null,
                    "input": null,
                    "expected_output": null,
                    "solutions": []
                  }
                ],
                "cases": [
                  { "seed": 0, "status": "pass", "reason": null, "time_ms": 39, "memory_kb": 1000 },
                  { "seed": 1, "status": "fail", "reason": "no generated input", "time_ms": null, "memory_kb": null }
                ],
                "summary": { "total": 2, "passed": 1, "failed": 1 }
              }'::jsonb,
             (SELECT id FROM users WHERE email = 'v23dto@example.com')
           )"#,
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert generation row");

    let result_json: serde_json::Value =
        sqlx::query_scalar("SELECT result FROM statement_generations WHERE statement_id = $1")
            .bind(statement_id)
            .fetch_one(&pool)
            .await
            .expect("read result json");

    let result: GenerationResult =
        serde_json::from_value(result_json.clone()).unwrap_or_else(|e| {
            panic!(
                "the worker-shaped result jsonb must deserialize into GenerationResult: {e}\n{result_json}"
            )
        });
    assert_eq!(result.candidate_count, 2);
    assert_eq!(result.seeds.len(), 2);
    assert_eq!(result.seeds[0].seed, 0);
    assert_eq!(result.seeds[0].status, "ok");
    assert_eq!(result.seeds[0].input.as_deref(), Some("3 4"));
    assert_eq!(result.seeds[0].expected_output.as_deref(), Some("7"));
    assert_eq!(result.seeds[0].generator_exit_code, Some(0));
    assert_eq!(result.seeds[0].solutions.len(), 1);
    assert_eq!(result.seeds[0].solutions[0].solution_index, 0);
    assert_eq!(
        result.seeds[0].solutions[0].language,
        prepass_api::models::Language::Python
    );
    assert!(result.seeds[0].solutions[0].ok);
    assert_eq!(result.seeds[0].solutions[0].time_ms, Some(42));
    assert_eq!(result.seeds[1].status, "failed");
    assert!(result.seeds[1]
        .reason
        .as_deref()
        .unwrap()
        .contains("timed out"));
    let cases = result.cases.expect("stress rows carry cases");
    assert_eq!(cases.len(), 2);
    assert_eq!(cases[0].status, "pass");
    assert_eq!(cases[1].status, "fail");
    let summary = result.summary.expect("stress rows carry a summary");
    assert_eq!((summary.total, summary.passed, summary.failed), (2, 1, 1));

    let detail_json: serde_json::Value =
        sqlx::query_scalar("SELECT detail FROM statement_generations WHERE statement_id = $1")
            .bind(statement_id)
            .fetch_one(&pool)
            .await
            .expect("read detail json");
    let detail: GenerationDetail =
        serde_json::from_value(detail_json.clone()).unwrap_or_else(|e| {
            panic!("the worker-shaped detail jsonb must deserialize into GenerationDetail: {e}\n{detail_json}")
        });
    assert!(detail.reason.is_none());

    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

#[tokio::test]
async fn migration_0011_applies_on_a_database_with_data_and_enforces_its_rules() {
    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0011_test_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    // --- stage 1: apply migrations 0001–0010 only (the pre-Phase-24 schema).
    let staged_dir = std::env::temp_dir().join(format!(
        "prepass-schema-staged-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&staged_dir).expect("create staged migrations dir");
    for name in [
        "0001_init.sql",
        "0002_judging.sql",
        "0003_curation.sql",
        "0004_submissions_failure_reason.sql",
        "0005_sessions_audit_rate_limits.sql",
        "0006_languages_rust_c_go.sql",
        "0007_statement_integrity.sql",
        "0008_revisions.sql",
        "0009_statement_validations.sql",
        "0010_test_generators.sql",
    ] {
        std::fs::copy(migrations_dir().join(name), staged_dir.join(name))
            .unwrap_or_else(|e| panic!("copy {name}: {e}"));
    }
    sqlx::migrate::Migrator::new(staged_dir.clone())
        .await
        .expect("load staged migrations")
        .run(&pool)
        .await
        .expect("apply migrations 0001-0010");

    // --- stage 2: pre-Phase-24 data (a request that 0011 must not touch).
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v24@example.com', 'hash', 'v24', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert user");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v24-target', 't24', '# t24', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v24@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");
    let request_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO curation_requests (statement_id, submitter_id, decision)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v24@example.com'), 'pending')
         RETURNING id",
    )
    .bind(statement_id)
    .fetch_one(&pool)
    .await
    .expect("insert curation request");

    // --- stage 3: apply the full migration set — only 0011 runs.
    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migration 0011 on a database with data");

    // The new request columns exist and are nullable (additive — the
    // pre-existing request keeps NULLs).
    let (checklist, seen): (Option<serde_json::Value>, Option<serde_json::Value>) =
        sqlx::query_as("SELECT checklist, comment_seen_by FROM curation_requests WHERE id = $1")
            .bind(request_id)
            .fetch_one(&pool)
            .await
            .expect("read new request columns");
    assert!(checklist.is_none());
    assert!(seen.is_none());

    // The rate-limit key is seeded (the comment endpoints' budget).
    let limit: Option<i32> = sqlx::query_scalar(
        "SELECT value FROM rate_limit_configs WHERE key = 'curation_comment_per_user_hour'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read rate-limit key");
    assert_eq!(limit, Some(20));

    // A comment inserts fine...
    sqlx::query(
        "INSERT INTO curation_comments (request_id, author_id, body)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v24@example.com'), 'hello **world**')",
    )
    .bind(request_id)
    .execute(&pool)
    .await
    .expect("insert comment");

    // ...the body CHECK rejects an empty body and an over-cap body (the
    // API's bounds as DB backstops).
    for bad_body in ["", &"x".repeat(10_001)] {
        let bad = sqlx::query(
            "INSERT INTO curation_comments (request_id, author_id, body)
             VALUES ($1, (SELECT id FROM users WHERE email = 'v24@example.com'), $2)",
        )
        .bind(request_id)
        .bind(bad_body)
        .execute(&pool)
        .await;
        assert!(
            bad.is_err(),
            "body of length {} must violate the 1..=10000 CHECK",
            bad_body.len()
        );
    }
    // Exactly at the cap passes.
    sqlx::query(
        "INSERT INTO curation_comments (request_id, author_id, body)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v24@example.com'), $2)",
    )
    .bind(request_id)
    .bind("y".repeat(10_000))
    .execute(&pool)
    .await
    .expect("cap-length body must insert");

    // The reserved threading column accepts a parent (flat Phase 24 never
    // sets it, but the FK must be live for a future threaded adoption).
    let parent_id: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM curation_comments WHERE body = 'hello **world**'")
            .fetch_one(&pool)
            .await
            .expect("read parent comment");
    sqlx::query(
        "INSERT INTO curation_comments (request_id, author_id, parent_id, body)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v24@example.com'), $2, 'a reply')",
    )
    .bind(request_id)
    .bind(parent_id)
    .execute(&pool)
    .await
    .expect("parent_id self-FK must accept a child");

    // The thread index exists (the list query's ORDER BY is an index scan).
    let idx: Option<String> = sqlx::query_scalar(
        "SELECT indexname FROM pg_indexes \
         WHERE tablename = 'curation_comments' AND indexname = 'curation_comments_request_created_idx'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read indexes");
    assert!(
        idx.is_some(),
        "the (request_id, created_at) index must exist"
    );

    // author_id RESTRICT: the author of a comment cannot be deleted while
    // the row exists (the users-are-never-deleted stance). The commenting
    // user is DIFFERENT from the submitter — the submitter's
    // users→curation_requests CASCADE would otherwise remove the comment
    // rows before the RESTRICT check ever saw them (a vacuous test).
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v24commenter@example.com', 'hash', 'v24commenter', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert commenter");
    sqlx::query(
        "INSERT INTO curation_comments (request_id, author_id, body)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v24commenter@example.com'), 'authored by user two')",
    )
    .bind(request_id)
    .execute(&pool)
    .await
    .expect("insert commenter's comment");
    let restrict = sqlx::query("DELETE FROM users WHERE email = 'v24commenter@example.com'")
        .execute(&pool)
        .await;
    assert!(
        restrict.is_err(),
        "comment author_id must be ON DELETE RESTRICT"
    );

    // The request cascade removes the comments (no orphans).
    sqlx::query("DELETE FROM curation_requests WHERE id = $1")
        .bind(request_id)
        .execute(&pool)
        .await
        .expect("delete request");
    let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM curation_comments")
        .fetch_one(&pool)
        .await
        .expect("count comments");
    assert_eq!(remaining, 0, "the request cascade must remove its comments");

    let _ = std::fs::remove_dir_all(&staged_dir);
    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

#[tokio::test]
async fn migration_0011_checklist_jsonb_deserializes_into_the_rust_dto() {
    use prepass_api::models::EditorialChecklist;

    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0011_dto_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migrations");

    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v24dto@example.com', 'hash', 'v24dto', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert user");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v24dto-target', 't24-dto', '# t24', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v24dto@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");

    // The SQL-built checklist in the EXACT shape the API persists (the
    // typed DTO → jsonb seam — protects every stored checklist from a key
    // rename). Tri-state passed + optional notes, all five fixed keys.
    sqlx::query(
        r#"INSERT INTO curation_requests (statement_id, submitter_id, decision, checklist)
           VALUES (
             $1, (SELECT id FROM users WHERE email = 'v24dto@example.com'), 'pending',
             '{
               "clarity": { "passed": true, "note": null },
               "example_quality": { "passed": false, "note": "the example does not show the negative case" },
               "scorer_correctness": { "passed": false, "note": null },
               "test_coverage": { "passed": null, "note": null },
               "difficulty_fit": { "passed": true, "note": "fits the intended difficulty" }
             }'::jsonb
           )"#,
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert request with checklist");

    let checklist_json: serde_json::Value =
        sqlx::query_scalar("SELECT checklist FROM curation_requests WHERE statement_id = $1")
            .bind(statement_id)
            .fetch_one(&pool)
            .await
            .expect("read checklist json");

    let checklist: EditorialChecklist =
        serde_json::from_value(checklist_json.clone()).unwrap_or_else(|e| {
            panic!(
                "the API-shaped checklist jsonb must deserialize into EditorialChecklist: {e}\n{checklist_json}"
            )
        });
    assert_eq!(checklist.clarity.passed, Some(true));
    assert_eq!(checklist.example_quality.passed, Some(false));
    assert_eq!(
        checklist.example_quality.note.as_deref(),
        Some("the example does not show the negative case")
    );
    assert_eq!(checklist.scorer_correctness.passed, Some(false));
    assert!(checklist.scorer_correctness.note.is_none());
    assert_eq!(checklist.test_coverage.passed, None, "tri-state: untouched");
    assert_eq!(checklist.difficulty_fit.passed, Some(true));

    // The failed-items helper (the reject gate + the author feedback) agrees
    // with the stored shape.
    let failed = checklist.failed_items();
    assert_eq!(failed.len(), 2);
    assert_eq!(failed[0].0, "example_quality");
    assert_eq!(failed[1].0, "scorer_correctness");
    assert!(checklist.has_failures());

    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

// ---------------------------------------------------------------- Phase 25 (migration 0012)

/// Phase 25: migration 0012 must apply cleanly to a database that already
/// holds data (the dev/prod upgrade path), not just a fresh one:
///   * `users.reputation` exists (integer NOT NULL DEFAULT 0) and every
///     pre-existing user backfills to 0; the CHECK rejects negatives;
///   * the `reputation_event_type` enum carries exactly the two documented
///     labels (the contract pin — the API's `ReputationEventType` serde
///     labels must match);
///   * the `reputation_events` dedup shape holds: the partial unique index
///     rejects a SECOND `first_publish` for the same (user, statement) —
///     the "no farming" rule — while allowing a first_publish for a
///     different statement and repeated `curator_accepted` awards (a
///     statement can be curated more than once; each approval awards);
///   * the FK shapes: statement deletion SET NULLs the event's statement
///     reference (the log survives — the spec's rule) and user deletion
///     cascades the events away (the spec's CASCADE choice).
#[tokio::test]
async fn migration_0012_applies_on_a_database_with_data_and_enforces_its_rules() {
    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0012_test_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    // --- stage 1: apply migrations 0001–0011 only (the pre-Phase-25 schema).
    let staged_dir = std::env::temp_dir().join(format!(
        "prepass-schema-staged-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&staged_dir).expect("create staged migrations dir");
    for name in [
        "0001_init.sql",
        "0002_judging.sql",
        "0003_curation.sql",
        "0004_submissions_failure_reason.sql",
        "0005_sessions_audit_rate_limits.sql",
        "0006_languages_rust_c_go.sql",
        "0007_statement_integrity.sql",
        "0008_revisions.sql",
        "0009_statement_validations.sql",
        "0010_test_generators.sql",
        "0011_curation_v2.sql",
    ] {
        std::fs::copy(migrations_dir().join(name), staged_dir.join(name))
            .unwrap_or_else(|e| panic!("copy {name}: {e}"));
    }
    sqlx::migrate::Migrator::new(staged_dir.clone())
        .await
        .expect("load staged migrations")
        .run(&pool)
        .await
        .expect("apply migrations 0001-0011");

    // --- stage 2: pre-Phase-25 data (a user + statement + request that
    // 0012 must not disturb — the upgrade path).
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v25@example.com', 'hash', 'v25', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert user");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v25-target', 't25', '# t25', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v25@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");
    let request_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO curation_requests (statement_id, submitter_id, decision)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v25@example.com'), 'pending')
         RETURNING id",
    )
    .bind(statement_id)
    .fetch_one(&pool)
    .await
    .expect("insert curation request");

    // --- stage 3: apply the full migration set — only 0012 runs.
    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migration 0012 on a database with data");

    // The pre-Phase-25 rows survive 0012 untouched (additive — the request
    // is still pending; 0012 alters nothing but `users`).
    let decision: Option<String> =
        sqlx::query_scalar("SELECT decision::text FROM curation_requests WHERE id = $1")
            .bind(request_id)
            .fetch_optional(&pool)
            .await
            .expect("check request row");
    assert_eq!(
        decision.as_deref(),
        Some("pending"),
        "0012 must not disturb pre-existing curation requests"
    );

    // The backfill: the pre-existing user's reputation is 0 (the column
    // default), integer + NOT NULL + the non-negative CHECK.
    let reputation: i32 =
        sqlx::query_scalar("SELECT reputation FROM users WHERE email = 'v25@example.com'")
            .fetch_one(&pool)
            .await
            .expect("read backfilled reputation");
    assert_eq!(reputation, 0, "0012 must backfill existing users to 0");

    let column: Option<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT data_type, is_nullable, column_default FROM information_schema.columns
         WHERE table_name = 'users' AND column_name = 'reputation'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read reputation column metadata");
    let (data_type, nullable, default) = column.expect("reputation column must exist");
    assert_eq!(data_type, "integer");
    assert_eq!(nullable, "NO");
    assert_eq!(default.as_deref(), Some("0"));

    // The CHECK rejects a negative reputation (the invariant backstop).
    let negative = sqlx::query("UPDATE users SET reputation = -1 WHERE email = 'v25@example.com'")
        .execute(&pool)
        .await;
    assert!(
        negative.is_err(),
        "reputation = -1 must violate the users_reputation_non_negative CHECK"
    );

    // The enum exists with exactly the two documented labels (the contract
    // pin — the API's ReputationEventType serde labels must match).
    let labels: Vec<String> = sqlx::query_scalar(
        "SELECT e.enumlabel FROM pg_enum e \
         JOIN pg_type t ON t.oid = e.enumtypid WHERE t.typname = 'reputation_event_type' \
         ORDER BY e.enumsortorder",
    )
    .fetch_all(&pool)
    .await
    .expect("read reputation enum labels");
    assert_eq!(labels, vec!["curator_accepted", "first_publish"]);

    // A second statement (for the dedup-discrimination assertions).
    let other_statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v25-other', 't25b', '# t25b', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v25@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert second statement");

    // The dedup index: ONE first_publish per (user, statement)...
    sqlx::query(
        "INSERT INTO reputation_events (user_id, statement_id, event_type, delta)
         VALUES ((SELECT id FROM users WHERE email = 'v25@example.com'), $1, 'first_publish', 1)",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert first_publish event");
    let dup = sqlx::query(
        "INSERT INTO reputation_events (user_id, statement_id, event_type, delta)
         VALUES ((SELECT id FROM users WHERE email = 'v25@example.com'), $1, 'first_publish', 1)",
    )
    .bind(statement_id)
    .execute(&pool)
    .await;
    assert!(
        dup.is_err(),
        "the partial unique index must reject a second first_publish for the same (user, statement)"
    );

    // ...while a first_publish for a DIFFERENT statement is fine (the award
    // is per statement, not per user).
    sqlx::query(
        "INSERT INTO reputation_events (user_id, statement_id, event_type, delta)
         VALUES ((SELECT id FROM users WHERE email = 'v25@example.com'), $1, 'first_publish', 1)",
    )
    .bind(other_statement_id)
    .execute(&pool)
    .await
    .expect("first_publish for a different statement must insert");

    // Repeated curator_accepted awards are allowed (NO unique on the type —
    // a statement can be curated more than once over its lifetime and each
    // approval awards; the approval path's idempotency is per request).
    for _ in 0..2 {
        sqlx::query(
            "INSERT INTO reputation_events (user_id, statement_id, event_type, delta)
             VALUES ((SELECT id FROM users WHERE email = 'v25@example.com'), $1, 'curator_accepted', 10)",
        )
        .bind(statement_id)
        .execute(&pool)
        .await
        .expect("repeated curator_accepted awards must insert");
    }

    // The index exists with the documented predicate (the schema pin).
    let index: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes \
         WHERE tablename = 'reputation_events' AND indexname = 'reputation_events_first_publish_uniq'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read indexes");
    let indexdef = index.expect("the partial unique index must exist");
    assert!(
        indexdef.contains("UNIQUE") && indexdef.contains("first_publish"),
        "the index must be UNIQUE on the first_publish predicate: {indexdef}"
    );

    // The statement FK is SET NULL: deleting the statement keeps the event
    // (the log survives — the spec's rule) with a NULL statement reference.
    let events_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM reputation_events")
        .fetch_one(&pool)
        .await
        .expect("count events");
    sqlx::query("DELETE FROM statements WHERE id = $1")
        .bind(other_statement_id)
        .execute(&pool)
        .await
        .expect("delete statement");
    let (remaining, nulled): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*)::bigint, COUNT(*) FILTER (WHERE statement_id IS NULL)::bigint \
         FROM reputation_events",
    )
    .fetch_one(&pool)
    .await
    .expect("count events after statement delete");
    assert_eq!(
        remaining, events_before,
        "statement deletion must NOT destroy the events log (SET NULL)"
    );
    assert_eq!(
        nulled, 1,
        "the deleted statement's event must keep its row, NULLed"
    );

    // The user FK is CASCADE (the spec's shape): deleting the user removes
    // the user's events (unobservable through the app today — no user-delete
    // path — but pinned here as the documented choice). The user's statements
    // go first (statements.author_id is RESTRICT — migration 0001).
    sqlx::query("DELETE FROM statements WHERE id = $1")
        .bind(statement_id)
        .execute(&pool)
        .await
        .expect("delete remaining statement");
    sqlx::query("DELETE FROM users WHERE email = 'v25@example.com'")
        .execute(&pool)
        .await
        .expect("delete user");
    let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM reputation_events")
        .fetch_one(&pool)
        .await
        .expect("count events after user delete");
    assert_eq!(
        remaining, 0,
        "the user cascade must remove the user's events"
    );

    // The pre-Phase-25 request row is gone — but NOT because of anything
    // 0012 did: it went with the STATEMENT cascade (curation_requests
    // .statement_id FK, migration 0003) when v25-target was deleted one
    // step above. The request survived the migration itself (asserted right
    // after stage 3) — 0012 altered nothing but `users`.
    let requests: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM curation_requests WHERE id = $1")
        .bind(request_id)
        .fetch_one(&pool)
        .await
        .expect("check request row");
    assert_eq!(
        requests, 0,
        "the statement cascade removed the request (0012 additive)"
    );

    let _ = std::fs::remove_dir_all(&staged_dir);
    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

#[tokio::test]
async fn migration_0013_applies_on_a_database_with_data_and_enforces_its_rules() {
    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0013_test_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    // --- stage 1: apply migrations 0001–0012 only (the pre-Phase-26 schema).
    let staged_dir = std::env::temp_dir().join(format!(
        "prepass-schema-staged-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&staged_dir).expect("create staged migrations dir");
    for name in [
        "0001_init.sql",
        "0002_judging.sql",
        "0003_curation.sql",
        "0004_submissions_failure_reason.sql",
        "0005_sessions_audit_rate_limits.sql",
        "0006_languages_rust_c_go.sql",
        "0007_statement_integrity.sql",
        "0008_revisions.sql",
        "0009_statement_validations.sql",
        "0010_test_generators.sql",
        "0011_curation_v2.sql",
        "0012_profiles_reputation.sql",
    ] {
        std::fs::copy(migrations_dir().join(name), staged_dir.join(name))
            .unwrap_or_else(|e| panic!("copy {name}: {e}"));
    }
    sqlx::migrate::Migrator::new(staged_dir.clone())
        .await
        .expect("load staged migrations")
        .run(&pool)
        .await
        .expect("apply migrations 0001-0012");

    // --- stage 2: pre-Phase-26 data (a user + two statements that 0013
    // must not disturb — the upgrade path).
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v26@example.com', 'hash', 'v26', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert user");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v26-target', 't26', '# t26', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v26@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");
    let other_statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v26-other', 't26b', '# t26b', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v26@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert second statement");

    // --- stage 3: apply the full migration set — only 0013 runs.
    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migration 0013 on a database with data");

    // The pre-Phase-26 rows survive 0013 untouched (additive).
    let title: Option<String> = sqlx::query_scalar("SELECT title FROM statements WHERE id = $1")
        .bind(statement_id)
        .fetch_optional(&pool)
        .await
        .expect("check statement row");
    assert_eq!(
        title.as_deref(),
        Some("t26"),
        "0013 must not disturb statements"
    );

    // The enum exists with exactly the two documented labels (the contract
    // pin — the API's CollectionVisibility serde labels must match;
    // enumsortorder is the DECLARATION order: public, private).
    let labels: Vec<String> = sqlx::query_scalar(
        "SELECT e.enumlabel FROM pg_enum e \
         JOIN pg_type t ON t.oid = e.enumtypid WHERE t.typname = 'collection_visibility' \
         ORDER BY e.enumsortorder",
    )
    .fetch_all(&pool)
    .await
    .expect("read collection_visibility enum labels");
    assert_eq!(labels, vec!["public", "private"]);

    // ---- favorites: the unique (user, statement) pair + the filter index.
    sqlx::query(
        "INSERT INTO favorites (user_id, statement_id)
         VALUES ((SELECT id FROM users WHERE email = 'v26@example.com'), $1)",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert favorite");
    let dup_favorite = sqlx::query(
        "INSERT INTO favorites (user_id, statement_id)
         VALUES ((SELECT id FROM users WHERE email = 'v26@example.com'), $1)",
    )
    .bind(statement_id)
    .execute(&pool)
    .await;
    assert!(
        dup_favorite.is_err(),
        "UNIQUE (user_id, statement_id) must reject a duplicate favourite"
    );
    // A favourite for a DIFFERENT statement is fine.
    sqlx::query(
        "INSERT INTO favorites (user_id, statement_id)
         VALUES ((SELECT id FROM users WHERE email = 'v26@example.com'), $1)",
    )
    .bind(other_statement_id)
    .execute(&pool)
    .await
    .expect("favourite for a different statement must insert");

    let index: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes WHERE tablename = 'favorites' AND indexname = 'favorites_statement_idx'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read indexes");
    assert!(
        index
            .expect("favorites_statement_idx must exist")
            .contains("statement_id"),
        "the browse-filter index must key on statement_id"
    );

    // ---- collections: defaults + the official⇒public CHECK + the slug
    // unique + the updated_at trigger.
    let collection_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO collections (owner_id, title, slug)
         VALUES ((SELECT id FROM users WHERE email = 'v26@example.com'), 'Pack', 'pack')
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert collection");
    let (visibility, is_official): (String, bool) =
        sqlx::query_as("SELECT visibility::text, is_official FROM collections WHERE id = $1")
            .bind(collection_id)
            .fetch_one(&pool)
            .await
            .expect("read collection defaults");
    assert_eq!(visibility, "public", "visibility must default to 'public'");
    assert!(!is_official, "is_official must default to FALSE");

    // The CHECK: is_official ⇒ visibility = 'public'.
    let official_private = sqlx::query(
        "INSERT INTO collections (owner_id, title, slug, visibility, is_official)
         VALUES ((SELECT id FROM users WHERE email = 'v26@example.com'), 'Bad', 'bad', 'private', TRUE)",
    )
    .execute(&pool)
    .await;
    assert!(
        official_private.is_err(),
        "collections_official_is_public CHECK must reject official + private"
    );
    // ...while official + public inserts.
    sqlx::query(
        "INSERT INTO collections (owner_id, title, slug, visibility, is_official)
         VALUES ((SELECT id FROM users WHERE email = 'v26@example.com'), 'Official', 'official', 'public', TRUE)",
    )
    .execute(&pool)
    .await
    .expect("official + public must insert");

    // The slug unique constraint.
    let dup_slug = sqlx::query(
        "INSERT INTO collections (owner_id, title, slug)
         VALUES ((SELECT id FROM users WHERE email = 'v26@example.com'), 'Dup', 'pack')",
    )
    .execute(&pool)
    .await;
    assert!(dup_slug.is_err(), "the collection slug must be unique");

    // The updated_at trigger (the repo's mutable-table convention).
    let before: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT updated_at FROM collections WHERE id = $1")
            .bind(collection_id)
            .fetch_one(&pool)
            .await
            .expect("read updated_at");
    sqlx::query("UPDATE collections SET title = 'Pack renamed' WHERE id = $1")
        .bind(collection_id)
        .execute(&pool)
        .await
        .expect("update collection");
    let after: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT updated_at FROM collections WHERE id = $1")
            .bind(collection_id)
            .fetch_one(&pool)
            .await
            .expect("read updated_at after");
    assert!(
        after >= before,
        "the collections_set_updated_at trigger must fire"
    );

    // ---- collection_items: the unique membership, the position CHECK,
    // the GAP-ALLOWING ordering (no unique on position) + the index.
    sqlx::query(
        "INSERT INTO collection_items (collection_id, statement_id, position)
         VALUES ($1, $2, 0)",
    )
    .bind(collection_id)
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert item");
    let dup_item = sqlx::query(
        "INSERT INTO collection_items (collection_id, statement_id, position)
         VALUES ($1, $2, 3)",
    )
    .bind(collection_id)
    .bind(statement_id)
    .execute(&pool)
    .await;
    assert!(
        dup_item.is_err(),
        "UNIQUE (collection_id, statement_id) must reject a duplicate item"
    );

    // Gaps allowed: position 5 alongside 0 (the documented ordering shape —
    // position is a sort key, not a dense sequence).
    sqlx::query(
        "INSERT INTO collection_items (collection_id, statement_id, position)
         VALUES ($1, $2, 5)",
    )
    .bind(collection_id)
    .bind(other_statement_id)
    .execute(&pool)
    .await
    .expect("a gapped position must insert");

    // The position CHECK.
    let negative_position = sqlx::query(
        "INSERT INTO collection_items (collection_id, statement_id, position)
         VALUES ($1, $2, -1)",
    )
    .bind(collection_id)
    .bind(statement_id)
    .execute(&pool)
    .await;
    assert!(
        negative_position.is_err(),
        "position >= 0 CHECK must reject a negative position"
    );

    let index: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes WHERE tablename = 'collection_items' AND indexname = 'collection_items_collection_idx'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read indexes");
    let indexdef = index.expect("collection_items_collection_idx must exist");
    assert!(
        indexdef.contains("collection_id") && indexdef.contains("position"),
        "the items index must cover (collection_id, position): {indexdef}"
    );

    // ---- the CASCADE stance (migration 0013 docs): deleting a statement
    // removes its favourites + collection items; the COLLECTION survives.
    sqlx::query("DELETE FROM statements WHERE id = $1")
        .bind(statement_id)
        .execute(&pool)
        .await
        .expect("delete statement");
    let (favorites_left, items_left): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM favorites WHERE statement_id = $1)::bigint, \
                (SELECT COUNT(*) FROM collection_items WHERE statement_id = $1)::bigint",
    )
    .bind(statement_id)
    .fetch_one(&pool)
    .await
    .expect("count cascade remnants");
    assert_eq!(
        favorites_left, 0,
        "the statement cascade must remove its favourites"
    );
    assert_eq!(
        items_left, 0,
        "the statement cascade must remove its collection items"
    );
    let collections_left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM collections")
        .fetch_one(&pool)
        .await
        .expect("count collections");
    assert_eq!(
        collections_left, 2,
        "collections must survive a statement deletion (with empty item lists)"
    );

    // ---- the owner CASCADE (the documented decision): deleting the user
    // removes their collections + favourites (unobservable through the app
    // today — no user-delete path — pinned as the documented choice).
    sqlx::query("DELETE FROM statements WHERE id = $1")
        .bind(other_statement_id)
        .execute(&pool)
        .await
        .expect("delete remaining statement");
    sqlx::query("DELETE FROM users WHERE email = 'v26@example.com'")
        .execute(&pool)
        .await
        .expect("delete user");
    let (collections_left, favorites_left): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM collections)::bigint, \
                (SELECT COUNT(*) FROM favorites)::bigint",
    )
    .fetch_one(&pool)
    .await
    .expect("count after user delete");
    assert_eq!(
        collections_left, 0,
        "the owner cascade must remove the user's collections"
    );
    assert_eq!(
        favorites_left, 0,
        "the user cascade must remove the user's favourites"
    );

    let _ = std::fs::remove_dir_all(&staged_dir);
    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

#[tokio::test]
async fn migration_0014_applies_on_a_database_with_data_and_enforces_its_rules() {
    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0014_test_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    // --- stage 1: apply migrations 0001–0013 only (the pre-Phase-27 schema).
    let staged_dir = std::env::temp_dir().join(format!(
        "prepass-schema-staged-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&staged_dir).expect("create staged migrations dir");
    for name in [
        "0001_init.sql",
        "0002_judging.sql",
        "0003_curation.sql",
        "0004_submissions_failure_reason.sql",
        "0005_sessions_audit_rate_limits.sql",
        "0006_languages_rust_c_go.sql",
        "0007_statement_integrity.sql",
        "0008_revisions.sql",
        "0009_statement_validations.sql",
        "0010_test_generators.sql",
        "0011_curation_v2.sql",
        "0012_profiles_reputation.sql",
        "0013_favourites_collections.sql",
    ] {
        std::fs::copy(migrations_dir().join(name), staged_dir.join(name))
            .unwrap_or_else(|e| panic!("copy {name}: {e}"));
    }
    sqlx::migrate::Migrator::new(staged_dir.clone())
        .await
        .expect("load staged migrations")
        .run(&pool)
        .await
        .expect("apply migrations 0001-0013");

    // --- stage 2: pre-Phase-27 data (users + a statement + a favourite that
    // 0014 must not disturb — the upgrade path).
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v27@example.com', 'hash', 'v27', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert author");
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v27b@example.com', 'hash', 'v27b', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert commenter");
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v27c@example.com', 'hash', 'v27c', 'moderator')",
    )
    .execute(&pool)
    .await
    .expect("insert moderator");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v27-target', 't27', '# t27', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v27@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");
    // A pre-Phase-27 favourite — 0014 must leave it untouched.
    sqlx::query(
        "INSERT INTO favorites (user_id, statement_id)
         VALUES ((SELECT id FROM users WHERE email = 'v27@example.com'), $1)",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert favourite");

    // --- stage 3: apply the full migration set — only 0014 runs.
    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migration 0014 on a database with data");

    // The pre-Phase-27 rows survive 0014 untouched (additive).
    let title: Option<String> = sqlx::query_scalar("SELECT title FROM statements WHERE id = $1")
        .bind(statement_id)
        .fetch_optional(&pool)
        .await
        .expect("check statement row");
    assert_eq!(
        title.as_deref(),
        Some("t27"),
        "0014 must not disturb statements"
    );
    let favorites_left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM favorites")
        .fetch_one(&pool)
        .await
        .expect("count favorites");
    assert_eq!(favorites_left, 1, "0014 must not disturb favorites");

    // The enum exists with exactly the three documented labels (the contract
    // pin — the API's CommentReportStatus serde labels must match;
    // enumsortorder is the DECLARATION order: pending, resolved, dismissed).
    let labels: Vec<String> = sqlx::query_scalar(
        "SELECT e.enumlabel FROM pg_enum e \
         JOIN pg_type t ON t.oid = e.enumtypid WHERE t.typname = 'comment_report_status' \
         ORDER BY e.enumsortorder",
    )
    .fetch_all(&pool)
    .await
    .expect("read comment_report_status enum labels");
    assert_eq!(labels, vec!["pending", "resolved", "dismissed"]);

    // ---- discussion_comments: a top-level comment + a reply; the body CHECK;
    // the thread + parent indexes.
    let top_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO discussion_comments (statement_id, user_id, body)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v27@example.com'), 'top')
         RETURNING id",
    )
    .bind(statement_id)
    .fetch_one(&pool)
    .await
    .expect("insert top-level comment");
    let reply_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO discussion_comments (statement_id, user_id, parent_id, body)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v27b@example.com'), $2, 'reply')
         RETURNING id",
    )
    .bind(statement_id)
    .bind(top_id)
    .fetch_one(&pool)
    .await
    .expect("insert reply");

    // The body CHECK: empty and over-cap are rejected at the DB level.
    let empty_body = sqlx::query(
        "INSERT INTO discussion_comments (statement_id, user_id, body)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v27@example.com'), '')",
    )
    .bind(statement_id)
    .execute(&pool)
    .await;
    assert!(
        empty_body.is_err(),
        "the body CHECK must reject an empty body"
    );
    let over_body = sqlx::query(
        "INSERT INTO discussion_comments (statement_id, user_id, body)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v27@example.com'), $2)",
    )
    .bind(statement_id)
    .bind("x".repeat(10_001))
    .execute(&pool)
    .await;
    assert!(
        over_body.is_err(),
        "the body CHECK must reject a body over 10 000 chars"
    );

    // The thread index keys on (statement_id, created_at); the replies index
    // on parent_id.
    let thread_idx: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes WHERE tablename = 'discussion_comments' \
         AND indexname = 'discussion_comments_statement_created_idx'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read indexes");
    let thread_idx = thread_idx.expect("discussion_comments_statement_created_idx must exist");
    assert!(
        thread_idx.contains("statement_id") && thread_idx.contains("created_at"),
        "the thread index must cover (statement_id, created_at): {thread_idx}"
    );
    let parent_idx: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes WHERE tablename = 'discussion_comments' \
         AND indexname = 'discussion_comments_parent_idx'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read indexes");
    assert!(
        parent_idx
            .expect("discussion_comments_parent_idx must exist")
            .contains("parent_id"),
        "the replies index must key on parent_id"
    );

    // ---- comment_reports: the default status, the reason CHECK, the UNIQUE
    // (comment, reporter) pair, and the queue index.
    let report_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO comment_reports (comment_id, reporter_id, reason)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v27b@example.com'), 'spam')
         RETURNING id",
    )
    .bind(top_id)
    .fetch_one(&pool)
    .await
    .expect("insert report");
    let status: String =
        sqlx::query_scalar("SELECT status::text FROM comment_reports WHERE id = $1")
            .bind(report_id)
            .fetch_one(&pool)
            .await
            .expect("read report status");
    assert_eq!(status, "pending", "status must default to 'pending'");

    // UNIQUE (comment_id, reporter_id): a duplicate report is rejected.
    let dup_report = sqlx::query(
        "INSERT INTO comment_reports (comment_id, reporter_id, reason)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v27b@example.com'), 'again')",
    )
    .bind(top_id)
    .execute(&pool)
    .await;
    assert!(
        dup_report.is_err(),
        "UNIQUE (comment_id, reporter_id) must reject a duplicate report"
    );
    // A report by a DIFFERENT reporter on the same comment is fine.
    sqlx::query(
        "INSERT INTO comment_reports (comment_id, reporter_id, reason)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v27c@example.com'), 'me too')",
    )
    .bind(top_id)
    .execute(&pool)
    .await
    .expect("a different reporter must insert");

    // The reason CHECK: empty and over-cap are rejected.
    let empty_reason = sqlx::query(
        "INSERT INTO comment_reports (comment_id, reporter_id, reason)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v27@example.com'), '')",
    )
    .bind(reply_id)
    .execute(&pool)
    .await;
    assert!(
        empty_reason.is_err(),
        "the reason CHECK must reject an empty reason"
    );
    let over_reason = sqlx::query(
        "INSERT INTO comment_reports (comment_id, reporter_id, reason)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v27@example.com'), $2)",
    )
    .bind(reply_id)
    .bind("x".repeat(2001))
    .execute(&pool)
    .await;
    assert!(
        over_reason.is_err(),
        "the reason CHECK must reject a reason over 2000 chars"
    );

    let status_idx: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes WHERE tablename = 'comment_reports' \
         AND indexname = 'comment_reports_status_idx'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read indexes");
    assert!(
        status_idx
            .expect("comment_reports_status_idx must exist")
            .contains("status"),
        "the queue index must key on status"
    );

    // ---- the statement CASCADE (migration 0014 docs): deleting a statement
    // removes its comments AND its reports (the report cascade chains through
    // comment_id).
    sqlx::query("DELETE FROM statements WHERE id = $1")
        .bind(statement_id)
        .execute(&pool)
        .await
        .expect("delete statement");
    let (comments_left, reports_left): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM discussion_comments)::bigint, \
                (SELECT COUNT(*) FROM comment_reports)::bigint",
    )
    .fetch_one(&pool)
    .await
    .expect("count cascade remnants");
    assert_eq!(
        comments_left, 0,
        "the statement cascade must remove its comments"
    );
    assert_eq!(
        reports_left, 0,
        "the statement cascade must remove its reports"
    );

    // ---- the user CASCADE (the documented stance): deleting a user removes
    // their comments + reports; `deleted_by` is SET NULL (a comment another
    // user soft-deleted survives with the attribution dropped). Unobservable
    // through the app (no user-delete path) — pinned as the documented choice.
    // A fresh statement (the first was deleted by the CASCADE pin above).
    let other_statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v27-other', 't27b', '# t27b', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v27@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert second statement");

    // A comment by v27 (the author) that v27b soft-deletes — it must SURVIVE
    // v27b's deletion with deleted_by dropped to NULL.
    let attributed_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO discussion_comments (statement_id, user_id, body, deleted_at, deleted_by)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v27@example.com'), 'attributed', now(),
                 (SELECT id FROM users WHERE email = 'v27b@example.com'))
         RETURNING id",
    )
    .bind(other_statement_id)
    .fetch_one(&pool)
    .await
    .expect("insert soft-deleted comment");

    // A comment by v27b + a report on it by v27c — both must vanish with
    // v27b's deletion (user_id / reporter_id CASCADE).
    let v27b_comment_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO discussion_comments (statement_id, user_id, body)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v27b@example.com'), 'by v27b')
         RETURNING id",
    )
    .bind(other_statement_id)
    .fetch_one(&pool)
    .await
    .expect("insert v27b comment");
    sqlx::query(
        "INSERT INTO comment_reports (comment_id, reporter_id, reason)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v27b@example.com'), 'spam')",
    )
    .bind(v27b_comment_id)
    .execute(&pool)
    .await
    .expect("insert v27b report");

    sqlx::query("DELETE FROM users WHERE email = 'v27b@example.com'")
        .execute(&pool)
        .await
        .expect("delete user v27b");

    // v27b's comment + report are gone (the user cascade)...
    let v27b_comments: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM discussion_comments WHERE user_id = (SELECT id FROM users WHERE email = 'v27b@example.com')",
    )
    .fetch_one(&pool)
    .await
    .expect("count v27b comments");
    assert_eq!(
        v27b_comments, 0,
        "the user cascade must remove the user's comments"
    );
    let v27b_reports: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM comment_reports WHERE reporter_id = (SELECT id FROM users WHERE email = 'v27b@example.com')",
    )
    .fetch_one(&pool)
    .await
    .expect("count v27b reports");
    assert_eq!(
        v27b_reports, 0,
        "the user cascade must remove the user's reports"
    );

    // ...while the comment v27b merely DELETED survives with deleted_by NULL
    // (the SET NULL stance).
    let (still_there, deleted_by): (bool, Option<uuid::Uuid>) =
        sqlx::query_as("SELECT TRUE, deleted_by FROM discussion_comments WHERE id = $1")
            .bind(attributed_id)
            .fetch_one(&pool)
            .await
            .expect("read attributed comment");
    assert!(still_there, "the deleted_by SET NULL comment must survive");
    assert!(
        deleted_by.is_none(),
        "deleted_by must be SET NULL when the deleter's user is removed"
    );

    let _ = std::fs::remove_dir_all(&staged_dir);
    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

#[tokio::test]
async fn migration_0015_applies_on_a_database_with_data_and_enforces_its_rules() {
    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0015_test_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    // --- stage 1: apply migrations 0001–0014 only (the pre-Phase-28 schema).
    let staged_dir = std::env::temp_dir().join(format!(
        "prepass-schema-staged-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&staged_dir).expect("create staged migrations dir");
    for name in [
        "0001_init.sql",
        "0002_judging.sql",
        "0003_curation.sql",
        "0004_submissions_failure_reason.sql",
        "0005_sessions_audit_rate_limits.sql",
        "0006_languages_rust_c_go.sql",
        "0007_statement_integrity.sql",
        "0008_revisions.sql",
        "0009_statement_validations.sql",
        "0010_test_generators.sql",
        "0011_curation_v2.sql",
        "0012_profiles_reputation.sql",
        "0013_favourites_collections.sql",
        "0014_discussions.sql",
    ] {
        std::fs::copy(migrations_dir().join(name), staged_dir.join(name))
            .unwrap_or_else(|e| panic!("copy {name}: {e}"));
    }
    sqlx::migrate::Migrator::new(staged_dir.clone())
        .await
        .expect("load staged migrations")
        .run(&pool)
        .await
        .expect("apply migrations 0001-0014");

    // --- stage 2: pre-Phase-28 data (users + a statement + a favourite that
    // 0015 must not disturb — the upgrade path).
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v28@example.com', 'hash', 'v28', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert author");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v28-target', 't28', '# t28', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v28@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");
    sqlx::query(
        "INSERT INTO favorites (user_id, statement_id)
         VALUES ((SELECT id FROM users WHERE email = 'v28@example.com'), $1)",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert favourite");

    // --- stage 3: apply the full migration set — 0015 runs here (plus any
    // later migrations, e.g. 0016: the upgrade path must carry every
    // additive migration on top of the staged schema).
    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migrations 0015+ on a database with data");

    // The pre-Phase-28 rows survive 0015 untouched (additive).
    let title: Option<String> = sqlx::query_scalar("SELECT title FROM statements WHERE id = $1")
        .bind(statement_id)
        .fetch_optional(&pool)
        .await
        .expect("check statement row");
    assert_eq!(
        title.as_deref(),
        Some("t28"),
        "0015 must not disturb statements"
    );
    let favorites_left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM favorites")
        .fetch_one(&pool)
        .await
        .expect("count favorites");
    assert_eq!(favorites_left, 1, "0015 must not disturb favorites");

    // ---- statements.difficulty: nullable, smallint, CHECK 1..=5. The
    // pre-Phase-28 statement simply has no rating (NULL — no backfill).
    let difficulty: Option<i16> =
        sqlx::query_scalar("SELECT difficulty FROM statements WHERE id = $1")
            .bind(statement_id)
            .fetch_one(&pool)
            .await
            .expect("read difficulty");
    assert!(
        difficulty.is_none(),
        "existing statements default to NULL difficulty"
    );
    let col_type: String = sqlx::query_scalar(
        "SELECT data_type FROM information_schema.columns
         WHERE table_name = 'statements' AND column_name = 'difficulty'",
    )
    .fetch_one(&pool)
    .await
    .expect("read difficulty column type");
    assert_eq!(col_type, "smallint", "difficulty must be a smallint column");

    sqlx::query("UPDATE statements SET difficulty = 3 WHERE id = $1")
        .bind(statement_id)
        .execute(&pool)
        .await
        .expect("set difficulty");
    for bad in [0i16, 6, -1] {
        let rejected = sqlx::query("UPDATE statements SET difficulty = $2 WHERE id = $1")
            .bind(statement_id)
            .bind(bad)
            .execute(&pool)
            .await;
        assert!(
            rejected.is_err(),
            "the difficulty CHECK must reject {bad} (the spec's 1–5 scale)"
        );
    }
    sqlx::query("UPDATE statements SET difficulty = NULL WHERE id = $1")
        .bind(statement_id)
        .execute(&pool)
        .await
        .expect("difficulty must stay nullable (unset)");

    // ---- tags: the name CHECK (1..=50), the exact-name UNIQUE, the
    // lower(name) UNIQUE (the case-insensitive dedup invariant), the slug
    // UNIQUE.
    let tag_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO tags (name, slug) VALUES ('Algorithms', 'algorithms') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert tag");

    let dup_name =
        sqlx::query("INSERT INTO tags (name, slug) VALUES ('Algorithms', 'algorithms-2')")
            .execute(&pool)
            .await;
    assert!(
        dup_name.is_err(),
        "the name UNIQUE must reject an exact duplicate"
    );
    let dup_lower =
        sqlx::query("INSERT INTO tags (name, slug) VALUES ('algorithms', 'algorithms-3')")
            .execute(&pool)
            .await;
    assert!(
        dup_lower.is_err(),
        "the lower(name) UNIQUE must reject a case-variant duplicate (the case-insensitive dedup invariant)"
    );
    let empty_name = sqlx::query("INSERT INTO tags (name, slug) VALUES ('', 'empty')")
        .execute(&pool)
        .await;
    assert!(
        empty_name.is_err(),
        "the name CHECK must reject an empty name"
    );
    let over_name = sqlx::query("INSERT INTO tags (name, slug) VALUES ($1, 'over')")
        .bind("x".repeat(51))
        .execute(&pool)
        .await;
    assert!(
        over_name.is_err(),
        "the name CHECK must reject a name over 50 chars (the documented cap)"
    );
    let dup_slug = sqlx::query("INSERT INTO tags (name, slug) VALUES ('Other', 'algorithms')")
        .execute(&pool)
        .await;
    assert!(
        dup_slug.is_err(),
        "the slug UNIQUE must reject a duplicate slug"
    );

    // ---- statement_tags: the UNIQUE pair, both FK indexes.
    sqlx::query("INSERT INTO statement_tags (statement_id, tag_id) VALUES ($1, $2)")
        .bind(statement_id)
        .bind(tag_id)
        .execute(&pool)
        .await
        .expect("insert statement tag");
    let dup_link = sqlx::query("INSERT INTO statement_tags (statement_id, tag_id) VALUES ($1, $2)")
        .bind(statement_id)
        .bind(tag_id)
        .execute(&pool)
        .await;
    assert!(
        dup_link.is_err(),
        "UNIQUE (statement_id, tag_id) must reject a duplicate link"
    );

    for (index, column) in [
        ("statement_tags_statement_idx", "statement_id"),
        ("statement_tags_tag_idx", "tag_id"),
    ] {
        let def: Option<String> = sqlx::query_scalar(
            "SELECT indexdef FROM pg_indexes WHERE tablename = 'statement_tags' AND indexname = $1",
        )
        .bind(index)
        .fetch_optional(&pool)
        .await
        .expect("read indexes");
        assert!(
            def.unwrap_or_else(|| panic!("{index} must exist"))
                .contains(column),
            "the {index} index must key on {column}"
        );
    }
    let lower_idx: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes WHERE tablename = 'tags' AND indexname = 'tags_name_lower_uidx'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read indexes");
    assert!(
        lower_idx
            .expect("tags_name_lower_uidx must exist")
            .contains("lower("),
        "the tags lower(name) unique index must exist (the dedup invariant)"
    );

    // ---- the documented CASCADE stances: deleting a statement removes its
    // tag LINKS but the TAGS survive (shared vocabulary); deleting a tag
    // (manually — the API never deletes tags in this phase) removes its
    // links.
    let second_statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id, difficulty)
         VALUES ('v28-second', 't28b', '# t28b', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v28@example.com'), 5)
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert second statement");
    sqlx::query("INSERT INTO statement_tags (statement_id, tag_id) VALUES ($1, $2)")
        .bind(second_statement_id)
        .bind(tag_id)
        .execute(&pool)
        .await
        .expect("link the second statement");

    sqlx::query("DELETE FROM statements WHERE id = $1")
        .bind(second_statement_id)
        .execute(&pool)
        .await
        .expect("delete second statement");
    let (links_left, tags_left): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM statement_tags)::bigint, (SELECT COUNT(*) FROM tags)::bigint",
    )
    .fetch_one(&pool)
    .await
    .expect("count cascade remnants");
    assert_eq!(
        links_left, 1,
        "the statement cascade must remove only the deleted statement's link"
    );
    assert_eq!(
        tags_left, 1,
        "the tags themselves must SURVIVE a statement deletion"
    );

    sqlx::query("DELETE FROM tags WHERE id = $1")
        .bind(tag_id)
        .execute(&pool)
        .await
        .expect("delete tag");
    let links_after_tag_delete: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM statement_tags")
        .fetch_one(&pool)
        .await
        .expect("count links after tag delete");
    assert_eq!(
        links_after_tag_delete, 0,
        "the tag_id CASCADE must remove the tag's links (corruption backstop — the API never deletes tags)"
    );

    let _ = std::fs::remove_dir_all(&staged_dir);
    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

#[tokio::test]
async fn migration_0016_applies_on_a_database_with_data_and_enforces_its_rules() {
    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0016_test_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    // --- stage 1: apply migrations 0001–0015 only (the pre-Phase-29 schema —
    // `scores` still carries aggregate_pct/computed_at, users has no
    // leaderboard_opt_out).
    let staged_dir = std::env::temp_dir().join(format!(
        "prepass-schema-staged-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&staged_dir).expect("create staged migrations dir");
    for name in [
        "0001_init.sql",
        "0002_judging.sql",
        "0003_curation.sql",
        "0004_submissions_failure_reason.sql",
        "0005_sessions_audit_rate_limits.sql",
        "0006_languages_rust_c_go.sql",
        "0007_statement_integrity.sql",
        "0008_revisions.sql",
        "0009_statement_validations.sql",
        "0010_test_generators.sql",
        "0011_curation_v2.sql",
        "0012_profiles_reputation.sql",
        "0013_favourites_collections.sql",
        "0014_discussions.sql",
        "0015_tags_difficulty.sql",
    ] {
        std::fs::copy(migrations_dir().join(name), staged_dir.join(name))
            .unwrap_or_else(|e| panic!("copy {name}: {e}"));
    }
    sqlx::migrate::Migrator::new(staged_dir.clone())
        .await
        .expect("load staged migrations")
        .run(&pool)
        .await
        .expect("apply migrations 0001-0015");

    // --- stage 2: pre-Phase-29 data — a user, a statement and a CACHED
    // SCORE row (the old aggregate_pct/computed_at shape) that 0016 must
    // backfill onto best_score/best_achieved_at (the upgrade path).
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v29@example.com', 'hash', 'v29', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert user");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v29-target', 't29', '# t29', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v29@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");
    sqlx::query(
        "INSERT INTO scores (user_id, statement_id, aggregate_pct, computed_at)
         VALUES ((SELECT id FROM users WHERE email = 'v29@example.com'), $1,
                 42.5, '2026-01-02T03:04:05Z')",
    )
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert pre-Phase-29 score row");

    // --- stage 3: apply the full migration set — 0016 runs on the data.
    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migration 0016 on a database with data");

    // ---- the BACKFILL (documented in 0016): the cached score WAS the
    // best, and its computed_at is the only achievement time ever recorded.
    // The renamed columns keep their data (latest_score = the old
    // aggregate_pct, latest_achieved_at = the old computed_at).
    let (best, best_at, latest, latest_at): (
        f64,
        chrono::DateTime<chrono::Utc>,
        f64,
        chrono::DateTime<chrono::Utc>,
    ) = sqlx::query_as(
        "SELECT best_score, best_achieved_at, latest_score, latest_achieved_at
             FROM scores WHERE statement_id = $1",
    )
    .bind(statement_id)
    .fetch_one(&pool)
    .await
    .expect("read backfilled score row");
    assert!(
        (best - 42.5).abs() < f64::EPSILON,
        "the backfill must set best_score = the existing cached score (got {best})"
    );
    assert!(
        (latest - 42.5).abs() < f64::EPSILON,
        "the rename must preserve the cached score as latest_score (got {latest})"
    );
    assert_eq!(
        best_at,
        chrono::DateTime::parse_from_rfc3339("2026-01-02T03:04:05Z")
            .expect("parse seeded ts")
            .with_timezone(&chrono::Utc),
        "the backfill must set best_achieved_at = the existing computed_at"
    );
    assert_eq!(
        latest_at, best_at,
        "the rename must preserve computed_at as latest_achieved_at"
    );

    // ---- column shapes (contract pins): latest_score/best_score are
    // double precision NOT NULL; best_achieved_at/latest_achieved_at are
    // timestamptz NOT NULL.
    for (column, expected_type) in [
        ("latest_score", "double precision"),
        ("best_score", "double precision"),
        ("latest_achieved_at", "timestamp with time zone"),
        ("best_achieved_at", "timestamp with time zone"),
    ] {
        let (data_type, nullable): (String, String) = sqlx::query_as(
            "SELECT data_type, is_nullable FROM information_schema.columns
             WHERE table_name = 'scores' AND column_name = $1",
        )
        .bind(column)
        .fetch_one(&pool)
        .await
        .unwrap_or_else(|_| panic!("scores.{column} must exist"));
        assert_eq!(
            data_type, expected_type,
            "scores.{column} must be {expected_type}"
        );
        assert_eq!(nullable, "NO", "scores.{column} must be NOT NULL");
    }
    // The old names are GONE (the rename, not an add-alongside).
    for stale in ["aggregate_pct", "computed_at"] {
        let left: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM information_schema.columns
             WHERE table_name = 'scores' AND column_name = $1",
        )
        .bind(stale)
        .fetch_one(&pool)
        .await
        .expect("count stale columns");
        assert_eq!(left, 0, "scores.{stale} must be renamed away by 0016");
    }

    // ---- the best_score CHECK mirrors latest_score's 0..=100 range.
    for bad in [101.0f64, -1.0] {
        let rejected = sqlx::query("UPDATE scores SET best_score = $2 WHERE statement_id = $1")
            .bind(statement_id)
            .bind(bad)
            .execute(&pool)
            .await;
        assert!(
            rejected.is_err(),
            "the best_score CHECK must reject {bad} (the 0..=100 aggregate range)"
        );
    }

    // ---- users.leaderboard_opt_out: boolean NOT NULL DEFAULT false —
    // the pre-Phase-29 user defaults to false; a new row without the
    // column also defaults to false (the spec's default).
    let (opt_out_type, opt_out_nullable): (String, String) = sqlx::query_as(
        "SELECT data_type, is_nullable FROM information_schema.columns
         WHERE table_name = 'users' AND column_name = 'leaderboard_opt_out'",
    )
    .fetch_one(&pool)
    .await
    .expect("users.leaderboard_opt_out must exist");
    assert_eq!(
        opt_out_type, "boolean",
        "leaderboard_opt_out must be a boolean column"
    );
    assert_eq!(
        opt_out_nullable, "NO",
        "leaderboard_opt_out must be NOT NULL"
    );

    let existing_opt_out: bool =
        sqlx::query_scalar("SELECT leaderboard_opt_out FROM users WHERE email = 'v29@example.com'")
            .fetch_one(&pool)
            .await
            .expect("read existing user's opt-out");
    assert!(
        !existing_opt_out,
        "existing users must default to NOT opted out (public by default)"
    );
    let new_opt_out: bool = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v29-new@example.com', 'hash', 'v29new', 'user')
         RETURNING leaderboard_opt_out",
    )
    .fetch_one(&pool)
    .await
    .expect("insert user without the column");
    assert!(!new_opt_out, "new users must default to NOT opted out");

    // ---- the per-statement board index exists and keys on the documented
    // order (statement_id, best_score DESC, best_achieved_at ASC).
    let index_def: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes
         WHERE tablename = 'scores' AND indexname = 'scores_statement_best_idx'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read indexes");
    let index_def = index_def.expect("scores_statement_best_idx must exist");
    assert!(
        index_def.contains("statement_id") && index_def.contains("best_score"),
        "the board index must key on (statement_id, best_score ...): {index_def}"
    );
    assert!(
        index_def.contains("DESC"),
        "best_score must be indexed DESC (the board's order): {index_def}"
    );

    // ---- additive: the pre-Phase-29 rows survive untouched otherwise.
    let users_left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&pool)
        .await
        .expect("count users");
    assert_eq!(users_left, 2, "0016 must not disturb users");
    let statements_left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM statements")
        .fetch_one(&pool)
        .await
        .expect("count statements");
    assert_eq!(statements_left, 1, "0016 must not disturb statements");

    let _ = std::fs::remove_dir_all(&staged_dir);
    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

#[tokio::test]
async fn migration_0017_applies_on_a_database_with_data_and_enforces_its_rules() {
    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0017_test_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    // --- stage 1: apply migrations 0001–0016 only (the pre-Phase-30 schema —
    // no practice tables, submissions has no practice_session_id).
    let staged_dir = std::env::temp_dir().join(format!(
        "prepass-schema-staged-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&staged_dir).expect("create staged migrations dir");
    for name in [
        "0001_init.sql",
        "0002_judging.sql",
        "0003_curation.sql",
        "0004_submissions_failure_reason.sql",
        "0005_sessions_audit_rate_limits.sql",
        "0006_languages_rust_c_go.sql",
        "0007_statement_integrity.sql",
        "0008_revisions.sql",
        "0009_statement_validations.sql",
        "0010_test_generators.sql",
        "0011_curation_v2.sql",
        "0012_profiles_reputation.sql",
        "0013_favourites_collections.sql",
        "0014_discussions.sql",
        "0015_tags_difficulty.sql",
        "0016_leaderboards.sql",
    ] {
        std::fs::copy(migrations_dir().join(name), staged_dir.join(name))
            .unwrap_or_else(|e| panic!("copy {name}: {e}"));
    }
    sqlx::migrate::Migrator::new(staged_dir.clone())
        .await
        .expect("load staged migrations")
        .run(&pool)
        .await
        .expect("apply migrations 0001-0016");

    // --- stage 2: pre-Phase-30 data — a user, a statement and a SUBMISSION
    // (the tag column 0017 adds must leave it untouched: NULL = untagged).
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v30@example.com', 'hash', 'v30', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert user");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v30-target', 't30', '# t30', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v30@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");
    let pre_existing_submission: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO submissions (statement_id, user_id, language, source_file, status)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v30@example.com'), 'python',
                 'x.py', 'scored')
         RETURNING id",
    )
    .bind(statement_id)
    .fetch_one(&pool)
    .await
    .expect("insert pre-Phase-30 submission");

    // --- stage 3: apply the full migration set — 0017 runs on the data.
    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migration 0017 on a database with data");

    // ---- ADDITIVE: the pre-Phase-30 submission survives, UNtagged.
    let tag: Option<uuid::Uuid> =
        sqlx::query_scalar("SELECT practice_session_id FROM submissions WHERE id = $1")
            .bind(pre_existing_submission)
            .fetch_one(&pool)
            .await
            .expect("read the pre-existing submission");
    assert!(tag.is_none(), "existing submissions stay untagged (NULL)");
    let users_left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&pool)
        .await
        .expect("count users");
    assert_eq!(users_left, 1, "0017 must not disturb users");

    // ---- column shapes (contract pins).
    for (table, column, expected_type, nullable) in [
        ("practice_sessions", "id", "uuid", "NO"),
        ("practice_sessions", "user_id", "uuid", "NO"),
        ("practice_sessions", "time_budget_minutes", "integer", "NO"),
        ("practice_sessions", "status", "USER-DEFINED", "NO"),
        (
            "practice_sessions",
            "started_at",
            "timestamp with time zone",
            "NO",
        ),
        (
            "practice_sessions",
            "ended_at",
            "timestamp with time zone",
            "YES",
        ),
        ("practice_sessions", "summary", "jsonb", "YES"),
        (
            "practice_sessions",
            "created_at",
            "timestamp with time zone",
            "NO",
        ),
        (
            "practice_sessions",
            "updated_at",
            "timestamp with time zone",
            "NO",
        ),
        ("practice_session_items", "session_id", "uuid", "NO"),
        ("practice_session_items", "statement_id", "uuid", "NO"),
        ("practice_session_items", "position", "integer", "NO"),
        ("submissions", "practice_session_id", "uuid", "YES"),
    ] {
        let (data_type, is_nullable): (String, String) = sqlx::query_as(
            "SELECT data_type, is_nullable FROM information_schema.columns
             WHERE table_name = $1 AND column_name = $2",
        )
        .bind(table)
        .bind(column)
        .fetch_one(&pool)
        .await
        .unwrap_or_else(|_| panic!("{table}.{column} must exist"));
        assert_eq!(
            data_type, expected_type,
            "{table}.{column} must be {expected_type}"
        );
        assert_eq!(
            is_nullable, nullable,
            "{table}.{column} nullability must be {nullable}"
        );
    }
    // The status column's UNDERLYING type is the Phase 30 enum (the
    // information_schema reports enum columns as USER-DEFINED).
    let status_udt: String = sqlx::query_scalar(
        "SELECT udt_name FROM information_schema.columns
         WHERE table_name = 'practice_sessions' AND column_name = 'status'",
    )
    .fetch_one(&pool)
    .await
    .expect("read status udt");
    assert_eq!(
        status_udt, "practice_session_status",
        "practice_sessions.status must be the Phase 30 enum"
    );

    // ---- FK delete rules (the documented stances), pinned EXACTLY per
    // (table, column): sessions CASCADE with their user; items CASCADE with
    // their session AND their statement; submissions go SET NULL with their
    // session (a deleted session's submissions survive, untagged).
    for (table, column, delete_rule) in [
        ("practice_sessions", "user_id", "CASCADE"),
        ("practice_session_items", "session_id", "CASCADE"),
        ("practice_session_items", "statement_id", "CASCADE"),
        ("submissions", "practice_session_id", "SET NULL"),
    ] {
        let rule: Option<String> = sqlx::query_scalar(
            "SELECT rc.delete_rule
               FROM information_schema.referential_constraints rc
               JOIN information_schema.key_column_usage kcu
                 ON kcu.constraint_name = rc.constraint_name
              WHERE kcu.table_name = $1
                AND kcu.column_name = $2
                AND rc.unique_constraint_schema = 'public'",
        )
        .bind(table)
        .bind(column)
        .fetch_optional(&pool)
        .await
        .expect("read FK rule");
        assert_eq!(
            rule.as_deref(),
            Some(delete_rule),
            "{table}.{column} must carry the {delete_rule} FK rule"
        );
    }

    // ---- the time budget CHECK (5..=480 minutes — the documented bounds).
    sqlx::query(
        "INSERT INTO practice_sessions (user_id, time_budget_minutes)
         VALUES ((SELECT id FROM users WHERE email = 'v30@example.com'), 60)",
    )
    .execute(&pool)
    .await
    .expect("insert active session");
    for bad in [4, 0, -5, 481, 10_000] {
        let rejected = sqlx::query(
            "INSERT INTO practice_sessions (user_id, time_budget_minutes)
             VALUES ((SELECT id FROM users WHERE email = 'v30@example.com'), $1)",
        )
        .bind(bad)
        .execute(&pool)
        .await;
        assert!(
            rejected.is_err(),
            "the time_budget CHECK must reject {bad} (the 5..=480 bounds)"
        );
    }
    // The bounds themselves are accepted (480 and 5 — ONE active per user,
    // so each bound gets its own fresh user; the partial unique index below
    // is exactly what would otherwise reject the second active row).
    for (email, handle, budget) in [
        ("v30b@example.com", "v30b", 480),
        ("v30c@example.com", "v30c", 5),
    ] {
        sqlx::query(
            "INSERT INTO users (email, password_hash, handle, role)
             VALUES ($1, 'hash', $2, 'user')",
        )
        .bind(email)
        .bind(handle)
        .execute(&pool)
        .await
        .expect("insert bound user");
        sqlx::query(
            "INSERT INTO practice_sessions (user_id, time_budget_minutes)
             VALUES ((SELECT id FROM users WHERE email = $1), $2)",
        )
        .bind(email)
        .bind(budget)
        .execute(&pool)
        .await
        .unwrap_or_else(|e| panic!("budget {budget} must be accepted: {e}"));
    }

    // ---- the ONE-ACTIVE-PER-USER partial unique index: a second active
    // session for the same user is rejected; once the first is terminal
    // (abandoned), a new active one is accepted.
    let second_active = sqlx::query(
        "INSERT INTO practice_sessions (user_id, time_budget_minutes)
         VALUES ((SELECT id FROM users WHERE email = 'v30@example.com'), 30)",
    )
    .execute(&pool)
    .await;
    assert!(
        second_active.is_err(),
        "the partial unique index must reject a second active session per user"
    );
    let index_def: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes
         WHERE tablename = 'practice_sessions'
           AND indexname = 'practice_sessions_one_active_per_user'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read indexes");
    let index_def = index_def.expect("practice_sessions_one_active_per_user must exist");
    assert!(
        index_def.contains("user_id") && index_def.to_lowercase().contains("where"),
        "the one-active index must be partial (WHERE status = 'active'): {index_def}"
    );
    sqlx::query(
        "UPDATE practice_sessions SET status = 'abandoned', ended_at = now()
          WHERE user_id = (SELECT id FROM users WHERE email = 'v30@example.com')",
    )
    .execute(&pool)
    .await
    .expect("abandon the session");
    sqlx::query(
        "INSERT INTO practice_sessions (user_id, time_budget_minutes)
         VALUES ((SELECT id FROM users WHERE email = 'v30@example.com'), 30)",
    )
    .execute(&pool)
    .await
    .expect("a new active session must be accepted once the old one is terminal");

    // ---- the ended_at lifecycle CHECK: active ⇒ ended_at NULL;
    // summary/abandoned ⇒ ended_at NOT NULL.
    let active_with_end = sqlx::query(
        "INSERT INTO practice_sessions (user_id, time_budget_minutes, status, ended_at)
         VALUES ((SELECT id FROM users WHERE email = 'v30@example.com'), 30, 'active', now())",
    )
    .execute(&pool)
    .await;
    assert!(
        active_with_end.is_err(),
        "an active session with ended_at must violate the lifecycle CHECK"
    );
    let summary_without_end = sqlx::query(
        "INSERT INTO practice_sessions (user_id, time_budget_minutes, status)
         VALUES ((SELECT id FROM users WHERE email = 'v30b@example.com'), 30, 'summary')",
    )
    .execute(&pool)
    .await;
    assert!(
        summary_without_end.is_err(),
        "a summarized session without ended_at must violate the lifecycle CHECK"
    );

    // ---- the items: position CHECK + the (session_id, statement_id) unique.
    let session_id: uuid::Uuid = sqlx::query_scalar(
        "SELECT id FROM practice_sessions
          WHERE user_id = (SELECT id FROM users WHERE email = 'v30@example.com')
            AND status = 'active'",
    )
    .fetch_one(&pool)
    .await
    .expect("the v30 active session");
    sqlx::query(
        "INSERT INTO practice_session_items (session_id, statement_id, position)
         VALUES ($1, $2, 0)",
    )
    .bind(session_id)
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert first item");
    let duplicate = sqlx::query(
        "INSERT INTO practice_session_items (session_id, statement_id, position)
         VALUES ($1, $2, 1)",
    )
    .bind(session_id)
    .bind(statement_id)
    .execute(&pool)
    .await;
    assert!(
        duplicate.is_err(),
        "the (session_id, statement_id) unique must hold"
    );
    let negative = sqlx::query(
        "INSERT INTO practice_session_items (session_id, statement_id, position)
         VALUES ($1, $2, -1)",
    )
    .bind(session_id)
    .bind(statement_id)
    .execute(&pool)
    .await;
    assert!(negative.is_err(), "the position CHECK must reject -1");

    // ---- the updated_at trigger rides the mutable table (the repo
    // convention — 0001's set_updated_at()).
    let trigger_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pg_trigger
          WHERE tgname = 'practice_sessions_set_updated_at'
            AND tgrelid = 'practice_sessions'::regclass
            AND NOT tgisinternal",
    )
    .fetch_one(&pool)
    .await
    .expect("count triggers");
    assert_eq!(
        trigger_count, 1,
        "practice_sessions must carry the updated_at trigger"
    );

    // ---- the summary jsonb deserializes into the Rust DTO (the typed
    // contract — the API stores/reads this exact shape).
    {
        use prepass_api::models::{PracticeSessionSummary, PracticeSessionSummaryProblem};
        let stored: serde_json::Value = sqlx::query_scalar(
            "SELECT '{\"elapsed_seconds\": 1830, \
              \"problems\": [{\"statement_id\": \"00000000-0000-0000-0000-000000000001\", \
              \"statement_slug\": \"v30-target\", \"statement_title\": \"t30\", \
              \"position\": 0, \"attempts\": 2, \"best_score\": 80.0, \
              \"best_submission_id\": \"00000000-0000-0000-0000-000000000002\"}], \
              \"total_score\": 80.0, \"average_score\": 80.0, \
              \"problems_scored\": 1, \"attempts\": 2}'::jsonb",
        )
        .fetch_one(&pool)
        .await
        .expect("literal jsonb");
        let summary: PracticeSessionSummary = serde_json::from_value(stored.clone())
            .unwrap_or_else(|e| panic!("the summary jsonb must deserialize: {e}\n{stored}"));
        assert_eq!(summary.elapsed_seconds, 1830);
        assert_eq!(summary.problems.len(), 1);
        let problem: &PracticeSessionSummaryProblem = &summary.problems[0];
        assert_eq!(problem.statement_slug, "v30-target");
        assert_eq!(problem.best_score, Some(80.0));
        assert_eq!(problem.attempts, 2);
        assert!((summary.total_score - 80.0).abs() < f64::EPSILON);
        assert!((summary.average_score - 80.0).abs() < f64::EPSILON);
        assert_eq!(summary.problems_scored, 1);
        assert_eq!(summary.attempts, 2);
    }

    let _ = std::fs::remove_dir_all(&staged_dir);
    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

#[tokio::test]
async fn migration_0018_applies_on_a_database_with_data_and_enforces_its_rules() {
    dotenvy::dotenv().ok();
    let Some(base_url) = std::env::var("DATABASE_URL").ok() else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let database = format!(
        "prepass_schema_0018_test_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before UNIX epoch")
            .as_nanos()
    );
    let admin = sqlx::PgPool::connect(&with_database(&base_url, "postgres"))
        .await
        .expect("connect to maintenance db");
    sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
        .execute(&admin)
        .await
        .expect("create throwaway db");
    drop(admin);

    let url = with_database(&base_url, &database);
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to throwaway db");

    // --- stage 1: apply migrations 0001–0017 only (the pre-Phase-31 schema
    // — no contest tables, submissions has no contest_id).
    let staged_dir = std::env::temp_dir().join(format!(
        "prepass-schema-staged-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&staged_dir).expect("create staged migrations dir");
    for name in [
        "0001_init.sql",
        "0002_judging.sql",
        "0003_curation.sql",
        "0004_submissions_failure_reason.sql",
        "0005_sessions_audit_rate_limits.sql",
        "0006_languages_rust_c_go.sql",
        "0007_statement_integrity.sql",
        "0008_revisions.sql",
        "0009_statement_validations.sql",
        "0010_test_generators.sql",
        "0011_curation_v2.sql",
        "0012_profiles_reputation.sql",
        "0013_favourites_collections.sql",
        "0014_discussions.sql",
        "0015_tags_difficulty.sql",
        "0016_leaderboards.sql",
        "0017_practice_sessions.sql",
    ] {
        std::fs::copy(migrations_dir().join(name), staged_dir.join(name))
            .unwrap_or_else(|e| panic!("copy {name}: {e}"));
    }
    sqlx::migrate::Migrator::new(staged_dir.clone())
        .await
        .expect("load staged migrations")
        .run(&pool)
        .await
        .expect("apply migrations 0001-0017");

    // --- stage 2: pre-Phase-31 data — a user, a statement and a SUBMISSION
    // (the tag column 0018 adds must leave it untouched: NULL = untagged).
    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ('v31@example.com', 'hash', 'v31', 'user')",
    )
    .execute(&pool)
    .await
    .expect("insert user");
    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v31-target', 't31', '# t31', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v31@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert statement");
    let pre_existing_submission: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO submissions (statement_id, user_id, language, source_file, status)
         VALUES ($1, (SELECT id FROM users WHERE email = 'v31@example.com'), 'python',
                 'x.py', 'scored')
         RETURNING id",
    )
    .bind(statement_id)
    .fetch_one(&pool)
    .await
    .expect("insert pre-Phase-31 submission");

    // --- stage 3: apply the full migration set — 0018 runs on the data.
    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply migration 0018 on a database with data");

    // ---- ADDITIVE: the pre-Phase-31 submission survives, UNtagged.
    let tag: Option<uuid::Uuid> =
        sqlx::query_scalar("SELECT contest_id FROM submissions WHERE id = $1")
            .bind(pre_existing_submission)
            .fetch_one(&pool)
            .await
            .expect("read the pre-existing submission");
    assert!(tag.is_none(), "existing submissions stay untagged (NULL)");
    let users_left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&pool)
        .await
        .expect("count users");
    assert_eq!(users_left, 1, "0018 must not disturb users");

    // ---- column shapes (contract pins).
    for (table, column, expected_type, nullable) in [
        ("contests", "id", "uuid", "NO"),
        ("contests", "slug", "text", "NO"),
        ("contests", "title", "text", "NO"),
        ("contests", "description_md", "text", "NO"),
        ("contests", "starts_at", "timestamp with time zone", "NO"),
        ("contests", "ends_at", "timestamp with time zone", "NO"),
        ("contests", "status", "USER-DEFINED", "NO"),
        ("contests", "creator_id", "uuid", "NO"),
        ("contests", "visibility", "USER-DEFINED", "NO"),
        ("contests", "created_at", "timestamp with time zone", "NO"),
        ("contests", "updated_at", "timestamp with time zone", "NO"),
        ("contest_problems", "contest_id", "uuid", "NO"),
        ("contest_problems", "statement_id", "uuid", "NO"),
        ("contest_problems", "position", "integer", "NO"),
        ("submissions", "contest_id", "uuid", "YES"),
    ] {
        let (data_type, is_nullable): (String, String) = sqlx::query_as(
            "SELECT data_type, is_nullable FROM information_schema.columns
             WHERE table_name = $1 AND column_name = $2",
        )
        .bind(table)
        .bind(column)
        .fetch_one(&pool)
        .await
        .unwrap_or_else(|_| panic!("{table}.{column} must exist"));
        assert_eq!(
            data_type, expected_type,
            "{table}.{column} must be {expected_type}"
        );
        assert_eq!(
            is_nullable, nullable,
            "{table}.{column} nullability must be {nullable}"
        );
    }
    // The status + visibility columns' UNDERLYING types are the Phase 31
    // enums (information_schema reports enum columns as USER-DEFINED).
    for (column, expected_udt) in [
        ("status", "contest_status"),
        ("visibility", "contest_visibility"),
    ] {
        let udt: String = sqlx::query_scalar(
            "SELECT udt_name FROM information_schema.columns
             WHERE table_name = 'contests' AND column_name = $1",
        )
        .bind(column)
        .fetch_one(&pool)
        .await
        .expect("read udt");
        assert_eq!(
            udt, expected_udt,
            "contests.{column} must be the {expected_udt} enum"
        );
    }

    // ---- FK delete rules (the documented stances), pinned EXACTLY per
    // (table, column): contests go RESTRICT with their creator (a contest
    // is a RECORD — the community may have participated; deleting the user
    // must not silently destroy the history); problems CASCADE with their
    // contest AND their statement; submissions go SET NULL with their
    // contest (a deleted contest's submissions survive, untagged).
    for (table, column, delete_rule) in [
        ("contests", "creator_id", "RESTRICT"),
        ("contest_problems", "contest_id", "CASCADE"),
        ("contest_problems", "statement_id", "CASCADE"),
        ("submissions", "contest_id", "SET NULL"),
    ] {
        let rule: Option<String> = sqlx::query_scalar(
            "SELECT rc.delete_rule
               FROM information_schema.referential_constraints rc
               JOIN information_schema.key_column_usage kcu
                 ON kcu.constraint_name = rc.constraint_name
              WHERE kcu.table_name = $1
                AND kcu.column_name = $2
                AND rc.unique_constraint_schema = 'public'",
        )
        .bind(table)
        .bind(column)
        .fetch_optional(&pool)
        .await
        .expect("read FK rule");
        assert_eq!(
            rule.as_deref(),
            Some(delete_rule),
            "{table}.{column} must carry the {delete_rule} FK rule"
        );
    }

    // ---- the window CHECK: ends_at > starts_at (inverted + equal both
    // rejected; the API's 400 is the normal path — the CHECK is the
    // corruption/race backstop).
    sqlx::query(
        "INSERT INTO contests (slug, title, starts_at, ends_at, creator_id)
         VALUES ('v31-good', 'good', now() + interval '1 hour', now() + interval '2 hours',
                 (SELECT id FROM users WHERE email = 'v31@example.com'))",
    )
    .execute(&pool)
    .await
    .expect("insert well-formed contest");
    // An INVERTED window (ends before starts) violates the CHECK.
    let inverted = sqlx::query(
        "INSERT INTO contests (slug, title, starts_at, ends_at, creator_id)
         VALUES ('v31-bad-inverted', 'bad', now() + interval '2 hours', now() + interval '1 hour',
                 (SELECT id FROM users WHERE email = 'v31@example.com'))",
    )
    .execute(&pool)
    .await;
    assert!(
        inverted.is_err(),
        "the window CHECK must reject an inverted window (ends_at > starts_at)"
    );
    // An EQUAL window violates it too (ends_at must be strictly after).
    let equal = sqlx::query(
        "INSERT INTO contests (slug, title, starts_at, ends_at, creator_id)
         VALUES ('v31-bad-equal', 'bad', now() + interval '1 hour', now() + interval '1 hour',
                 (SELECT id FROM users WHERE email = 'v31@example.com'))",
    )
    .execute(&pool)
    .await;
    assert!(
        equal.is_err(),
        "the window CHECK must reject an equal window (ends_at must be AFTER starts_at)"
    );

    // ---- the contest slug is UNIQUE.
    let duplicate_slug = sqlx::query(
        "INSERT INTO contests (slug, title, starts_at, ends_at, creator_id)
         VALUES ('v31-good', 'dup', now(), now() + interval '1 hour',
                 (SELECT id FROM users WHERE email = 'v31@example.com'))",
    )
    .execute(&pool)
    .await;
    assert!(duplicate_slug.is_err(), "the contest slug unique must hold");

    // ---- the status defaults to draft; the visibility defaults to public.
    let (status, visibility): (String, String) = sqlx::query_as(
        "SELECT status::text, visibility::text FROM contests WHERE slug = 'v31-good'",
    )
    .fetch_one(&pool)
    .await
    .expect("read the seeded contest");
    assert_eq!(status, "draft", "a new contest is a draft");
    assert_eq!(visibility, "public", "visibility defaults to public");

    // ---- the problems: position CHECK + the (contest_id, statement_id)
    // unique + the ordered index.
    let contest_id: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM contests WHERE slug = 'v31-good'")
            .fetch_one(&pool)
            .await
            .expect("the v31-good contest");
    sqlx::query(
        "INSERT INTO contest_problems (contest_id, statement_id, position)
         VALUES ($1, $2, 0)",
    )
    .bind(contest_id)
    .bind(statement_id)
    .execute(&pool)
    .await
    .expect("insert first problem");
    let duplicate_problem = sqlx::query(
        "INSERT INTO contest_problems (contest_id, statement_id, position)
         VALUES ($1, $2, 1)",
    )
    .bind(contest_id)
    .bind(statement_id)
    .execute(&pool)
    .await;
    assert!(
        duplicate_problem.is_err(),
        "the (contest_id, statement_id) unique must hold"
    );
    // The position CHECK: a DISTINCT statement (so the unique above cannot
    // be the failure) with position -1 must be rejected by the CHECK.
    let second_statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v31-target-2', 't31b', '# t31b', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v31@example.com'))
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("insert second statement");
    let negative_position = sqlx::query(
        "INSERT INTO contest_problems (contest_id, statement_id, position)
         VALUES ($1, $2, -1)",
    )
    .bind(contest_id)
    .bind(second_statement_id)
    .execute(&pool)
    .await;
    assert!(
        negative_position.is_err(),
        "the position CHECK must reject -1"
    );
    let index_def: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes
         WHERE tablename = 'contest_problems'
           AND indexname = 'contest_problems_contest_idx'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read indexes");
    let index_def = index_def.expect("contest_problems_contest_idx must exist");
    assert!(
        index_def.contains("contest_id") && index_def.contains("position"),
        "the problems index must cover (contest_id, position): {index_def}"
    );

    // ---- the submissions tag index exists (the Phase 32 standings read).
    let tag_index: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes
         WHERE tablename = 'submissions'
           AND indexname = 'submissions_contest_id_idx'",
    )
    .fetch_optional(&pool)
    .await
    .expect("read indexes");
    assert!(
        tag_index.is_some(),
        "submissions_contest_id_idx must exist (the Phase 32 standings read)"
    );

    // ---- the updated_at trigger rides the mutable table (the repo
    // convention — 0001's set_updated_at()).
    let trigger_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pg_trigger
          WHERE tgname = 'contests_set_updated_at'
            AND tgrelid = 'contests'::regclass
            AND NOT tgisinternal",
    )
    .fetch_one(&pool)
    .await
    .expect("count triggers");
    assert_eq!(
        trigger_count, 1,
        "contests must carry the updated_at trigger"
    );

    // ---- the enum labels (the lifecycle + visibility vocabularies).
    for (enum_name, labels) in [
        (
            "contest_status",
            vec!["draft", "published", "finished", "cancelled"],
        ),
        ("contest_visibility", vec!["public", "private"]),
    ] {
        let found: Vec<String> = sqlx::query_scalar(
            "SELECT e.enumlabel FROM pg_enum e
              JOIN pg_type t ON t.oid = e.enumtypid
             WHERE t.typname = $1
             ORDER BY e.enumsortorder",
        )
        .bind(enum_name)
        .fetch_all(&pool)
        .await
        .expect("read enum labels");
        assert_eq!(
            found, labels,
            "the {enum_name} labels must match the migration exactly"
        );
    }

    // ---- the SET NULL stance, exercised: tagging a submission then
    // deleting the contest leaves the submission ALIVE, untagged.
    sqlx::query("UPDATE submissions SET contest_id = $1 WHERE id = $2")
        .bind(contest_id)
        .bind(pre_existing_submission)
        .execute(&pool)
        .await
        .expect("tag the pre-existing submission");
    sqlx::query("DELETE FROM contests WHERE id = $1")
        .bind(contest_id)
        .execute(&pool)
        .await
        .expect("delete the contest");
    let survives: Option<uuid::Uuid> =
        sqlx::query_scalar("SELECT contest_id FROM submissions WHERE id = $1")
            .bind(pre_existing_submission)
            .fetch_one(&pool)
            .await
            .expect("the submission must survive the contest deletion");
    assert!(
        survives.is_none(),
        "a deleted contest's submissions survive, UNtagged (SET NULL)"
    );
    let problems_left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM contest_problems")
        .fetch_one(&pool)
        .await
        .expect("count problems");
    assert_eq!(
        problems_left, 0,
        "the deleted contest's problems went with it (CASCADE)"
    );

    // ---- the RESTRICT stance, exercised: a contest's creator cannot be
    // deleted while the contest exists (a contest is a RECORD).
    sqlx::query(
        "INSERT INTO contests (slug, title, starts_at, ends_at, creator_id)
         VALUES ('v31-restrict', 'restrict', now(), now() + interval '1 hour',
                 (SELECT id FROM users WHERE email = 'v31@example.com'))",
    )
    .execute(&pool)
    .await
    .expect("insert the restrict contest");
    let user_delete = sqlx::query("DELETE FROM users WHERE email = 'v31@example.com'")
        .execute(&pool)
        .await;
    assert!(
        user_delete.is_err(),
        "the creator FK must be RESTRICT (a contest is a record)"
    );

    let _ = std::fs::remove_dir_all(&staged_dir);
    if let Ok(admin) = sqlx::PgPool::connect(&with_database(&base_url, "postgres")).await {
        let _ = sqlx::query(&format!(
            r#"DROP DATABASE IF EXISTS "{database}" WITH (FORCE)"#
        ))
        .execute(&admin)
        .await;
    }
}

// ---------------------------------------------------------------- R-phase 3 (migration 0019)

/// R-phase 3 (review M1): the one-pending-curation-request backstop — the
/// partial unique index must exist with the pending predicate, reject a
/// SECOND pending request per statement (the concurrent-submission race the
/// API pre-check cannot cover), and leave terminal decisions unconstrained
/// (resubmission after a decision).
#[tokio::test]
async fn migration_0019_pending_curation_requests_are_unique_per_statement() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    db.exec(
        "INSERT INTO users (email, password_hash, handle)
         VALUES ('v19@example.com', 'hash', 'v19-user')",
    )
    .await;
    db.exec(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('v19-stmt', 't', '# t', 'python', 'stdin',
                 (SELECT id FROM users WHERE email = 'v19@example.com'))",
    )
    .await;

    // The first pending request is fine.
    db.exec(
        "INSERT INTO curation_requests (statement_id, submitter_id, decision)
         VALUES ((SELECT id FROM statements WHERE slug = 'v19-stmt'),
                 (SELECT id FROM users WHERE email = 'v19@example.com'),
                 'pending')",
    )
    .await;

    // The backstop: a SECOND pending request for the same statement is
    // rejected — the race the API's 409 pre-check cannot cover (§M1).
    db.expect_reject(
        "INSERT INTO curation_requests (statement_id, submitter_id, decision)
         VALUES ((SELECT id FROM statements WHERE slug = 'v19-stmt'),
                 (SELECT id FROM users WHERE email = 'v19@example.com'),
                 'pending')",
    )
    .await;

    // ...while a terminal decision for the same statement is unconstrained
    // (the predicate covers 'pending' only — resubmission after a decision).
    db.exec(
        "INSERT INTO curation_requests (statement_id, submitter_id, decision)
         VALUES ((SELECT id FROM statements WHERE slug = 'v19-stmt'),
                 (SELECT id FROM users WHERE email = 'v19@example.com'),
                 'rejected')",
    )
    .await;

    // The index exists with the documented shape (the schema pin): UNIQUE on
    // (statement_id) with the decision = 'pending' predicate.
    let index: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes \
         WHERE tablename = 'curation_requests' \
           AND indexname = 'curation_requests_one_pending_per_statement_uniq'",
    )
    .fetch_optional(&db.pool)
    .await
    .expect("read indexes");
    let indexdef = index.expect("the partial unique index must exist");
    assert!(
        indexdef.contains("UNIQUE")
            && indexdef.contains("statement_id")
            && indexdef.contains("decision")
            && indexdef.contains("pending"),
        "the index must be UNIQUE on (statement_id) WHERE decision = 'pending': {indexdef}"
    );

    db.cleanup().await;
}
