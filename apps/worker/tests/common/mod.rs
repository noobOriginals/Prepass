//! Shared test helpers for the judging engine integration tests.
//!
//! Not every test binary uses every helper — dead-code warnings are expected.
#![allow(dead_code)]

//!
//! These tests only run when the sandbox is available:
//!   - PREPASS_RUN_DOCKER_TESTS=1
//!   - docker CLI on PATH and a running Docker daemon
//!   - DATABASE_URL set and reachable (throwaway DBs are created per test)
//!
//! Otherwise they skip silently (with a warning), like the schema tests.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct TestDb {
    pub base_url: String,
    pub database: String,
    pub pool: sqlx::PgPool,
}

/// A reachable Redis for the queue tests, or None when REDIS_URL is unset
/// or the server cannot be reached (the tests skip with a message, like the
/// schema tests skip without a DATABASE_URL).
pub async fn test_redis() -> Option<redis::aio::MultiplexedConnection> {
    dotenvy::dotenv().ok();
    let url = std::env::var("REDIS_URL").ok()?;
    let client = redis::Client::open(url).ok()?;
    let mut conn = client.get_multiplexed_async_connection().await.ok()?;
    let _: String = redis::cmd("PING").query_async(&mut conn).await.ok()?;
    Some(conn)
}

/// A unique queue key per test run — never the shared dev queue
/// (`prepass:judge`), which a running dev worker would eat (Phase 6 note).
pub fn unique_queue_key(tag: &str) -> String {
    format!("prepass:judge:test-{tag}-{}", uuid::Uuid::new_v4().simple())
}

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

fn fresh_database_name() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is before UNIX epoch")
        .as_nanos();
    format!(
        "prepass_sandbox_test_{nanos}_{}",
        uuid::Uuid::new_v4().simple()
    )
}

fn migrations_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("migrations")
}

impl TestDb {
    pub async fn new() -> Option<TestDb> {
        dotenvy::dotenv().ok();
        let base_url = std::env::var("DATABASE_URL").ok()?;
        for attempt in 0..5 {
            let database = fresh_database_name();
            match Self::try_create(&base_url, &database).await {
                Ok(db) => return Some(db),
                Err(e) => {
                    eprintln!("TestDb::new attempt {}/5 failed: {e}", attempt + 1);
                    tokio::time::sleep(std::time::Duration::from_millis(100 * (attempt + 1))).await;
                }
            }
        }
        None
    }

    async fn try_create(base_url: &str, database: &str) -> Result<TestDb, String> {
        let admin = sqlx::PgPool::connect(&with_database(base_url, "postgres"))
            .await
            .map_err(|e| e.to_string())?;
        sqlx::query(&format!(r#"CREATE DATABASE "{database}""#))
            .execute(&admin)
            .await
            .map_err(|e| e.to_string())?;
        drop(admin);

        let url = with_database(base_url, database);
        let pool = sqlx::PgPool::connect(&url)
            .await
            .map_err(|e| e.to_string())?;
        sqlx::migrate::Migrator::new(migrations_dir())
            .await
            .map_err(|e| e.to_string())?
            .run(&pool)
            .await
            .map_err(|e| e.to_string())?;

        Ok(TestDb {
            base_url: base_url.to_string(),
            database: database.to_string(),
            pool,
        })
    }

    pub async fn cleanup(&self) {
        if let Ok(admin) = sqlx::PgPool::connect(&with_database(&self.base_url, "postgres")).await {
            let _ = sqlx::query(&format!(
                r#"DROP DATABASE IF EXISTS "{}" WITH (FORCE)"#,
                self.database
            ))
            .execute(&admin)
            .await;
        }
    }

    /// Full connection URL of the throwaway database — for worker
    /// subprocesses (the Phase 11 queue tests spawn the real binary).
    pub fn url(&self) -> String {
        with_database(&self.base_url, &self.database)
    }
}

// ---------------------------------------------------------------------
// Sandbox / environment gating

/// Skip conditions: not requested, docker missing, daemon unreachable.
pub fn sandbox_available() -> bool {
    if std::env::var("PREPASS_RUN_DOCKER_TESTS").as_deref() != Ok("1") {
        return false;
    }
    let Ok(out) = std::process::Command::new(
        std::env::var("DOCKER_BIN").unwrap_or_else(|_| "docker".to_string()),
    )
    .arg("version")
    .output() else {
        return false;
    };
    out.status.success()
}

/// The sandbox runtime the tests should exercise (`SANDBOX_RUNTIME` env,
/// default `runc`). CI runs the suite twice: once with runc (default) and
/// once with `SANDBOX_RUNTIME=runsc` after installing gVisor.
pub fn runtime_for_tests() -> String {
    std::env::var("SANDBOX_RUNTIME").unwrap_or_else(|_| "runc".to_string())
}

/// True when the configured runtime is registered with the docker daemon —
/// tests skip (with a warning) when it is missing, mirroring the
/// `sandbox_available` gating philosophy.
pub fn runtime_available() -> bool {
    let docker = std::env::var("DOCKER_BIN").unwrap_or_else(|_| "docker".to_string());
    prepass_worker::runtime::is_available(&docker, &runtime_for_tests()).unwrap_or(false)
}

pub fn storage_tmpdir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "prepass-test-storage-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).expect("create test storage dir");
    dir
}

/// A fake docker CLI that passes the worker's startup probes (`docker info`,
/// the runtime probe) but fails EVERY `docker run` with a non-seccomp daemon
/// error — the Phase 11 retry tests need transient sandbox failures without
/// a real daemon (`SandboxError::Spawn` → transient → requeue until the
/// attempts are exhausted, then fail-with-reason).
///
/// Written write-then-rename (the de-flake pattern from `hardening.rs`):
/// overlayfs runners transiently return ETXTBSY for freshly written files.
pub fn failing_docker_shim() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "prepass-test-shim-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).expect("create shim dir");
    let script = dir.join("docker");
    let content = r#"#!/bin/sh
cmd="$1"
case "$cmd" in
  info)
    if [ "$2" = "--format" ]; then
      echo '{"runc":{"path":"runc"},"io.containerd.runc.v2":{"path":"runc"}}'
    else
      echo "fake docker info (prepass test shim)"
    fi
    ;;
  rm|kill)
    exit 0
    ;;
  run)
    echo "docker: Error response from daemon: sandbox daemon unavailable (prepass test shim)" >&2
    exit 125
    ;;
  *)
    exit 0
    ;;
