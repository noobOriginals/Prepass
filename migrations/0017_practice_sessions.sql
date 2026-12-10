-- 0017: Phase 30 — Timed practice sessions (roadmap 5: competitive
-- programming features).
--
-- Additive only (no destructive changes to existing data):
--
--   * `practice_sessions` — one timed self-paced practice run per user.
--     - `user_id` ON DELETE CASCADE (the Phase 25/26 stance: a user's
--       private organisation surfaces — collections, reputation events —
--       go with the user; there is no user-delete path in the app today).
--     - TIME BUDGET (DECISION): `time_budget_minutes` INTEGER in
--       MINUTES (the natural unit for a practice session — "90 minutes"
--       reads naturally, seconds would not) with a CHECK for sane bounds:
--       5..=480 (a 5-minute flash round up to an 8-hour marathon). The
--       API validates the same bounds (400 outside) — the CHECK is the
--       corruption/race backstop.
--     - STATUS (DECISION): a Postgres ENUM (`practice_session_status`:
--       `active` / `summary` / `abandoned`) over constrained text — the
--       repo's status-column convention (submission_status,
--       curation_decision, collection_visibility, ...). The lifecycle is
--       start → active → summary (ended, summary computed + stored) or
--       active → abandoned; both terminal states are immutable (the API
--       409s any transition out of a terminal state).
--     - LIFECYCLE INVARIANT (CHECK): `active` ⇒ `ended_at IS NULL`;
--       `summary`/`abandoned` ⇒ `ended_at IS NOT NULL`. `started_at` is
--       the session's start (never null); `ended_at` is set once, by the
--       end/abandon transition.
--     - ONE ACTIVE SESSION PER USER (DECISION): a PARTIAL UNIQUE INDEX
--       `WHERE status = 'active'`. Starting a new session while one is
--       active → the API answers 409 ("end or abandon your current
--       session first" — the documented alternative, auto-abandoning the
--       old session, was considered and REJECTED: silently killing a
--       running session destroys its in-flight state; a 409 makes the
--       user decide). The index is the race backstop for concurrent
--       starts (the API maps the unique violation to the same 409).
--     - `summary` JSONB (nullable) — the STORED summary snapshot, computed
--       on `end` (DECISION: store-on-end over live-compute — the summary
--       is the session's RECORD; a stable snapshot cannot drift under the
--       session even if later data moves. Submissions are immutable after
--       judging, so the only thing the snapshot can miss is a submission
--       still in flight at end time — documented + accepted: it stays
--       tagged and visible on the submission surfaces, it just does not
--       retro-appear in the stored summary). The typed shape lives in
--       apps/api/src/models.rs (`PracticeSessionSummary`) and is pinned by
--       the schema + API tests. The summary carries scores/titles ONLY —
--       all owner-visible (the session is private); no hidden-subtask
--       data, ever.
--     - SESSION DELETION (DECISION): sessions are NEVER deleted in this
--       phase — there is no delete endpoint. An abandoned/summaried
--       session simply sits (the summary IS the record). The FK stances
--       below (items CASCADE, submissions SET NULL) are future-proofing
--       for a delete path that does not exist yet.
--     - `updated_at` rides the repo's `set_updated_at()` trigger (0001) —
--       the status transitions are UPDATEs.
--
--   * `practice_session_items` — the session's FIXED problem list.
--     - DECISION (spec: "pick problems → start session"): the items are
--       written ONCE at start (position = the pick order, dense 0..n-1)
--       and never change — there are no add/remove item endpoints. The
--       session's problem set is the record of what the user picked.
--     - `position` INTEGER >= 0 CHECK (the repo's position-constraint
--       convention — 0001's subtasks / 0013's collection_items). Dense
--       here (written once, in order — no gap mechanics needed, unlike
--       collections' mutable reorder).
--     - UNIQUE (session_id, statement_id) — one problem once per session.
--     - `session_id` ON DELETE CASCADE (a deleted session's items go with
--       it — moot this phase: no delete path).
--     - `statement_id` ON DELETE CASCADE (the Phase 13/26 stance: a
--       deleted statement's membership rows vanish; the SESSION survives
--       with a shorter item list). Moot in practice for the realistic
--       case: the Phase 17 delete rule requires draft + zero submissions,
--       and a statement that ever had submissions (the session targets)
--       is never deletable.
--     - Index (session_id, position) — the ordered items read + the
--       session_id FK lookups (the collections_items index shape).
--
--   * `submissions.practice_session_id` — the TAG (the Phase 29 handoff:
--     sessions tag SUBMISSIONS, NOT `scores` — the all-time best/latest
--     cache stays untouched; per-session per-problem bests are a
--     SEPARATE aggregation over judge_runs, computed on `end`).
--     - Nullable (untagged submissions are the norm — the tag is the
--       "solve in this session" flow's optional extra).
--     - ON DELETE SET NULL (DECISION): a deleted session's submissions
--       SURVIVE, untagged — a submission is the user's work; it must
--       never vanish with the practice wrapper around it. (Moot this
--       phase — no delete path — but the stance is the safe one.)
--     - Index for the summary aggregation + any future "submissions in
--       this session" read.
--
-- Hidden-subtask rule: nothing here extends a statement — session items
-- surface the PUBLIC statement summary; the summary snapshot carries
-- scores/titles/attempts only (owner-visible private data). No hidden
-- inputs/expected outputs ride any practice DTO (pinned by the phase-30
-- API tests' key-set assertions).

-- ---------------------------------------------------------------- enums
CREATE TYPE practice_session_status AS ENUM ('active', 'summary', 'abandoned');

-- ---------------------------------------------------------------- practice_sessions
CREATE TABLE practice_sessions (
  id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  user_id             UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  -- MINUTES (documented above) + the sane-bounds CHECK (5..=480).
  time_budget_minutes INTEGER NOT NULL
    CHECK (time_budget_minutes >= 5 AND time_budget_minutes <= 480),
  status              practice_session_status NOT NULL DEFAULT 'active',
  started_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
  ended_at            TIMESTAMPTZ,
  -- The stored summary snapshot (null until `end` — see the decision
  -- above; the typed shape is pinned by the API tests).
  summary             JSONB,
  created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
  -- The lifecycle invariant: only terminal states carry an ended_at.
  CONSTRAINT practice_sessions_ended_at_matches_status
    CHECK (
      (status = 'active' AND ended_at IS NULL)
      OR (status <> 'active' AND ended_at IS NOT NULL)
    )
);

-- ONE ACTIVE SESSION PER USER (documented above): the partial unique
-- index is the race backstop — the API answers 409 for the normal case
-- and maps a unique violation here to the same 409.
CREATE UNIQUE INDEX practice_sessions_one_active_per_user
  ON practice_sessions (user_id)
  WHERE status = 'active';

-- The caller's history read (WHERE user_id = $1 ORDER BY created_at
-- DESC) — the leading column of the unique index does NOT serve it (the
-- partial index only covers active rows).
CREATE INDEX practice_sessions_user_created_idx
  ON practice_sessions (user_id, created_at DESC);

CREATE TRIGGER practice_sessions_set_updated_at
  BEFORE UPDATE ON practice_sessions
  FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- ---------------------------------------------------------------- practice_session_items
CREATE TABLE practice_session_items (
  id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  session_id   UUID NOT NULL REFERENCES practice_sessions (id) ON DELETE CASCADE,
  statement_id UUID NOT NULL REFERENCES statements (id) ON DELETE CASCADE,
  -- Dense 0..n-1, written once at start (documented above).
  position     INTEGER NOT NULL CHECK (position >= 0),
  -- One problem once per session (the start endpoint's 400 on duplicate
  -- slugs is the API-side guard; this is the invariant).
  UNIQUE (session_id, statement_id)
);

-- The ordered items read (ORDER BY position, id) + the session_id FK
-- lookups (delete cascade, owner authz, the summary aggregation).
CREATE INDEX practice_session_items_session_idx
  ON practice_session_items (session_id, position);

-- ---------------------------------------------------------------- submissions tagging
ALTER TABLE submissions
  ADD COLUMN practice_session_id UUID
    REFERENCES practice_sessions (id) ON DELETE SET NULL;

-- The summary aggregation (submissions of one session) + the tagging
-- invariant checks at submit time.
CREATE INDEX submissions_practice_session_id_idx
  ON submissions (practice_session_id);
