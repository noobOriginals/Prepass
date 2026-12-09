-- 0016: Phase 29 — Leaderboards (roadmap 5: competitive programming features).
--
-- Additive only (no destructive changes to existing data):
--
--   * `scores` — extended from "latest cached aggregate per (user,
--     statement)" to track BEST + LATEST per (user, statement).
--
--     COLUMN-SET DECISION (documented): the existing cached columns are
--     RENAMED (data-preserving — `ALTER TABLE ... RENAME COLUMN`, no row
--     is touched) onto the Phase 29 vocabulary, and two best-tracking
--     columns are ADDED:
--
--       aggregate_pct  -> latest_score        (the most recent aggregate)
--       computed_at    -> latest_achieved_at  (when that latest was set)
--       + best_score          DOUBLE PRECISION (the highest aggregate ever)
--       + best_achieved_at    TIMESTAMPTZ     (when the best was achieved —
--                                              the earliest-achieved
--                                              tie-break key)
--
--     The rename is the spec's own framing ("the existing score column
--     becomes latest_score"): keeping `aggregate_pct` AND adding a
--     separate `latest_score` would duplicate one value under two names.
--     The rename preserves every row; the only code that referenced the
--     old names is the worker's `upsert_score` (the SOLE writer of this
--     table — the API never writes scores; it recomputes submission
--     aggregates live from judge_runs), updated in the same phase.
--
--     CHECK: `best_score` carries the SAME 0..=100 range as
--     `latest_score` (an aggregate percentage; the old column's CHECK is
--     untouched by the rename).
--
--     BACKFILL (documented): every pre-Phase-29 row gets
--       best_score        = latest_score        (the cached score WAS the
--                                                 best — no older history
--                                                 exists to reconstruct)
--       best_achieved_at  = latest_achieved_at  (the cached computed_at —
--                                                 scores has no created_at;
--                                                 the latest timestamp is
--                                                 the only one ever recorded)
--     The backfill runs nullable-first (add columns -> UPDATE -> SET NOT
--     NULL) so a fresh database (empty scores) and an upgraded one both
--     pass, and a forgotten backfill can never silently zero rows.
--
--     Index: `scores_statement_best_idx (statement_id, best_score DESC,
--     best_achieved_at ASC)` — the per-statement board's exact order
--     (WHERE statement_id = $1 ORDER BY best_score DESC,
--     best_achieved_at ASC LIMIT n). The GLOBAL board (sum of per-
--     statement bests, filtered to published+open statements) reuses the
--     same index for its statement-side filter/join; the aggregate is
--     computed live per request — deliberate for this scale (no
--     materialized view; revisit only if boards get slow — documented).
--
--   * `users.leaderboard_opt_out` — BOOLEAN NOT NULL DEFAULT false (the
--     spec). The per-user privacy switch (PLAN.md §9.1: "Leaderboards —
--     public by default + per-user opt-out"): when true, the user is
--     EXCLUDED from the PUBLIC per-statement and global boards. The
--     exceptions (documented in handlers/leaderboard.rs): the CALLER
--     always sees their own row + rank (self view — their own data), and
--     ADMINS see everyone. Ranks are computed over the FULL scored
--     population regardless of opt-out — toggling opt-out never reshuffles
--     other users' ranks, it only hides/shows one row.
--
-- Hidden-data rule: leaderboards carry scores/handles/roles only — all
-- already-public surfaces (the public profile exposes role + handles;
-- scores are public by the spec's "public by default"). No hidden-subtask
-- data, no emails, no user ids ride any board DTO (pinned by the
-- phase-29 API tests' key-set assertions).

-- ---------------------------------------------------------------- scores: best + latest
ALTER TABLE scores RENAME COLUMN aggregate_pct TO latest_score;
ALTER TABLE scores RENAME COLUMN computed_at TO latest_achieved_at;

-- Additive, nullable first — the backfill below populates them, then the
-- NOT NULL locks the invariant in. (A NOT NULL DEFAULT add would silently
-- seed wrong values for any row the backfill missed; this order cannot.)
ALTER TABLE scores
  ADD COLUMN best_score DOUBLE PRECISION
    CHECK (best_score >= 0 AND best_score <= 100),
  ADD COLUMN best_achieved_at TIMESTAMPTZ;

-- Backfill (documented above): the cached score WAS the best, and its
-- timestamp is the only achievement time ever recorded.
UPDATE scores
SET best_score = latest_score,
    best_achieved_at = latest_achieved_at;

ALTER TABLE scores
  ALTER COLUMN best_score SET NOT NULL,
  ALTER COLUMN best_achieved_at SET NOT NULL;

-- The per-statement board's order (and the global board's statement-side
-- filter): (statement_id, best_score DESC, best_achieved_at ASC).
CREATE INDEX scores_statement_best_idx
  ON scores (statement_id, best_score DESC, best_achieved_at ASC);

-- ---------------------------------------------------------------- users.leaderboard_opt_out
ALTER TABLE users
  ADD COLUMN leaderboard_opt_out BOOLEAN NOT NULL DEFAULT false;