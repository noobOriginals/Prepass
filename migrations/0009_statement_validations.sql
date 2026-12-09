-- 0009: Phase 20 — statement validation, quality lint & reference solutions.
--
-- Additive only (no destructive changes to existing data):
--
--   * `statement_validations` — one row per on-demand validation run: the
--     author's "Validate" action enqueues a `validate_statement_id` job on
--     the SAME Redis queue as submissions/curation checks (the payload
--     carries a `job_type` discriminator; legacy payloads without it default
--     to submission jobs — see apps/worker/src/models.rs). The worker runs
--     every reference solution against ALL subtasks (the example included —
--     the Phase 6 auto-check contract, reused via check.rs) and persists the
--     outcome here: running → passed/failed (the check ran) or error (the
--     check could not complete — exhausted attempts, lost job, worker
--     restart; the row always reaches a terminal state with a reason).
--
--     DESIGN DECISION — status representation: a Postgres ENUM
--     (`statement_validation_status`), NOT free text. Every status column in
--     this schema is a typed enum bound as a sqlx typed value
--     (submission_status, curation_decision, statement_status, ...); the
--     enum keeps the four states ('running', 'passed', 'failed', 'error')
--     impossible to typo at the database level and the API/worker bind them
--     as typed values like every other status.
--
--     DESIGN DECISION — `passed` semantics: NULL while the validation is
--     running (not yet determined); true/false on passed/failed (the check
--     ran); FALSE on error too (the check did NOT pass — an errored
--     validation is terminal and negative, and the `detail.reason` field
--     carries why the check itself could not complete). NULL is therefore
--     exactly "still running", nothing else.
--
--     `detail` (jsonb) is the structured failure detail — which subtask,
--     which reference solution, why (verdict + diff summary) — or the error
--     reason for status='error'. `per_subtask` (jsonb array) holds the
--     per-subtask REFERENCE TIMINGS + verdicts (position, is_example, and
--     one entry per reference solution: verdict, time_ms, memory_kb,
--     exceeds_time_target). The API reads both back as typed DTOs
--     (apps/api/src/models.rs — the worker writes the same snake_case
--     shapes; a schema test pins the SQL↔Rust contract).
--
--     Hidden-data rule: per_subtask/detail contain REFERENCE-solution
--     timings and verdicts against the statement's own subtasks — data the
--     author already authored (they wrote the subtasks and the reference
--     solutions). The validation endpoints are OWNER-gated only (same
--     exposure class as the author view); no public endpoint reads this
--     table, so no NEW hidden-data surface exists for non-authors.
--
--   * One-running-per-statement: a PARTIAL UNIQUE INDEX on
--     (statement_id) WHERE status = 'running' — the API's 409 pre-check is
--     the friendly path, the index is the race backstop (23505 → 409).
--
--   * "latest validation per statement" query pattern (the polling endpoint
--     GET /api/author/statements/{slug}/validation): composite index
--     (statement_id, created_at DESC) — the ORDER BY created_at DESC LIMIT 1
--     is an index-only scan per statement.
--
--   * `statement_validate_per_user_hour` rate-limit key — every validation
--     runs reference solutions in the sandbox (the same cost class as a
--     curation submit, which Phase 6 rate-limits for exactly this reason);
--     the standing rule "never bypass the rate limiter" applies to every
--     endpoint that triggers sandbox work. Admin-editable via the existing
--     rate_limit_configs surface.

CREATE TYPE statement_validation_status AS ENUM ('running', 'passed', 'failed', 'error');

CREATE TABLE statement_validations (
  id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  statement_id UUID NOT NULL REFERENCES statements (id) ON DELETE CASCADE,
  status       statement_validation_status NOT NULL,
  -- NULL while running (not yet determined); false on error (terminal,
  -- negative — see the design note above).
  passed       BOOLEAN,
  -- Structured failure detail / error reason (typed DTO on the API side).
  detail       JSONB,
  -- Per-subtask reference timings + verdicts (jsonb array).
  per_subtask  JSONB,
  -- The author who triggered the validation (RESTRICT mirrors
  -- statement_revisions.author_id — users are never deleted, and the
  -- statement cascade removes the rows anyway).
  requested_by UUID NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  completed_at TIMESTAMPTZ
);

-- One running validation per statement (API 409 pre-check + this backstop).
CREATE UNIQUE INDEX statement_validations_one_running_per_statement_uniq
  ON statement_validations (statement_id)
  WHERE status = 'running';

-- "Latest validation per statement" (the polling endpoint).
CREATE INDEX statement_validations_statement_created_idx
  ON statement_validations (statement_id, created_at DESC);

-- Rate-limit key for the on-demand validation endpoint (see the design note
-- above; budget deliberately between statement-create (10) and curation
-- submit (5) — validation is author feedback, not a review-queue entry).
INSERT INTO rate_limit_configs (key, value)
VALUES ('statement_validate_per_user_hour', 10)
ON CONFLICT (key) DO NOTHING;
