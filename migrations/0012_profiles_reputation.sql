-- 0012: Phase 25 — Profiles, contribution history & reputation.
--
-- Additive only (no destructive changes to existing data):
--
--   * `users.reputation` (INTEGER NOT NULL DEFAULT 0, CHECK >= 0) — the lean
--     reputation counter (docs/PLAN.md §9 roadmap 4: "lean curation-based
--     points ... shown on profiles"). Every pre-existing user backfills to 0
--     (the column default); the CHECK is the invariant backstop (reputation
--     is only ever awarded, never subtracted, by the Phase 25 award paths).
--
--   * `reputation_events` — the award log AND the audit trail (documented
--     Phase 25 stance: the events log IS the audit log for reputation — a
--     separate `audit_events` entry would add no information, because every
--     award is already recorded here with its user, statement, type, delta
--     and timestamp, atomically with the `users.reputation` bump. `audit_events`
--     stays the trail of PRIVILEGED MUTATIONS (Phase 10); reputation awards
--     are system-generated domain events).
--
--     `user_id` is ON DELETE CASCADE (the spec's shape: the log belongs to
--     the user — if a user were ever deleted, their reputation history goes
--     with them, consistent with the reputation column disappearing with the
--     row). NOTE: the repo's general stance is "users are never deleted"
--     (RESTRICT on statement_validations/generations authorship) and there is
--     no user-delete path — CASCADE is unobservable through the app today; it
--     is the spec's explicit choice and the safer shape for a future
--     deletion/erasure feature.
--
--     `statement_id` is nullable ON DELETE SET NULL — a statement's deletion
--     must NOT destroy the award log (the spec's rule). A first_publish event
--     whose statement is deleted keeps its user/delta/type with a NULL
--     statement reference.
--
--     `event_type` is a Postgres enum (the repo's status-column convention —
--     submission_status, curation_decision, ...): `curator_accepted` /
--     `first_publish`. `delta` is the awarded amount (10 / 1 — the Phase 25
--     award constants live in the API's `reputation` module); unconstrained
--     (both awards are positive; a future clawback could record a negative
--     delta without a migration — the users.reputation CHECK is the floor).
--
--   * DEDUP (the spec's "dedup per statement — no farming"): a PARTIAL UNIQUE
--     INDEX enforcing ONE `first_publish` award per (user, statement) — a
--     statement published → unpublished → republished awards exactly once
--     (the API's award insert relies on this: ON CONFLICT DO NOTHING + the
--     affected-row count decides whether the reputation bump happens). The
--     index covers `event_type = 'first_publish'` only: a statement CAN be
--     curated more than once over its lifetime (approve → edit demotes →
--     resubmit → approve again), and each curation approval awards
--     `curator_accepted` — the approval path's idempotency (a request can
--     only be decided once; the guarded approve UPDATE is the race backstop)
--     is what makes each approval award once. No unique constraint on
--     `curator_accepted` — deliberate (the spec: "fires once per curation
--     approval", not "once per statement").
--
--     NULL statement_id rows never collide in a unique index (SQL NULLs are
--     distinct) — fine: a first_publish event whose statement was deleted can
--     never re-award anyway (the statement is gone).

-- ---------------------------------------------------------------- users
ALTER TABLE users
  ADD COLUMN reputation INTEGER NOT NULL DEFAULT 0;

ALTER TABLE users
  ADD CONSTRAINT users_reputation_non_negative CHECK (reputation >= 0);

-- ---------------------------------------------------------------- enums
CREATE TYPE reputation_event_type AS ENUM ('curator_accepted', 'first_publish');

-- ---------------------------------------------------------------- reputation_events
CREATE TABLE reputation_events (
  id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  user_id      UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  -- Nullable + SET NULL: a statement's deletion must not destroy the log.
  statement_id UUID REFERENCES statements (id) ON DELETE SET NULL,
  event_type   reputation_event_type NOT NULL,
  delta        INTEGER NOT NULL,
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- The per-user event trail (newest first) — the shape a future
-- "reputation history" surface would read.
CREATE INDEX reputation_events_user_created_idx
  ON reputation_events (user_id, created_at DESC);

-- DEDUP (decision above): one `first_publish` award per (user, statement).
CREATE UNIQUE INDEX reputation_events_first_publish_uniq
  ON reputation_events (user_id, statement_id)
  WHERE event_type = 'first_publish';