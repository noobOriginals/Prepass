-- 0014: Phase 27 — Discussions & community moderation.
--
-- Additive only (no destructive changes to existing data):
--
--   * `discussion_comments` — the per-statement discussion thread (roadmap
--     4: community features).
--
--     DESIGN DECISION — threading depth: TWO LEVELS (documented Phase 27
--     decision). A comment is either TOP-LEVEL (`parent_id IS NULL`) or a
--     REPLY to a top-level comment. A reply can NOT have replies — the rule
--     is enforced in the API (posting a reply whose parent is itself a
--     reply is a 400; a parent that does not exist or belongs to another
--     statement is a 404 — existence is not leaked across statements). The
--     self-FK is ON DELETE CASCADE so removing a top-level comment (a
--     physical delete — the API only ever SOFT-deletes) never orphans its
--     replies. This is the threading Phase 24's `curation_comments.parent_id`
--     was reserved for (migration 0011's note); curation stays flat by its
--     own decision.
--
--     `body` is MARKDOWN TEXT — the API stores it verbatim (trimmed, capped);
--     sanitization lives in the frontend's Phase 13 renderer (the XSS
--     boundary), never here. The 10 000-character cap is the SAME vocabulary
--     as Phase 24's curation-comment body (migration 0011 promised this);
--     the DB CHECK is the defense-in-depth backstop of the API bound.
--
--     SOFT DELETE (the Phase 24 pattern): `deleted_at`/`deleted_by` mark a
--     row deleted; the row is KEPT (never physically removed by the API —
--     audit trail, and the thread's shape stays intact: replies under a
--     deleted top-level comment remain, rendered under its "[deleted]"
--     placeholder). The API serves deleted comments with `body = null`
--     (a deleted comment's text must not stay readable — deletion retracts
--     the content); the UI renders a "[deleted]" placeholder. Deletion rule
--     (documented): the comment's AUTHOR, or a MODERATOR/ADMIN — the public
--     discussion surface gets moderation tooling, which is the moderator/
--     admin role pair (Phase 18), NOT curators (the curation thread's
--     reviewer-scope deletion does not apply to a public surface).
--
--     `statement_id` is ON DELETE CASCADE (a deleted statement's discussion
--     vanishes with it — fine; the Phase 17 delete rule makes a statement
--     with any history undeletable anyway). `user_id` is ON DELETE CASCADE
--     — the DOCUMENTED USER-CASCADE STANCE Phase 26 pinned for
--     collections/favourites/reputation (unobservable through the app:
--     there is no user-delete path). NOTE the deliberate divergence from
--     `curation_comments.author_id` (RESTRICT): the curation thread is a
--     two-party audit record inside the curation workflow; a discussion
--     comment is public user content that follows the platform-wide
--     user-content cascade. `deleted_by` is ON DELETE SET NULL (the row
--     survives; the attribution drops — same as Phase 24).
--
--     Visibility (documented Phase 27 decision): the discussion is visible
--     EXACTLY WHERE THE STATEMENT IS VISIBLE — published+open: everyone
--     (anonymous readers included — it is a public surface); closed: the
--     statement's OWNER only (the Phase 18 existence-hiding rule — a
--     non-owner gets the same 404 as a missing statement); draft: 404. The
--     API enforces this per endpoint; posting additionally requires the
--     statement to be OPEN (a closed statement takes no new content — the
--     same stance as submissions; the owner sees the thread read-only).
--
--   * `comment_reports` — the report/flag flow feeding the moderator/admin
--     queue (the Phase 18 admin-surface pattern).
--
--     `status` is a Postgres ENUM (`comment_report_status`:
--     `pending` / `resolved` / `dismissed`) — DECISION: enum over
--     constrained text, the repo's status-column convention (the Phase 26
--     `collection_visibility` note). Semantics (documented): RESOLVE = the
--     report is UPHELD → the comment is soft-deleted (deleted_by = the
--     acting moderator/admin) AND the report marked `resolved`; DISMISS =
--     the report is REJECTED → the comment stays and the report is marked
--     `dismissed`. Both actions set `resolved_by`/`resolved_at` and record
--     an audit event (the Phase 10/18 pattern).
--
--     UNIQUE (comment_id, reporter_id) — ONE report per user per comment
--     (the duplicate is a 409 at the API, and a lost insert race answers
--     the same 409 — the constraint is the invariant, never a 500; the
--     Phase 26 favourites stance). `comment_id` is ON DELETE CASCADE: a
--     removed comment removes its reports (and a removed statement removes
--     its comments — the cascade chains). `reporter_id` is ON DELETE
--     CASCADE — the documented user-CASCADE stance (a deleted user's
--     reports leave the queue; unobservable today — no user-delete path).
--     `resolved_by` is ON DELETE SET NULL.
--
--     `reason` is capped at 2 000 chars (the documented bound; the API
--     trims + validates, the DB CHECK is the backstop — the body-cap
--     stance). The queue index on `status` backs the moderator queue's
--     default `?status=pending` read.
--
--   * Rate-limit keys (the Phase 10 limiter mechanism — seeded here,
--     admin-editable via the existing surface, read per check):
--       - `discussion_comment_cooldown_sec` = 30 — the COOLDOWN: the
--         limiter's sliding window whose WINDOW LENGTH IS THE COOLDOWN
--         (budget 1 per window — at most one comment per 30 s per user).
--         The key's VALUE is the window in seconds. (The value is bounded
--         >= 1 by the Phase 1 `rate_limit_configs` CHECK and the admin
--         surface's 1..1000 bound — a cooldown is always active.)
--       - `discussion_comment_per_day` = 50 — the DAILY CAP: a fixed 24 h
--         sliding window whose BUDGET is the key's value (50 comments per
--         day per user).
--     Validation runs BEFORE the budget (the Phase 24 ordering — a 400/404
--     costs nothing). Reports are NOT rate-limited beyond the UNIQUE
--     constraint (documented stance — see handlers/discussions.rs).

