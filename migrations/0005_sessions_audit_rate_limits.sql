-- 0005: Phase 10 — session invalidation, audit events, generalized rate limits.

-- ---------------------------------------------------------------- sessions
-- `auth_version` gates JWTs: tokens carry an `av` claim that must match the
-- user's current version, so a password change (self or admin reset) bumps
-- the version and invalidates every outstanding session at once. Existing
-- rows default to 0; pre-deploy tokens carry no `av` claim, which is treated
-- as version 0 — they keep working until their TTL expires or a bump happens.
ALTER TABLE users
  ADD COLUMN auth_version INT NOT NULL DEFAULT 0 CHECK (auth_version >= 0),
  ADD COLUMN password_changed_at TIMESTAMPTZ;

-- ---------------------------------------------------------------- audit_events
-- Trail of privileged mutations (role changes, rate-limit edits, password
-- resets, self password changes). `actor_id` is NULL for system actions.
-- `target_type`/`target_id` name what was acted on when it is a row (users);
-- non-row targets (e.g. a rate-limit config key) leave `target_id` NULL and
-- carry the detail in `detail`. The temporary password of a reset is NEVER
-- recorded here (or anywhere) — only that a reset happened.
CREATE TABLE audit_events (
  id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  actor_id    UUID REFERENCES users (id) ON DELETE SET NULL,
  action      TEXT NOT NULL,
  target_type TEXT,
  target_id   UUID,
  detail      JSONB NOT NULL DEFAULT '{}'::jsonb,
  created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX audit_events_created_at_idx ON audit_events (created_at DESC);
CREATE INDEX audit_events_action_idx ON audit_events (action);

-- ---------------------------------------------------------------- rate limits
-- Generalized per-user write rate limits (Phase 10), enforced with an
-- in-memory sliding window keyed (user_id, action) and admin-editable via the
-- same rate_limit_configs surface as submission_per_user_hour.
--   statement_create_per_user_hour — POST /api/statements (drafting churn)
--   curation_submit_per_user_hour  — curation submissions (each one triggers
--                                    a sandbox auto-check; keep it tight)
INSERT INTO rate_limit_configs (key, value)
VALUES ('statement_create_per_user_hour', 10),
       ('curation_submit_per_user_hour', 5)
ON CONFLICT (key) DO NOTHING;
