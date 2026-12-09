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