CREATE TYPE comment_report_status AS ENUM ('pending', 'resolved', 'dismissed');

-- ---------------------------------------------------------------- discussion_comments
CREATE TABLE discussion_comments (
  id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  statement_id UUID NOT NULL REFERENCES statements (id) ON DELETE CASCADE,
  user_id      UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  -- Two-level threading (DECISION above): a reply's parent must be a
  -- TOP-LEVEL comment of the SAME statement — the API enforces the depth
  -- rule (a reply cannot have replies); the FK enforces existence.
  parent_id    UUID REFERENCES discussion_comments (id) ON DELETE CASCADE,
  -- Markdown text (the Phase 13 renderer is the XSS boundary — the API
  -- stores text, never HTML). 1..=10 000 chars: the API's cap as a DB
  -- backstop (empty is rejected by the API; the CHECK pins both bounds).
  body         TEXT NOT NULL CHECK (char_length(body) BETWEEN 1 AND 10000),
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  -- Soft delete (never physically removed by the API): the row stays, the
  -- content is retracted (the API serves deleted rows with body = null).
  deleted_at   TIMESTAMPTZ,
  deleted_by   UUID REFERENCES users (id) ON DELETE SET NULL
);

-- The thread query: one statement's TOP-LEVEL comments in chronological
-- order (the paginated list); replies ride their own parent_id index.
CREATE INDEX discussion_comments_statement_created_idx
  ON discussion_comments (statement_id, created_at);

-- The replies read: all replies of the top-level comments on a page.
CREATE INDEX discussion_comments_parent_idx
  ON discussion_comments (parent_id);

-- ---------------------------------------------------------------- comment_reports
CREATE TABLE comment_reports (
  id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  comment_id   UUID NOT NULL REFERENCES discussion_comments (id) ON DELETE CASCADE,
  reporter_id  UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  -- The reporter's reason (capped — DECISION above; the API trims +
  -- validates, the CHECK is the backstop).
  reason       TEXT NOT NULL CHECK (char_length(reason) BETWEEN 1 AND 2000),
  status       comment_report_status NOT NULL DEFAULT 'pending',
  -- Set by BOTH actions (resolve AND dismiss — documented semantics).
  resolved_by  UUID REFERENCES users (id) ON DELETE SET NULL,
  resolved_at  TIMESTAMPTZ,
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  -- One report per user per comment (the API's 409 + the race backstop).
  UNIQUE (comment_id, reporter_id)
);

-- The moderator queue's default read (?status=pending, then the other
-- statuses / all).
CREATE INDEX comment_reports_status_idx ON comment_reports (status);

-- ---------------------------------------------------------------- rate-limit keys
INSERT INTO rate_limit_configs (key, value)
VALUES
  ('discussion_comment_cooldown_sec', 30),
  ('discussion_comment_per_day', 50)
ON CONFLICT (key) DO NOTHING;