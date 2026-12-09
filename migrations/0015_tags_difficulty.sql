-- 0015: Phase 28 — Tags & difficulty ratings.
--
-- Additive only (no destructive changes to existing data):
--
--   * `tags` — the platform's tag vocabulary (roadmap 5: problem metadata).
--     Tags are NEW metadata ALONGSIDE the category (Phase 3) — the
--     category/curation badge system is untouched.
--
--     DESIGN DECISION — slug shape: AUTO-GENERATED FROM THE NAME, not
--     user-editable. The slug is the `/tags/{slug}` route key; the
--     statement form and the curation approve override assign tags BY
--     NAME (the API resolves/creates them). The slug is derived with the
--     same slugifier as statement slugs (validation.rs `generate_slug`:
--     lowercase [a-z0-9-], separator runs collapsed) and deduplicated
--     with the `-2`, `-3`, … suffix loop (the statement-slug pattern) —
--     two names that slugify alike ("C++" vs "c") can never collide.
--
--     `name` is UNIQUE with a 1..=50-char CHECK (the documented cap: the
--     API trims + validates, the CHECK is the backstop — the body-cap
--     stance). CASE-INSENSITIVE DEDUP (DECISION): the API matches
--     requested names case-insensitively (`lower(name)`) and stores the
--     CANONICAL name (the first creation's casing); the unique index on
--     `lower(name)` below is the DB-level invariant that makes
--     "Algorithms"/"algorithms" coexistence impossible even under a
--     concurrent-create race.
--
--     NO updated_at trigger (and no updated_at column): a tag row is
--     IMMUTABLE in this phase — there is no tag update endpoint (a rename
--     would orphan the slug route key + the stored links' display) and
--     no tag DELETE endpoint either (DECISION: tags are NEVER DELETED in
--     Phase 28 — an unused tag just sits in the table; the tag pages
--     render it with a zero count). A future rename/gc feature is a
--     deliberate additive change, not an accident.
--
--   * `statement_tags` — the membership rows.
--     - `statement_id` is ON DELETE CASCADE (DECISION — documented): a
--       deleted statement's tag LINKS vanish with it; the TAGS themselves
--       SURVIVE (they are shared vocabulary, not statement-owned data).
--       The Phase 17 delete rule (draft + zero submissions) keeps this
--       rare anyway — a statement with history is never deletable.
--     - `tag_id` is ON DELETE CASCADE — the symmetric FK stance; with no
--       tag-delete endpoint it is a corruption backstop only (a manually
--       removed tag removes its links, never orphans them).
--     - UNIQUE (statement_id, tag_id) — one link per pair (the API
--       resolves names to ids and replaces the whole set on every write,
--       so the constraint is the invariant, never a 500 — the Phase 26
--       favourites stance).
--     - Indexes on BOTH FKs: the statement side backs the statement
--       detail/author reads + the edit's link replacement; the tag side
--       backs the tag filter (`?tag=`) + the `/tags/{slug}` page reads.
--     - The per-statement cap (≤10 tags) is an API rule (a 400); it is
--       deliberately NOT a DB trigger — the API owns the bound, the
--       UNIQUE constraint owns the pair invariant.
--
--   * `statements.difficulty` — SMALLINT, NULLABLE, CHECK 1..=5 (the
--     spec's 1–5 scale). Author-set (the create/update statement
--     endpoints accept it; validation is 400 outside 1..=5), PUBLIC
--     metadata (rides the statement DTOs + the browse badges). NULL =
--     unset (the authoring form's "Unset" option; the browse cards show
--     no badge). No backfill — existing statements simply have no
--     difficulty yet.

-- ---------------------------------------------------------------- tags
CREATE TABLE tags (
  id         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  -- 1..=50 chars (the documented cap; the API trims + validates, the
  -- CHECK is the backstop). Exact-name uniqueness.
  name       TEXT NOT NULL UNIQUE CHECK (char_length(name) BETWEEN 1 AND 50),
  -- Auto-generated from the name (DECISION above) — the /tags/{slug}
  -- route key; uniqueness enforced here, collision suffixes added by the
  -- API's resolve loop.
  slug       TEXT NOT NULL UNIQUE,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- The case-insensitive dedup invariant (DECISION above): "Algorithms" and
-- "algorithms" can never coexist — the API matches on lower(name) and
-- stores the canonical name; this index is the race-proof backstop.
CREATE UNIQUE INDEX tags_name_lower_uidx ON tags (lower(name));

-- ---------------------------------------------------------------- statement_tags
CREATE TABLE statement_tags (
  id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  statement_id UUID NOT NULL REFERENCES statements (id) ON DELETE CASCADE,
  tag_id       UUID NOT NULL REFERENCES tags (id) ON DELETE CASCADE,
  -- One link per (statement, tag) pair — the invariant, never a 500.
  UNIQUE (statement_id, tag_id)
);

-- The statement side: the detail/author reads + the edit's link
-- replacement (DELETE ... WHERE statement_id = $1).
CREATE INDEX statement_tags_statement_idx ON statement_tags (statement_id);

-- The tag side: the browse `?tag=` filter (EXISTS per statement row) +
-- the /tags/{slug} page reads.
CREATE INDEX statement_tags_tag_idx ON statement_tags (tag_id);

-- ---------------------------------------------------------------- statements.difficulty
ALTER TABLE statements
  ADD COLUMN difficulty SMALLINT CHECK (difficulty BETWEEN 1 AND 5);