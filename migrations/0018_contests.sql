-- 0018: Phase 31 — Contests: model, management & participation (roadmap 5:
-- competitive programming features, final category).
--
-- Additive only (no destructive changes to existing data):
--
--   * `contests` — a scheduled competition window over an ordered problem
--     set.
--     - `slug` TEXT UNIQUE (the URL namespace is contests-only — statement
--       and collection slugs live in their own tables; no cross-table
--       collision possible). 3..=64 lowercase letters/digits/hyphens,
--       validated by the API (the statement/collection slug rule).
--     - `title` / `description_md` — the contest's public card + detail
--       text (markdown, sanitized by the frontend renderer). Bounded by the
--       API (title 1..=120, description_md <= 2000 — the collections'
--       short-form budget; documented in handlers/contests.rs).
--     - WINDOW: `starts_at` / `ends_at` TIMESTAMPTZ with the CHECK
--       `ends_at > starts_at` (the API 400s the inverted window — the CHECK
--       is the corruption/race backstop). DECISION — a contest's window MAY
--       be in the past AT CREATION (a draft is just a record; the lifecycle
--       gates participation: tagging requires `published` AND inside the
--       window, and `publish` requires the window to not have ended yet —
--       `ends_at > now()` — so a fully-past window can never go live).
--       A past window at creation is odd but harmless; allowing it keeps
--       the create path simple (no clock-dependent 400s).
--     - STATUS (DECISION): a Postgres ENUM (`contest_status`:
--       `draft` / `published` / `finished` / `cancelled` — the spec's
--       lifecycle) over constrained text — the repo's status-column
--       convention (submission_status, practice_session_status, ...). The
--       lifecycle is draft → published → finished/cancelled; `finished`
--       and `cancelled` are TERMINAL (the API 409s any transition out of
--       one; Phase 32's auto-finish transition at `ends_at` is a separate
--       phase — Phase 31 finishes manually).
--     - CREATOR FK (DECISION): `creator_id` ON DELETE **RESTRICT** — a
--       contest is a RECORD (unlike a collection, which is the owner's
--       private organisation): the community may have participated in it,
--       its tagged submissions reference it, and deleting the user would
--       silently destroy that history. The app has no user-delete path
--       today; if one ever lands, contests must outlive their creators (or
--       a soft-delete/anonymization step must run first). The alternative
--       (CASCADE) was considered and rejected for exactly that reason.
--     - VISIBILITY (DECISION): a Postgres ENUM (`contest_visibility`:
--       `public` / `private`) — NOT a boolean — the repo's visibility-
--       column convention (collection_visibility). Public contests list for
--       everyone; private ones only for their creator and admins (the
--       detail 404s for everyone else — existence hidden, the repo-wide
--       convention). Default 'public'.
--     - NO DELETE ENDPOINT (DECISION): the lifecycle IS the record —
--       `cancelled` is the terminal "this never/should not happen" state.
--       A delete path would orphan tagged submissions (the FK below is
--       SET NULL future-proofing for a delete that does not exist yet).
--     - `updated_at` rides the repo's `set_updated_at()` trigger (0001) —
--       the schedule edits + status transitions are UPDATEs.
--
--   * `contest_problems` — the contest's ORDERED problem set.
--     - DECISION (spec: "contest_problems (ordered)" + "add/remove
--       problems"): unlike practice-session items (fixed at start), a
--       contest's problem set is MUTABLE while the contest is DRAFT — the
--       management surface adds/removes problems; once PUBLISHED the set is
--       LOCKED (the contest is live — participants may have started; the
--       API 409s add/remove/publish-path edits against a non-draft).
--       finished/cancelled are immutable too.
--     - `position` INTEGER >= 0 CHECK — the problem order (the repo's
--       position-constraint convention — 0001's subtasks / 0013's
--       collection_items / 0017's session items). Add appends (max + 1)
--       or takes an explicit position (gaps allowed — same ordering shape
--       as collection_items; there is no reorder endpoint this phase).
--     - UNIQUE (contest_id, statement_id) — one problem once per contest.
--     - `contest_id` ON DELETE CASCADE (moot this phase — no contest-delete
--       path; future-proofing).
--     - `statement_id` ON DELETE CASCADE (the Phase 13/26 stance: a
--       deleted statement's membership rows vanish; the CONTEST survives
--       with a shorter problem list). The problem list READS filter to
--       published + open statements (the collections' item-visibility
--       rule — a takedown must not resurrect through a public contest);
--       the rows survive such statements and reappear in place if the
--       statement is republished.
--     - Index (contest_id, position) — the ordered problems read + the
--       contest_id FK lookups (the practice_session_items index shape).
--
--   * `submissions.contest_id` — the TAG (the Phase 30 handoff: contests
--     tag SUBMISSIONS the SAME way sessions do, and NEITHER tags `scores` —
--     the all-time best/latest cache stays untouched; Phase 32's standings
--     compute LIVE over the window from the tagged submissions, a separate
--     aggregation).
--     - Nullable (untagged submissions are the norm — the tag is the
--       "submit to this contest" flow's optional extra).
--     - ON DELETE SET NULL (DECISION — the Phase 30 stance): a deleted
--       contest's submissions SURVIVE, untagged — a submission is the
--       user's work; it must never vanish with the contest wrapper around
--       it. (Moot this phase — no delete path — but the stance is the safe
--       one.)
--     - Index for the Phase 32 standings aggregation + the detail page's
--       participation count.
--     - DECISION — a submission may carry BOTH tags (a practice session
--       AND a contest): the columns are independent, the consumers are
--       independent (the session summary reads the session tag; Phase 32's
--       standings read the contest tag), and a user practicing during a
--       live contest should not be forced to choose. Mutually-exclusive
--       tagging was considered and rejected (cross-validation would fail
--       legitimate submissions with a 4xx the user cannot resolve).
--
-- Hidden-subtask rule: nothing here extends a statement — contest problems
-- surface the PUBLIC statement summary; the listing carries titles/counts
-- (public by design). No hidden inputs/expected outputs ride any contest
-- DTO (pinned by the phase-31 API tests' key-set assertions).

-- ---------------------------------------------------------------- enums
CREATE TYPE contest_status AS ENUM ('draft', 'published', 'finished', 'cancelled');
CREATE TYPE contest_visibility AS ENUM ('public', 'private');

-- ---------------------------------------------------------------- contests
CREATE TABLE contests (
  id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  slug           TEXT NOT NULL UNIQUE,
  title          TEXT NOT NULL,
  description_md TEXT NOT NULL DEFAULT '',
  -- The window (DECISION: a past window is allowed at creation — the
  -- lifecycle gates participation; see the header).
  starts_at      TIMESTAMPTZ NOT NULL,
  ends_at        TIMESTAMPTZ NOT NULL,
  status         contest_status NOT NULL DEFAULT 'draft',
  -- RESTRICT (DECISION — a contest is a record; see the header).
  creator_id     UUID NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
  visibility     contest_visibility NOT NULL DEFAULT 'public',
  created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
  CONSTRAINT contests_window_ordered CHECK (ends_at > starts_at)
);

-- The listing read (public contests for everyone; the creator's own +
-- admins see all) orders by status + window — a plain index on starts_at
-- serves it at this scale (documented: no materialized listing yet).
CREATE INDEX contests_starts_at_idx ON contests (starts_at);

CREATE TRIGGER contests_set_updated_at
  BEFORE UPDATE ON contests
  FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- ---------------------------------------------------------------- contest_problems
CREATE TABLE contest_problems (
  id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  contest_id   UUID NOT NULL REFERENCES contests (id) ON DELETE CASCADE,
  statement_id UUID NOT NULL REFERENCES statements (id) ON DELETE CASCADE,
  -- The problem order (append = max + 1 or explicit; gaps allowed — the
  -- collection_items ordering shape).
  position     INTEGER NOT NULL CHECK (position >= 0),
  -- One problem once per contest (the add endpoint's 409 on duplicate is
  -- the API-side guard; this is the invariant).
  UNIQUE (contest_id, statement_id)
);

-- The ordered problems read (ORDER BY position, id) + the contest_id FK
-- lookups (delete cascade, the Phase 32 standings aggregation).
CREATE INDEX contest_problems_contest_idx
  ON contest_problems (contest_id, position);

-- ---------------------------------------------------------------- submissions tagging
ALTER TABLE submissions
  ADD COLUMN contest_id UUID
    REFERENCES contests (id) ON DELETE SET NULL;

-- The Phase 32 standings aggregation (submissions of one contest inside
-- the window) + the detail page's participation count.
CREATE INDEX submissions_contest_id_idx
  ON submissions (contest_id);