esac
"#;
    let tmp = dir.join(format!("docker.tmp.{}", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, content).expect("write shim");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::rename(&tmp, &script).expect("rename shim");
    script
}

pub struct SeededStatement {
    pub statement_id: uuid::Uuid,
    pub submission_id: uuid::Uuid,
    pub user_id: uuid::Uuid,
}

/// Insert a user + statement + hidden subtasks + submission row, write the
/// source file to `storage_dir`, and return ids.
pub async fn seed_submission(
    pool: &sqlx::PgPool,
    storage_dir: &std::path::Path,
    language: &str,
    io_mode: &str,
    source: &str,
    subtasks: &[SubtaskSpec],
) -> SeededStatement {
    let user_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, handle, role) VALUES ($1, 'hash', $2, 'user') RETURNING id",
    )
    .bind(format!("{}@test.local", uuid::Uuid::new_v4().simple()))
    .bind(format!("t{}", &uuid::Uuid::new_v4().simple().to_string()[..12]))
    .fetch_one(pool)
    .await
    .expect("insert user");

    let statement_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, category, status, author_id) \
         VALUES ($1, 'Test', 'test statement', $2::language, $3::io_mode, 'user_uploaded', 'published', $4) RETURNING id",
    )
    .bind(format!("test-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]))
    .bind(language)
    .bind(io_mode)
    .bind(user_id)
    .fetch_one(pool)
    .await
    .expect("insert statement");

    for (i, spec) in subtasks.iter().enumerate() {
        let is_example = spec.is_example;
        let hidden = !spec.is_example;
        let input_files = spec.input_files.as_ref().map(|files| {
            serde_json::to_value(
                files
                    .iter()
                    .map(|(path, content)| {
                        serde_json::json!({
                            "path": path,
                            "content_b64": base64_encode(content),
                        })
                    })
                    .collect::<Vec<_>>(),
            )
            .unwrap()
        });
        let expected_files = spec.expected_files.as_ref().map(|files| {
            serde_json::to_value(
                files
                    .iter()
                    .map(|(path, content)| {
                        serde_json::json!({
                            "path": path,
                            "content_b64": base64_encode(content),
                        })
                    })
                    .collect::<Vec<_>>(),
            )
            .unwrap()
        });

        sqlx::query(
            "INSERT INTO subtasks (statement_id, position, weight, is_example, hidden, io_mode, \
             input_text, input_files, expected_output, expected_files, \
             time_target_ms, time_limit_ms, memory_limit_mb, comparison, tolerance, evaluator_source) \
             VALUES ($1, $2, $3, $4, $5, $6::io_mode, $7, $8::jsonb, $9, $10::jsonb, $11, $12, $13, $14::comparison_type, $15, $16)",
        )
        .bind(statement_id)
        .bind(i as i32)
        .bind(spec.weight)
        .bind(is_example)
        .bind(hidden)
        .bind(spec.io_mode.as_deref())
        .bind(spec.input_text.as_deref())
        .bind(input_files.as_ref())
        .bind(spec.expected_output.as_deref())
        .bind(expected_files.as_ref())
        .bind(spec.time_target_ms)
        .bind(spec.time_limit_ms)
        .bind(spec.memory_limit_mb)
        .bind(spec.comparison)
        .bind(spec.tolerance)
        .bind(spec.evaluator_source.as_deref())
        .execute(pool)
        .await
        .expect("insert subtask");
    }

    let source_key = format!(
        "submissions/{}.{}",
        uuid::Uuid::new_v4().simple(),
        ext_for(language)
    );
    let source_path = storage_dir.join(&source_key);
    if let Some(parent) = source_path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&source_path, source).expect("write source");

    let submission_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO submissions (statement_id, user_id, language, source_file, status) \
         VALUES ($1, $2, $3::language, $4, 'queued'::submission_status) RETURNING id",
    )
    .bind(statement_id)
    .bind(user_id)
    .bind(language)
    .bind(&source_key)
    .fetch_one(pool)
    .await
    .expect("insert submission");

    SeededStatement {
        statement_id,
        submission_id,
        user_id,
    }
}

#[derive(Clone)]
pub struct SubtaskSpec {
    pub is_example: bool,
    pub weight: f64,
    pub io_mode: Option<String>,
    pub input_text: Option<String>,
    pub input_files: Option<Vec<(String, Vec<u8>)>>,
    pub expected_output: Option<String>,
    pub expected_files: Option<Vec<(String, Vec<u8>)>>,
    pub time_target_ms: i32,
    pub time_limit_ms: i32,
    pub memory_limit_mb: i32,
    pub comparison: &'static str,
    pub tolerance: Option<f64>,
    pub evaluator_source: Option<String>,
}

pub fn ext_for(language: &str) -> &'static str {
    match language {
        "cpp" => "cpp",
        "java" => "java",
        "rust" => "rs",
        "c" => "c",
        "go" => "go",
        _ => "py",
    }
}

fn base64_encode(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}
