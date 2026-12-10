//! Seeds the first-run CONTENT — the Phase 33 companion to `seed` (the admin
//! user). Runs the [`prepass_api::seed_content`] engine: the starter
//! statements (every comparison mode + both I/O modes + all six languages,
//! each with example + hidden subtasks, a reference solution, tags and a
//! difficulty) + the official "Starter pack" collection, authored by the
//! seeded admin.
//!
//! IDEMPOTENT BY SLUG (skip-if-exists — the mechanism is documented in the
//! engine's module docs): re-running never duplicates and never overwrites
//! owner edits; the collection's items are topped up without duplication.
//!
//! The admin must exist first (`make db-seed` / `make deploy-seed`) — the
//! author is looked up by SEED_ADMIN_EMAIL (default admin@prepass.local, the
//! same variable the `seed` binary uses).
//!
//! Usage:
//!   cargo run -p prepass-api --bin seed-content
//!   (or `make db-seed-content` for dev / `make deploy-seed-content` for
//!   production)

use prepass_api::seed_content::{seed_content, StatementOutcomeKind};

/// The admin email the Phase 1 `seed` binary defaults to (kept in sync —
/// empty/unset falls back to the same default).
fn admin_email() -> String {
    std::env::var("SEED_ADMIN_EMAIL")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "admin@prepass.local".to_string())
}

fn harness_memory_max_mb() -> i64 {
    std::env::var("HARNESS_MEMORY_MAX_MB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2048)
}

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();

    let database_url =
        std::env::var("DATABASE_URL").expect("DATABASE_URL must be set (see .env.example)");

    let pool = sqlx::PgPool::connect(&database_url)
        .await
        .expect("failed to connect to DATABASE_URL");

    let email = admin_email();
    let report = match seed_content(&pool, &email, harness_memory_max_mb()).await {
        Ok(report) => report,
        Err(err) => {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
    };

    for outcome in &report.statements {
        let mark = match outcome.kind {
            StatementOutcomeKind::Inserted => "+",
            StatementOutcomeKind::AlreadySeeded => "=",
            StatementOutcomeKind::TitleTaken => "!",
        };
        let detail = match outcome.kind {
            StatementOutcomeKind::Inserted => "inserted (published)",
            StatementOutcomeKind::AlreadySeeded => "already seeded — left alone",
            StatementOutcomeKind::TitleTaken => {
                "skipped — another statement carries the title (the duplicate-title lint would block it)"
            }
        };
        println!("{mark} {}: {detail}", outcome.slug);
        for warning in &outcome.warnings {
            println!("    warning: {warning}");
        }
    }

    let collection = &report.collection;
    println!(
        "{} collection '{}': {} ({} item(s) added, {} total)",
        if collection.created { "+" } else { "=" },
        collection.slug,
        if collection.created {
            "created".to_string()
        } else {
            "reused".to_string()
        },
        collection.items_added,
        collection.items_total,
    );

    println!(
        "done: author {} — {} statement(s) inserted, {} skipped",
        report.admin_id,
        report.inserted(),
        report.skipped(),
    );
}
