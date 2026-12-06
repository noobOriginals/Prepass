//! Applies pending SQL migrations from the repository's `migrations/` directory.
//!
//! Usage:
//!   DATABASE_URL=postgres://... cargo run -p prepass-api --bin migrate
//!   (or `make db-migrate`)

use std::path::PathBuf;

fn migrations_dir() -> PathBuf {
    // Explicit override (production images set MIGRATIONS_DIR=/app/migrations).
    // Otherwise, migrations/ lives at the repository root: apps/api/../../migrations
    if let Ok(dir) = std::env::var("MIGRATIONS_DIR") {
        return PathBuf::from(dir);
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("migrations")
}

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();

    let database_url =
        std::env::var("DATABASE_URL").expect("DATABASE_URL must be set (see .env.example)");

    let pool = sqlx::PgPool::connect(&database_url)
        .await
        .expect("failed to connect to DATABASE_URL");

    let migrator = sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("failed to read migrations/ directory");

    migrator
        .run(&pool)
        .await
        .expect("failed to apply migrations");

    let applied: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations WHERE success")
        .fetch_one(&pool)
        .await
        .expect("failed to count migrations");

    println!("migrations applied ({applied} recorded in _sqlx_migrations)");
}
