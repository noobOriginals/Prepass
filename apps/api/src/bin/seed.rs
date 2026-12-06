//! Dev seed script: ensures the admin user exists.
//!
//! Reads SEED_ADMIN_EMAIL / SEED_ADMIN_PASSWORD from the environment (or .env);
//! falls back to insecure dev defaults with a warning.
//!
//! Usage:
//!   SEED_ADMIN_PASSWORD=... cargo run -p prepass-api --bin seed
//!   (or `make db-seed`)

use uuid::Uuid;

fn hash_password(password: &str) -> String {
    use argon2::password_hash::{PasswordHasher, SaltString};
    use argon2::Argon2;

    let salt = SaltString::generate(&mut argon2::password_hash::rand_core::OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .expect("argon2id hashing failed")
        .to_string()
}

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();

    let database_url =
        std::env::var("DATABASE_URL").expect("DATABASE_URL must be set (see .env.example)");

    let using_default = std::env::var("SEED_ADMIN_PASSWORD").is_err();
    let email =
        std::env::var("SEED_ADMIN_EMAIL").unwrap_or_else(|_| "admin@prepass.local".to_string());
    let password = std::env::var("SEED_ADMIN_PASSWORD").unwrap_or_else(|_| "admin".to_string());
    if using_default {
        eprintln!("warning: using default seed credentials ({email} / admin) — dev only");
    }

    let password_hash = hash_password(&password);

    let pool = sqlx::PgPool::connect(&database_url)
        .await
        .expect("failed to connect to DATABASE_URL");

    sqlx::query(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ($1, $2, 'admin', 'admin')
         ON CONFLICT (email) DO UPDATE
         SET password_hash = EXCLUDED.password_hash,
             handle = EXCLUDED.handle,
             role = 'admin'",
    )
    .bind(&email)
    .bind(&password_hash)
    .execute(&pool)
    .await
    .expect("failed to seed admin user");

    let id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(&email)
        .fetch_one(&pool)
        .await
        .expect("failed to look up seeded user");

    println!("seeded admin user {id} ({email})");
}
