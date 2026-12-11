-- 0019: R-phase 3 (2026-12 review remediation) — M1: the curation race backstop.
--
-- Additive only (no destructive changes to existing data):
--
--   * One-pending-curation-request-per-statement: a PARTIAL UNIQUE INDEX on
--     (statement_id) WHERE decision = 'pending' — the race backstop for the
--     API's "one pending request per statement" rule. The API's 409
--     pre-check (SELECT ... WHERE decision = 'pending') is the friendly
--     path; two concurrent submissions (a double-click, a client retry —
--     both fit inside the 5/hour budget) can BOTH pass it, and without a
--     DB backstop both commit. The loser can then never be decided
--     (approve/reject flip on curation_status = 'pending') and the author
--     can never resubmit (the pre-check finds the stuck request): a
--     permanent lockout + a zombie in the curator inbox, from a benign
--     double-click (docs/reviews/2026-12-full-code-review.md §M1). The
--     index rejects the loser with SQLSTATE 23505, which the handler maps
--     to the SAME 409 the pre-check returns. Every sibling rule already
--     carries this backstop (statement_validations — 0009,
--     statement_generations — 0010, practice_sessions — 0017);
--     curation_requests was the last one without it.
--
--     NAMING — the plan sketch called the index
--     curation_requests_one_pending_per_statement; the `_uniq` suffix is
--     added for convention consistency with the sibling partial-unique
--     indexes (statement_validations_one_running_per_statement_uniq,
--     reputation_events_first_publish_uniq, ...).
--
--     DEFENSIVE PRE-CHECK — a database that ran the vulnerable handler
--     BEFORE this migration may already hold duplicate pending rows for
--     one statement (the race's damage). The unique index cannot be
--     created over them, and auto-dedup would FABRICATE decisions (which
--     row to decide is an editorial call, not a migration's). The
--     migration therefore fails loudly with an actionable message instead;
--     on a fresh database the pre-check is a no-op.

DO $$
DECLARE
  duplicated INT;
BEGIN
  SELECT COUNT(*) INTO duplicated
  FROM (
    SELECT statement_id
    FROM curation_requests
    WHERE decision = 'pending'
    GROUP BY statement_id
    HAVING COUNT(*) > 1
  ) duplicates;

  IF duplicated > 0 THEN
    RAISE EXCEPTION
      'duplicate pending curation requests exist for % statement(s) — resolve them (keep the newest, decide/delete the rest) before this migration can create the unique index; see docs/reviews/2026-12-full-code-review.md §M1',
      duplicated;
  END IF;
END
$$;

-- One pending curation request per statement (API 409 pre-check + this backstop).
CREATE UNIQUE INDEX curation_requests_one_pending_per_statement_uniq
  ON curation_requests (statement_id)
  WHERE decision = 'pending';