-- 0013: Phase 26 — Favourites & collections.
--
-- Additive only (no destructive changes to existing data):
--
--   * `favorites` — one row per (user, statement) favourite. UNIQUE
--     (user_id, statement_id) makes the toggle idempotent at the DB level;
--     the statement_id index backs the browse `?favourited=true` filter
--     (EXISTS subquery per statement row).
--
--   * `collections` — a user-owned ordered list of statements.
--     - `owner_id` is ON DELETE CASCADE (DECISION: an owner's deletion
--       removes their collections — the collection is the owner's
--       organisation surface, not shared data; consistent with the Phase 25
--       `reputation_events.user_id` CASCADE stance. Unobservable through the
--       app today: there is no user-delete path).
--     - `visibility` is a Postgres enum (`collection_visibility`:
--       `public` / `private` — DECISION: enum over a boolean, the repo's
--       status-column convention (submission_status, curation_decision,
--       reputation_event_type, ...) and it leaves room for a future
--       visibility tier without a destructive change). Default `public`.
--     - `is_official` BOOLEAN DEFAULT FALSE — the spec's "admin/creator
--       official collections". SETTABLE ONLY BY CURATOR/ADMIN through the
--       API (documented role gate). INVARIANT enforced here at the DB level:
--       `is_official` implies `visibility = 'public'` (CHECK below) — an
--       official collection is public by definition, so the "visible to
--       everyone" listing rule can never contradict the row. The API forces
--       visibility = 'public' whenever it sets is_official = true (and
--       rejects the explicit is_official + private combination with a 400);
--       the CHECK is the race/corruption backstop.
--     - `updated_at` rides the repo's `set_updated_at()` trigger
--       (0001) — the schema test pins it on every mutable table.
--     - No statement_id here (the spec's "statement_id n/a"): a collection
--       references statements ONLY through `collection_items`.
--
--   * `collection_items` — the ordered membership rows.
--     - ORDERING SHAPE (DECISION): a `position` column that ALLOWS GAPS —
--       only (collection_id, statement_id) is unique; position is a sort
--       key, not a dense sequence. Rationale: "add with explicit position"
--       then never collides with an existing row (no shift bookkeeping, no
--       unique-violation errors on concurrent adds), and the reorder
--       endpoint renumbers the visible set to 0..n-1 whenever a dense order
--       is wanted. Ties break deterministically by id (ORDER BY position,
--       id). The composite index (collection_id, position) backs the
--       ordered items read AND the collection_id FK lookups.
--     - `statement_id` is ON DELETE CASCADE (DECISION — the Phase 17
--       interplay): deleting a statement removes its collection_items rows;
--       the COLLECTION itself survives with an empty (or shorter) item
--       list. This is the simple correct shape: the Phase 17 delete rule
--       requires draft + zero submissions, so a statement that ever had
--       submissions (the realistic favourites/collection targets) is never
--       deletable anyway; a deletable draft's favourites/items vanishing
--       with it is exactly right (a dangling item would render a dead card).
--       Same stance for `favorites.statement_id` (CASCADE — the favourite
--       belongs to the statement pair; the user's other favourites are
--       untouched). Both pins live in the schema test.
--     - `position >= 0` CHECK — the repo's position-constraint convention
--       (0001's subtasks position).

-- ---------------------------------------------------------------- enums
CREATE TYPE collection_visibility AS ENUM ('public', 'private');

-- ---------------------------------------------------------------- favorites
CREATE TABLE favorites (
  id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  user_id      UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  statement_id UUID NOT NULL REFERENCES statements (id) ON DELETE CASCADE,
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  -- The toggle's idempotency + the "no duplicates" invariant.
  UNIQUE (user_id, statement_id)
);

-- The browse `?favourited=true` filter: EXISTS per statement row, keyed by
-- statement_id (the user_id side is already covered by the unique index's
-- leading column when the filter binds a user).
CREATE INDEX favorites_statement_idx ON favorites (statement_id);

-- ---------------------------------------------------------------- collections
CREATE TABLE collections (
  id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  owner_id    UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  title       TEXT NOT NULL,
  slug        TEXT NOT NULL UNIQUE,
  description TEXT NOT NULL DEFAULT '',
  visibility  collection_visibility NOT NULL DEFAULT 'public',
  -- The spec's "admin/creator official collections" (API-gated: curator +
  -- admin only — see the module docs in handlers/collections.rs).
  is_official BOOLEAN NOT NULL DEFAULT FALSE,
  created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
  -- Official collections are public by definition (DECISION above): the
  -- flag and the visibility can never contradict at the row level.
  CONSTRAINT collections_official_is_public
    CHECK (NOT is_official OR visibility = 'public')
);

CREATE TRIGGER collections_set_updated_at
  BEFORE UPDATE ON collections
  FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- ---------------------------------------------------------------- collection_items
CREATE TABLE collection_items (
  id            UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  collection_id UUID NOT NULL REFERENCES collections (id) ON DELETE CASCADE,
  statement_id  UUID NOT NULL REFERENCES statements (id) ON DELETE CASCADE,
  -- Gaps allowed (DECISION above): a sort key, not a dense sequence.
  position      INTEGER NOT NULL DEFAULT 0 CHECK (position >= 0),
  -- One membership per (collection, statement); the add endpoint's 409.
  UNIQUE (collection_id, statement_id)
);

-- The ordered items read (ORDER BY position, id) + the collection_id FK
-- lookups (delete cascade, owner authz).
CREATE INDEX collection_items_collection_idx
  ON collection_items (collection_id, position);