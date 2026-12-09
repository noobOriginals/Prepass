-- 0007: Phase 17 — statement integrity & edit policy.
--
-- Additive only (no destructive changes to existing data):
--
--   * `subtasks.is_current` — edits supersede instead of delete. Editing a
--     statement marks its current subtask rows `is_current = FALSE` and
--     inserts a fresh set (`is_current = TRUE`). Superseded rows SURVIVE, so
--     `subtask_results` / `judge_runs` history keeps its FK and the old
--     submissions' results stay intact with their positions (the old
--     `ON DELETE CASCADE` wipe on edit is gone).
--   * The old per-statement position UNIQUE constraint
--     (`subtasks_statement_id_position_uniq`, 0001) is dropped and replaced
--     by a partial unique index `WHERE is_current`: without the predicate a
--     superseded row would collide with the new set's positions (both sets
--     restart at position 0). All other constraints are position-agnostic
--     (`position >= 0` check stays; nothing else assumes one row per
--     position).
--   * `statements.closed_by` / `closed_at` / `closed_reason` — forward-looking
--     lifecycle columns for Phase 18 (moderation & statement lifecycle).
--     Inert in this phase: no endpoint reads or writes them yet.

-- ---------------------------------------------------------------- subtasks
ALTER TABLE subtasks
  ADD COLUMN is_current BOOLEAN NOT NULL DEFAULT TRUE;

-- Backfill: every pre-existing row is current — superseded rows only start
-- existing with the first Phase 17 edit. The DEFAULT already guarantees
-- TRUE for existing rows; the explicit pass documents the intent and is a
-- no-op safety net on volumes that predate the column default.
UPDATE subtasks SET is_current = TRUE
  WHERE is_current IS DISTINCT FROM TRUE;

-- Position uniqueness now applies to the CURRENT set only.
ALTER TABLE subtasks
  DROP CONSTRAINT subtasks_statement_id_position_uniq;

CREATE UNIQUE INDEX subtasks_statement_id_position_current_uniq
  ON subtasks (statement_id, position)
  WHERE is_current;

-- ---------------------------------------------------------------- statements
-- Phase 18 lifecycle columns — additive and unused until then.
ALTER TABLE statements
  ADD COLUMN closed_by UUID REFERENCES users (id) ON DELETE SET NULL,
  ADD COLUMN closed_at TIMESTAMPTZ,
  ADD COLUMN closed_reason TEXT;