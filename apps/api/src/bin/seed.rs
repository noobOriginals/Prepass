//! Seeds the admin user used for the first sign-in.
//!
//! Reads SEED_ADMIN_EMAIL / SEED_ADMIN_PASSWORD from the environment (or .env).
//! In development it falls back to insecure defaults (with a warning). In
//! production (ENVIRONMENT=production) SEED_ADMIN_PASSWORD is REQUIRED —
//! refusing to seed with a default/weak password.
//!
//! Usage:
//!   SEED_ADMIN_PASSWORD=... cargo run -p prepass-api --bin seed
//!   (or `make db-seed` for dev / `make deploy-seed` for production)

use uuid::Uuid;

/// Passwords that are insecure dev defaults — refused when seeding in production.
const DEV_DEFAULT_PASSWORDS: &[&str] = &[
    "admin",
    "12345678",
    "change-me",
    "change-me-also",
    "change-me-please",
    "dev-only-change-me-please",
    "secret",
    "password",
];

fn read_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

async fn handle_taken(pool: &sqlx::PgPool, handle: &str) -> bool {
    sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM users WHERE handle = $1)")
        .bind(handle)
        .fetch_one(pool)
        .await
        .expect("failed to check handle availability")
}

/// Pick a unique handle starting at `base` (`base`, `base2`, `base3`, ...).
async fn pick_free_handle(pool: &sqlx::PgPool, base: &str) -> String {
    if !handle_taken(pool, base).await {
        return base.to_string();
    }
    let mut i = 2u32;
    loop {
        let candidate = format!("{base}{i}");
        if !handle_taken(pool, &candidate).await {
            return candidate;
        }
        i += 1;
    }
}

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();

    let database_url =
        std::env::var("DATABASE_URL").expect("DATABASE_URL must be set (see .env.example)");

    let environment = std::env::var("ENVIRONMENT").unwrap_or_else(|_| "development".to_string());
    let production = environment.eq_ignore_ascii_case("production");

    let email = read_env("SEED_ADMIN_EMAIL").unwrap_or_else(|| "admin@prepass.local".to_string());
    let password = read_env("SEED_ADMIN_PASSWORD");

    match (&password, production) {
        (None, true) => {
            eprintln!("error: SEED_ADMIN_PASSWORD must be set when ENVIRONMENT=production — refusing to seed with default credentials");
            std::process::exit(1);
        }
        (Some(p), true) if DEV_DEFAULT_PASSWORDS.contains(&p.as_str()) || p.len() < 8 => {
            eprintln!("error: SEED_ADMIN_PASSWORD is too weak or a known dev default — pick a strong password (see docs/DEPLOY.md)");
            std::process::exit(1);
        }
        (None, false) => {
            eprintln!("warning: using default seed credentials ({email} / admin) — dev only");
        }
        _ => {}
    }

    let password = password.unwrap_or_else(|| "admin".to_string());

    let password_hash =
        prepass_api::auth::password::hash_password(&password).expect("argon2id hashing failed");

    let pool = sqlx::PgPool::connect(&database_url)
        .await
        .expect("failed to connect to DATABASE_URL");

    let existing: Option<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(&email)
        .fetch_optional(&pool)
        .await
        .expect("failed to look up seeded user");

    let id: Uuid = match existing {
        Some(id) => {
            // Re-seeding an existing user: keep the `admin` handle when free
            // (the familiar path); otherwise leave their current handle alone.
            let result = if !handle_taken(&pool, "admin").await {
                sqlx::query(
                    "UPDATE users SET password_hash = $2, handle = 'admin', role = 'admin' WHERE email = $1",
                )
                .bind(&email)
                .bind(&password_hash)
                .execute(&pool)
                .await
            } else {
                sqlx::query("UPDATE users SET password_hash = $2, role = 'admin' WHERE email = $1")
                    .bind(&email)
                    .bind(&password_hash)
                    .execute(&pool)
                    .await
            };
            result.expect("failed to seed admin user (update)");
            id
        }
        None => {
            // New user: give them the `admin` handle if free, else a suffix.
            let handle = pick_free_handle(&pool, "admin").await;
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO users (email, password_hash, handle, role)
                 VALUES ($1, $2, $3, 'admin')
                 RETURNING id",
            )
            .bind(&email)
            .bind(&password_hash)
            .bind(&handle)
            .fetch_one(&pool)
            .await
            .expect("failed to seed admin user (insert)");
            id
        }
    };

    println!("seeded admin user {id} ({email})");
}
