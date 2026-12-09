//! Reputation awards (Phase 25 — the lean reputation of docs/PLAN.md §9
//! roadmap 4): curator-accepted statement **+10**, first publish of a
//! user-created statement **+1**.
//!
//! ATOMICITY: every award inserts its `reputation_events` row AND bumps
//! `users.reputation` inside the CALLER'S transaction — the event log and
//! the counter can never diverge (a failed award rolls the whole mutation
//! back with it). The callers are exactly two: the curation approve path
//! (`handlers/curation.rs`, inside the approval transaction) and the publish
//! path (`handlers/statements.rs`, inside the draft→published transaction).
//!
//! AUDIT STANCE (documented Phase 25 decision): `reputation_events` IS the
//! audit log for reputation — every award is recorded there with its user,
//! statement, type, delta and timestamp, atomically with the bump. No
//! separate `audit_events` entry is written: `audit_events` is the trail of
//! PRIVILEGED MUTATIONS (Phase 10 — role changes, rate-limit edits, password
//! resets); duplicating system-generated domain awards there would add no
//! information, only noise.
//!
//! DEDUP / IDENTITY:
//!   * `first_publish` is deduped PER STATEMENT by the migration-0012
//!     partial unique index `(user_id, statement_id) WHERE
//!     event_type = 'first_publish'` — publish → unpublish → republish
//!     awards exactly once ("no farming"). The award insert relies on the
//!     index: `ON CONFLICT DO NOTHING` + the affected-row count decides
//!     whether the reputation bump happens.
//!   * `curator_accepted` fires once per CURATION APPROVAL (the spec's
//!     wording) — a statement can be curated more than once over its
//!     lifetime (approve → edit demotes → resubmit → approve again), and
//!     each approval awards. Idempotency comes from the approval path
//!     itself: a request can only be decided once (pending-only check + the
//!     guarded approve UPDATE), so each approval runs the award at most
//!     once. No unique constraint on the type — deliberate.
//!
//! ELIGIBILITY (first_publish, documented decision): the award fires for
//! statements in category `user_uploaded` — the authoring API's creation
//! classification ("user-created"). Today every statement the API creates
//! carries that category (curation approval is the ONLY path to `curated`,
//! and it requires a published statement — so the first publish always sees
//! `user_uploaded`); the guard is the defensive rule for any future
//! staff-authored path that marks statements `curated` at creation (those
//! must not farm community reputation). Roles are NOT consulted: a user
//! promoted to curator keeps earning for statements they authored as a
//! plain user, and eligibility follows the statement's creation-time
//! classification, not the author's current role (roles change; the award
//! must not retro- or pro-actively depend on that).

use uuid::Uuid;

use crate::error::ApiError;
use crate::models::ReputationEventType;

/// The curator-accepted award (docs/PLAN.md §9: "curator-accepted statement
/// +10").
pub const CURATOR_ACCEPTED_DELTA: i32 = 10;

/// The first-publish award (docs/PLAN.md §9: "first publish +1").
pub const FIRST_PUBLISH_DELTA: i32 = 1;

/// Record a curator-accepted award and bump the author's reputation —
/// ATOMICALLY, inside the caller's transaction (the approve path). The
/// caller runs this only after the guarded approve UPDATE succeeded, so the
/// award fires exactly once per curation approval (the request can never be
/// approved twice — the pending-only check + the guarded UPDATE are the
/// idempotency; pinned by the phase-25 tests).
pub async fn award_curator_accepted(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
    statement_id: Uuid,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO reputation_events (user_id, statement_id, event_type, delta) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(user_id)
    .bind(statement_id)
    .bind(ReputationEventType::CuratorAccepted)
    .bind(CURATOR_ACCEPTED_DELTA)
    .execute(&mut **tx)
    .await
    .map_err(ApiError::internal)?;

    bump(tx, user_id, CURATOR_ACCEPTED_DELTA).await
}

/// Record the first-publish award for a statement's author — ATOMICALLY,
/// inside the caller's transaction (the publish path). Returns whether the
/// award FIRED: `false` means it was skipped (the statement is not
/// user-created, or the (user, statement) first_publish slot is already
/// taken — the republish case). The reputation bump happens only on a real
/// insert, so the counter always matches the events sum.
pub async fn award_first_publish(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
    statement_id: Uuid,
) -> Result<bool, ApiError> {
    // The INSERT..SELECT carries the eligibility guard (category =
    // 'user_uploaded' — see the module docs) and the dedup (the partial
    // unique index + ON CONFLICT DO NOTHING). Either condition skips the
    // insert → rows_affected() == 0 → no bump.
    let inserted = sqlx::query(
        "INSERT INTO reputation_events (user_id, statement_id, event_type, delta) \
         SELECT $1, $2, $3, $4 FROM statements \
         WHERE id = $2 AND category = 'user_uploaded' \
         ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(statement_id)
    .bind(ReputationEventType::FirstPublish)
    .bind(FIRST_PUBLISH_DELTA)
    .execute(&mut **tx)
    .await
    .map_err(ApiError::internal)?;

    if inserted.rows_affected() == 0 {
        return Ok(false);
    }
    bump(tx, user_id, FIRST_PUBLISH_DELTA).await?;
    Ok(true)
}

/// Bump a user's reputation by `delta` (same transaction as the event row —
/// the atomicity contract of this module).
async fn bump(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
    delta: i32,
) -> Result<(), ApiError> {
    sqlx::query("UPDATE users SET reputation = reputation + $2 WHERE id = $1")
        .bind(user_id)
        .bind(delta)
        .execute(&mut **tx)
        .await
        .map_err(ApiError::internal)?;
    Ok(())
}
