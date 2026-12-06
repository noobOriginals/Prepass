//! Shared test helpers: a throwaway Postgres database with migrations applied.
//!
//! Each test gets its own database and drops it on cleanup, so tests are
//! isolated and can run in parallel.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct TestDb {
    #[allow(dead_code)]
    base_url: String,
    database: String,
    pub url: String,
    pub pool: sqlx::PgPool,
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

/// Nanoseconds + a UUID suffix, so even back-to-back tests cannot collide.
fn fresh_database_name() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is before UNIX epoch")
        .as_nanos();
    format!(
        "prepass_auth_test_{nanos}_{}",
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
    /// Create a throwaway database with the migrations applied.
    ///
    /// Returns `None` when no database is available or every retry fails, so
    /// callers can skip; the reason is printed to stderr.
    pub async fn new() -> Option<TestDb> {
        dotenvy::dotenv().ok();
        let base_url = std::env::var("DATABASE_URL").ok()?;

        // Retry a few times. Each attempt uses a fresh database name so a
        // create that partially succeeded does not poison later attempts.
        for attempt in 0..5 {
            let database = fresh_database_name();
            match Self::try_create(&base_url, &database).await {
                Ok(db) => return Some(db),
                Err(e) => {
                    eprintln!(
                        "TestDb::new attempt {}/5 failed (create {database}): {e}",
                        attempt + 1
                    );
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
            url: url.clone(),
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
}
