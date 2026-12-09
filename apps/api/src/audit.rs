//! Audit events (Phase 10): a trail of privileged mutations.
//!
//! Every admin-level mutation records an `audit_events` row: role changes,
//! rate-limit edits, admin password resets and self password changes. The
//! event names *what* happened and *by whom*; secrets (e.g. a generated
//! temporary password) are never recorded.
//!
//! `actor_id` is NULL for system actions (nothing in this phase records
//! system events yet — the column exists so the shape is future-proof).

use sqlx::PgPool;
use uuid::Uuid;

/// Record an audit event. Best-effort by contract: callers invoke it after
/// the mutation they describe has succeeded. A failure to record is logged,
/// not propagated — an audit hiccup must not 500 a completed mutation.
pub async fn record(
    pool: &PgPool,
    actor_id: Option<Uuid>,
    action: &str,
    target_type: Option<&str>,
    target_id: Option<Uuid>,
    detail: serde_json::Value,
) {
    let result = sqlx::query(
        "INSERT INTO audit_events (actor_id, action, target_type, target_id, detail)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(actor_id)
    .bind(action)
    .bind(target_type)
    .bind(target_id)
    .bind(detail)
    .execute(pool)
    .await;

    if let Err(e) = result {
        tracing::error!(err = %e, action, "failed to record audit event");
    }
}

// Action names — the canonical vocabulary (the admin UI formats these).
pub const ACTION_ROLE_CHANGED: &str = "role_changed";
pub const ACTION_RATE_LIMIT_UPDATED: &str = "rate_limit_updated";
pub const ACTION_ADMIN_PASSWORD_RESET: &str = "admin_password_reset";
pub const ACTION_PASSWORD_CHANGED: &str = "password_changed";
// Phase 18 — statement takedown tooling (target_type "statement";
// statement_closed carries `{reason}`, statement_reopened the
// `{closed_reason}` that was cleared).
pub const ACTION_STATEMENT_CLOSED: &str = "statement_closed";
pub const ACTION_STATEMENT_REOPENED: &str = "statement_reopened";
// Phase 27 — comment-report moderation (target_type "comment_report"; both
// actions carry `{comment_id, statement_id}` of the acted-upon report).
// `comment_report_resolved` = the report was UPHELD (the comment was
// soft-deleted with it); `comment_report_dismissed` = the report was
// REJECTED (the comment stays).
pub const ACTION_COMMENT_REPORT_RESOLVED: &str = "comment_report_resolved";
pub const ACTION_COMMENT_REPORT_DISMISSED: &str = "comment_report_dismissed";
