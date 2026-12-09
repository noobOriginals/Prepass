-- 0008: Phase 19 — revision history & diffs.
--
-- Additive only (no destructive changes to existing data):
--
--   * `statement_revisions` — one append-only row per recorded version of a
--     statement's CONTENT. Written by the API in the same transaction as the
--     change it records: at CREATE (revision 1 = the creation baseline, so
--     the first edit is diffable) and on every EDIT (the Phase 17 supersede
--     transaction appends revision MAX+1). `revision_no` is a per-statement
--     sequence, unique per (statement_id, revision_no).
--
--     `snapshot` holds the FULL review content — title, statement_md,
--     language, io_mode, reference_solutions + a subtasks array (position,
--     is_example, weight, io_mode override, input/expected text+files,
--     time/memory limits, comparison spec incl. tolerance + evaluator
--     source/args).
--
--     DESIGN DECISION (Phase 18 reviewer handoff): lifecycle fields are NOT
--     snapshotted — no `status`, `category`, `curation_status`,
--     `closed_by/closed_at/closed_reason`. Revisions record CONTENT edits
--     only; unpublish/close/reopen create NO revisions, and an edit made
--     while a statement is closed persists through a reopen and shows up in
--     the content diffs. A lifecycle transition must never land in a content
--     diff.
--
--     Hidden-data rule: snapshots contain hidden-subtask inputs/expected
--     outputs — the revision endpoints are author/curator-gated ONLY (same
--     exposure class as the curation review payload). No public endpoint
--     ever reads this table.
--
--   * `curation_requests.revision_no` — pins a request to the statement
--     version that was submitted for review (the current revision at
--     submit time). NULLABLE: legacy rows created before this migration
--     carry no pin, and the "changed since last review" indicator stays off
--     for them (documented Phase 19 behavior). No FK by design: the pin is
--     a revision number WITHIN the request's own statement; revisions are
--     only ever removed by a statement cascade (which removes the request
--     with it), so a composite FK would add no safety.

-- ---------------------------------------------------------------- revisions
CREATE TABLE statement_revisions (
  id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  statement_id UUID NOT NULL REFERENCES statements (id) ON DELETE CASCADE,
  revision_no  INT  NOT NULL CHECK (revision_no >= 1),
  author_id    UUID NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
  snapshot     JSONB NOT NULL,
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  CONSTRAINT statement_revisions_statement_revision_uniq
    UNIQUE (statement_id, revision_no)
);

-- Explicit statement_id index (the spec calls for it; the UNIQUE index
-- above already covers the statement_id prefix — this one keeps the FK
-- lookups and the "does this statement have revisions" probes obvious).
CREATE INDEX statement_revisions_statement_id_idx ON statement_revisions (statement_id);

-- Append-only: no updated_at column, no trigger (rows are never updated).

-- Backfill: every EXISTING statement gets revision 1 = its current content,
-- so the invariant "every statement has at least one revision" holds
-- uniformly (new statements get revision 1 from the create handler). The
-- baseline author is the statement's author — the only available proxy for
-- who created the content. Lifecycle fields are deliberately absent (see
-- the design note above).
INSERT INTO statement_revisions (statement_id, revision_no, author_id, snapshot)
SELECT
  s.id,
  1,
  s.author_id,
  jsonb_build_object(
    'title', s.title,
    'statement_md', s.statement_md,
    'language', s.language,
    'io_mode', s.io_mode,
    'reference_solutions', s.reference_solutions,
    'subtasks', COALESCE((
      SELECT jsonb_agg(
        jsonb_build_object(
          'position', st.position,
          'is_example', st.is_example,
          'weight', st.weight,
          'io_mode', st.io_mode,
          'input_text', st.input_text,
          'input_files', st.input_files,
          'expected_output', st.expected_output,
          'expected_files', st.expected_files,
          'time_target_ms', st.time_target_ms,
          'time_limit_ms', st.time_limit_ms,
          'memory_limit_mb', st.memory_limit_mb,
          'comparison', st.comparison,
          'tolerance', st.tolerance,
          'evaluator_source', st.evaluator_source,
          'evaluator_args', st.evaluator_args
        ) ORDER BY st.position
      )
      FROM subtasks st
      WHERE st.statement_id = s.id AND st.is_current
    ), '[]'::jsonb)
  )
FROM statements s;

-- ---------------------------------------------------------------- curation pin
ALTER TABLE curation_requests
  ADD COLUMN revision_no INT;
