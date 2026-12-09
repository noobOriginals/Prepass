-- 0011: Phase 24 — Curation v2: comments + editorial checklist.
--
-- Additive only (no destructive changes to existing data):
--
--   * `curation_comments` — the per-request conversation between the request's
--     submitter and its reviewers (the "communicative curation" goal).
--
--     DESIGN DECISION — threading depth: FLAT LIST per request (documented
--     Phase 24 decision). The `parent_id` self-FK is present (the schema
--     anticipates threading) but Phase 24 posts and renders a FLAT list —
--     curation conversations are short, two-party exchanges; a reply tree
--     would add UI machinery without payoff here. Phase 27's statement
--     discussions are the phase that gets two-level threading (its own table,
--     its own design); if curation comments ever need replies, `parent_id`
--     is already there and the API/UI can adopt it without a migration.
--
--     `body` is MARKDOWN TEXT — the API stores it verbatim (trimmed, capped);
--     sanitization lives in the frontend's Phase 13 renderer (the XSS
--     boundary), never here. The 10 000-character cap mirrors Phase 27's
--     eventual discussion body cap (one vocabulary for "comment body" across
--     the product); the DB CHECK is the defense-in-depth backstop of the API
--     bound (the seed_count stance).
--
--     SOFT DELETE: `deleted_at`/`deleted_by` mark a row deleted; the row is
--     KEPT (never physically removed by the API — audit trail, and the
--     conversation's shape stays intact). The API serves deleted comments
--     with `body = null` (a deleted comment's text must not stay readable —
--     deletion retracts the content); the UI renders a "[deleted]"
--     placeholder. Deletion rule: the comment's author, or a curator/admin
--     on the request's scope (documented).
--
--     `author_id` is RESTRICT (the users-are-never-deleted stance of
--     statement_validations.requested_by / statement_generations.requested_by);
--     `request_id` is CASCADE (a removed request removes its conversation).
--
--     Visibility (hidden-subtask rule): comments live in the REQUEST scope —
--     the request's submitter + curators/admins, exactly the curation review
--     payload's audience. No public endpoint reads the table.
--
--   * `curation_requests.checklist` (jsonb, nullable) — the editorial
--     checklist: five fixed items (clarity, example_quality,
--     scorer_correctness, test_coverage, difficulty_fit), each
--     `{"passed": bool|null, "note": string|null}` — `passed` is TRI-STATE
--     (null = not reviewed; the API treats "zero failed items" as "no
--     decision recorded", so an untouched item must NOT read as a failure).
--     SHAPE DECISION: a fixed-key object (not an array) — the five items are
--     a closed vocabulary (the spec names them), fixed keys make the Rust DTO
--     typed and partial saves impossible. The API validates the shape + the
--     per-item note cap (2 000 chars); JSONB (no DB shape constraint) matches
--     the repo's typed-jsonb convention (reference_solutions, evaluator_args,
--     generation results). Rejection REQUIRES at least one failed item — the
--     failed items + notes are the structured author feedback (the free-text
--     note became optional, Phase 24). Served within the REQUEST scope
--     (curators/admins + the submitter — the same audience as the review
--     payload; the author authored everything being assessed, so the
--     checklist carries no new exposure class for them). The author's UI
--     renders only the FAILED items on a rejection — the curator's working
--     state is not surfaced to them.
--
--   * `curation_requests.comment_seen_by` (jsonb, nullable) — the in-app
--     comment badge's "new" state: a `{user_id: rfc3339-timestamp}` map of
--     each participant's last thread view. MECHANISM DECISION (keep it
--     simple, no email): the badge is the comment COUNT (a correlated
--     subquery on the request DTO); the "new" indication is
--     `comments created after the caller's entry in this map, excluding the
--     caller's own` — computed by the comment-list endpoint, cleared by a
--     small mark-seen endpoint (the map entry). No per-comment read receipts,
--     no notification table — the smallest server-side state that gives both
--     sides an honest "N new since your last visit".
--
--   * `curation_comment_per_user_hour` rate-limit key (seeded 20) — every
--     comment is a write (the Phase 10 limiter; admin-editable via the
--     existing surface). Comments are cheap writes (no sandbox work, unlike
--     curation-submit/validation), so the budget is looser than those — but
--     finite (anti-spam on a two-party thread). Mark-seen and checklist
--     saves are NOT rate-limited: they are idempotent UI/editor state
--     updates, not content creation (documented).

CREATE TABLE curation_comments (
  id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  request_id  UUID NOT NULL REFERENCES curation_requests (id) ON DELETE CASCADE,
  author_id   UUID NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
  -- Threading (reserved): Phase 24 posts a FLAT list per request (decision
  -- above); the column future-proofs replies without a migration. Cascade so
  -- a future threaded adoption never orphans replies.
  parent_id   UUID REFERENCES curation_comments (id) ON DELETE CASCADE,
  -- Markdown text (the Phase 13 renderer is the XSS boundary — the API
  -- stores text, never HTML). 1..=10 000 chars: the API's cap as a DB
  -- backstop (empty is rejected by the API; the CHECK pins both bounds).
  body        TEXT NOT NULL CHECK (char_length(body) BETWEEN 1 AND 10000),
  created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
  -- Soft delete (never physically removed by the API): the row stays, the
  -- content is retracted (the API serves deleted rows with body = null).
  deleted_at  TIMESTAMPTZ,
  deleted_by  UUID REFERENCES users (id) ON DELETE SET NULL
);

-- The thread query: one request's comments in chronological order.
CREATE INDEX curation_comments_request_created_idx
  ON curation_comments (request_id, created_at);

-- Editorial checklist + comment-seen map (Phase 24 decisions above). Both
-- nullable — legacy requests carry NULLs for both.
ALTER TABLE curation_requests
  ADD COLUMN checklist JSONB,
  ADD COLUMN comment_seen_by JSONB;

-- Rate-limit key for the comment endpoints (see the design note above).
INSERT INTO rate_limit_configs (key, value)
VALUES ('curation_comment_per_user_hour', 20)
ON CONFLICT (key) DO NOTHING;