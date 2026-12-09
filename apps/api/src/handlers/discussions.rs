//! Per-statement discussions & community moderation (Phase 27 — roadmap 4).
//!
//! The discussion is the statement's public conversation surface:
//!
//!   * `GET  /api/statements/{slug}/comments` — the thread (paginated
//!     top-level comments, each with its replies; chronological). PUBLIC —
//!     anonymous readers included (it is a public surface).
//!   * `POST /api/statements/{slug}/comments` — post (auth; markdown body;
//!     optional `parent_id` for a reply). TWO-LEVEL threading: a reply's
//!     parent must be a TOP-LEVEL comment of the SAME statement — a reply
//!     cannot have replies (400); a missing/cross-statement parent is a 404
//!     (existence is not leaked). Rate-limited (cooldown + daily cap — the
//!     Phase 27 keys on the Phase 10 limiter).
//!   * `DELETE /api/statements/{slug}/comments/{id}` — SOFT delete by the
//!     comment's AUTHOR or a MODERATOR/ADMIN (the public surface gets the
//!     Phase 18 moderation role pair — NOT curators; documented divergence
//!     from the curation thread). The row is kept; the API retracts the body
//!     (the Phase 24 pattern); in-scope-not-allowed → 403; out-of-scope /
//!     already-deleted → 404.
//!   * `POST /api/statements/{slug}/comments/{id}/report` — report/flag
//!     (auth; reason; ONE report per user per comment — UNIQUE, duplicate →
//!     409 incl. the insert race; self-report → 400). NOT rate-limited
//!     beyond the UNIQUE constraint (documented stance below).
//!   * `GET  /api/admin/comment-reports` — the moderator/admin queue
//!     (paginated; `?status=` pending|resolved|dismissed|all, default
//!     pending; oldest first — a FIFO queue so reports are not starved).
//!   * `POST /api/admin/comment-reports/{id}/resolve` — act on a pending
//!     report: `resolve` = UPHELD → soft-delete the comment + mark the
//!     report resolved; `dismiss` = REJECTED → the comment stays + mark
//!     dismissed. Both set resolved_by/resolved_at + an audit event (the
//!     Phase 10/18 pattern). Pending-only (409 after).
//!
//! VISIBILITY (documented Phase 27 decision): the discussion is visible
//! EXACTLY WHERE THE STATEMENT IS VISIBLE — the statement's public-detail
//! rule: published → everyone (anonymous included); closed → the statement's
//! OWNER only (the Phase 18 existence-hiding rule — a non-owner gets the
//! same 404 as a missing statement); draft/missing → 404. The statement-
//! scoped endpoints (GET/POST/DELETE/report) all pass through the same gate.
//! Posting additionally requires the statement to be OPEN (a closed statement
//! takes no new content — the submission stance; the owner sees the thread
//! read-only, 409). The ADMIN queue endpoints are role-gated only (moderator/
//! admin) — a moderator can action reports on a closed statement's comments
//! through the queue even though the statement-scoped surface is owner-only.
//!
//! RATE LIMITING (documented): posting enforces the cooldown
//! (`discussion_comment_cooldown_sec` — the limiter's sliding window whose
//! WINDOW IS the cooldown) AND the daily cap (`discussion_comment_per_day`)
//! via [`rate_limit::enforce_discussion_comment`], AFTER input validation
//! (the Phase 24 ordering — a 400/404 costs nothing). REPORTS are deliberately
//! NOT rate-limited beyond the UNIQUE (comment_id, reporter_id) constraint:
//! a report is a request for moderator attention, not content creation; the
//! constraint bounds a user to one report per comment, the self-report 400
//! removes the free-report trick, and the queue itself is the mitigation
//! (dismissals are one click). DELETE is not rate-limited either (the Phase
//! 24 stance — a delete is not content creation).
//!
//! Hidden-subtask rule: comments are user content on a PUBLIC surface — the
//! endpoints never read subtask/reference/generator data. The Phase 13
//! sanitized renderer is the XSS boundary: the API stores text verbatim.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::audit;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::models::{
    CommentReport, CommentReportActionRequest, CommentReportRequest, CommentReportStatus,
    DiscussionComment, DiscussionCommentRequest, DiscussionThreadItem, Role, StatementStatus,
    MAX_COMMENT_REPORT_REASON_LEN, MAX_DISCUSSION_COMMENT_LEN,
};
use crate::pagination::{Page, Pagination};
use crate::rate_limit;
use crate::state::AppState;

// ---------------------------------------------------------------- row types

/// The statement slice the visibility gate + handlers need (no subtask/
/// reference data — the discussion never touches hidden content).
#[derive(sqlx::FromRow)]
struct DiscussionStatement {
    id: Uuid,
    status: StatementStatus,
    author_id: Uuid,
    closed_at: Option<DateTime<Utc>>,
}

/// The statement-visibility gate (the documented decision): the discussion
/// is visible exactly where the statement is visible. Published → everyone
/// (`caller` may be None — anonymous readers); closed → the OWNER only (a
/// non-owner — anonymous included — gets the same 404 as a missing
/// statement, the Phase 18 existence-hiding rule); draft/missing → 404.
async fn load_visible_statement(
    state: &AppState,
    slug: &str,
    caller: Option<&AuthUser>,
) -> Result<DiscussionStatement, ApiError> {
    let row = sqlx::query_as::<_, DiscussionStatement>(
        "SELECT id, status, author_id, closed_at FROM statements WHERE slug = $1",
    )
    .bind(slug)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;

    if row.status != StatementStatus::Published {
        return Err(ApiError::NotFound("statement not found".to_string()));
    }
    if row.closed_at.is_some() {
        let is_owner = caller.is_some_and(|c| c.id() == row.author_id);
        if !is_owner {
            return Err(ApiError::NotFound("statement not found".to_string()));
        }
    }
    Ok(row)
}

/// The comment SELECT shared by the list/post/delete paths — the body is
/// RETRACTED (NULL) once soft-deleted (the Phase 24 pattern: a deleted
/// comment's text must not stay readable).
const COMMENT_SELECT: &str = "
    SELECT dc.id, dc.statement_id, dc.parent_id, dc.user_id AS author_id,
           u.handle AS author_handle,
           CASE WHEN dc.deleted_at IS NULL THEN dc.body ELSE NULL END AS body,
           dc.created_at, dc.deleted_at, du.handle AS deleted_by_handle
    FROM discussion_comments dc
    JOIN users u ON u.id = dc.user_id
    LEFT JOIN users du ON du.id = dc.deleted_by
";

#[derive(sqlx::FromRow)]
struct CommentRow {
    id: Uuid,
    statement_id: Uuid,
    parent_id: Option<Uuid>,
    author_id: Uuid,
    author_handle: String,
    /// NULL when soft-deleted — the API retracts the content with the
    /// deletion (the row stays for the audit trail).
    body: Option<String>,
    created_at: DateTime<Utc>,
    deleted_at: Option<DateTime<Utc>>,
    deleted_by_handle: Option<String>,
}

fn comment_dto(row: &CommentRow) -> DiscussionComment {
    DiscussionComment {
        id: row.id,
        statement_id: row.statement_id,
        parent_id: row.parent_id,
        author_id: row.author_id,
        author_handle: row.author_handle.clone(),
        body: row.body.clone(),
        created_at: row.created_at,
        deleted_at: row.deleted_at,
        deleted_by_handle: row.deleted_by_handle.clone(),
    }
}

async fn load_comment(state: &AppState, comment_id: Uuid) -> Result<CommentRow, ApiError> {
    sqlx::query_as::<_, CommentRow>(&format!("{COMMENT_SELECT} WHERE dc.id = $1"))
        .bind(comment_id)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)
}

// ---------------------------------------------------------------- list (public read)

/// The pagination query for the thread list (page/per_page only — the
/// repo's per-handler query-struct pattern).
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscussionListQuery {
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub per_page: Option<i64>,
}

/// GET /api/statements/{slug}/comments — the thread, paginated over
/// TOP-LEVEL comments (chronological — page 1 is the start of the
/// conversation); each item carries ALL of its replies (two-level; a reply
/// never carries replies of its own). PUBLIC — anonymous callers included
/// (the documented "visible where the statement is visible" rule: published
/// → everyone; closed → owner only; draft → 404). Soft-deleted comments
/// render as "[deleted]" placeholders (body = null — the retraction); they
/// are NOT filtered out (the thread's shape stays intact — replies under a
/// deleted top-level comment remain).
pub async fn list_discussion_comments(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Query(query): Query<DiscussionListQuery>,
) -> Result<Json<Page<DiscussionThreadItem>>, ApiError> {
    // Best-effort auth — the closed-statement owner-check (anonymous → None
    // → closed answers 404, the Phase 18 rule).
    let caller = AuthUser::optional_from_headers(&state, &headers).await;
    let stmt = load_visible_statement(&state, &slug, caller.as_ref()).await?;

    let pagination = Pagination::new(query.page, query.per_page)?;

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM discussion_comments WHERE statement_id = $1 AND parent_id IS NULL",
    )
    .bind(stmt.id)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    // The page of top-level comments (chronological — the conversation
    // order; the id tiebreak keeps the order deterministic within a second).
    let tops = sqlx::query_as::<_, CommentRow>(&format!(
        "{COMMENT_SELECT} WHERE dc.statement_id = $1 AND dc.parent_id IS NULL \
         ORDER BY dc.created_at ASC, dc.id ASC LIMIT $2 OFFSET $3"
    ))
    .bind(stmt.id)
    .bind(pagination.limit())
    .bind(pagination.offset())
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    // The replies of the page's top-level comments (one query — grouped in
    // Rust). Replies are chronological too.
    let top_ids: Vec<Uuid> = tops.iter().map(|t| t.id).collect();
    let replies: Vec<CommentRow> = if top_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as::<_, CommentRow>(&format!(
            "{COMMENT_SELECT} WHERE dc.parent_id = ANY($1) \
             ORDER BY dc.created_at ASC, dc.id ASC"
        ))
        .bind(&top_ids)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?
    };

    let mut replies_by_parent: std::collections::HashMap<Uuid, Vec<DiscussionComment>> =
        std::collections::HashMap::new();
    for reply in &replies {
        if let Some(parent_id) = reply.parent_id {
            replies_by_parent
                .entry(parent_id)
                .or_default()
                .push(comment_dto(reply));
        }
    }

    let items = tops
        .iter()
        .map(|top| DiscussionThreadItem {
            replies: replies_by_parent.remove(&top.id).unwrap_or_default(),
            comment: comment_dto(top),
        })
        .collect();

    Ok(Json(Page {
        items,
        page: pagination.page,
        per_page: pagination.per_page,
        total,
    }))
}

// ---------------------------------------------------------------- post (auth)

/// POST /api/statements/{slug}/comments — post a comment (auth). Body:
/// markdown text, non-empty after trim, capped at `MAX_DISCUSSION_COMMENT_LEN`
/// (the Phase 13 sanitized renderer is the XSS boundary — the API stores text
/// verbatim). `parent_id` (optional) makes it a REPLY: the parent must exist,
/// belong to the SAME statement, and be TOP-LEVEL — the two-level rule
/// (a reply cannot have replies → 400; missing/cross-statement parent → 404,
/// existence is not leaked). Replies to a SOFT-DELETED comment are allowed
/// (the "[deleted]" placeholder keeps the thread's shape — documented).
///
/// ORDER (documented): visibility (404) → closed (409) → body (400) → parent
/// (400/404) → rate limits (429) → insert. Validation runs BEFORE the budget
/// (the Phase 24 ordering — a 400/404 costs nothing); the cooldown is
/// enforced before the daily cap (see `rate_limit::enforce_discussion_comment`).
pub async fn post_discussion_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Json(payload): Json<DiscussionCommentRequest>,
) -> Result<(StatusCode, Json<DiscussionComment>), ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let stmt = load_visible_statement(&state, &slug, Some(&caller)).await?;

    // A closed statement takes no new content (the submission stance — the
    // owner sees the thread read-only; 409 names the blocker, the Phase 18
    // close-statement precedent).
    if stmt.closed_at.is_some() {
        return Err(ApiError::Conflict(
            "statement is closed — no new comments can be posted".to_string(),
        ));
    }

    let body = payload.body.trim();
    if body.is_empty() {
        return Err(ApiError::BadRequest(
            "a comment body is required".to_string(),
        ));
    }
    if body.chars().count() > MAX_DISCUSSION_COMMENT_LEN {
        return Err(ApiError::BadRequest(format!(
            "comment body exceeds {MAX_DISCUSSION_COMMENT_LEN} characters"
        )));
    }

    // The two-level threading rule — validated BEFORE the rate limits (a
    // 400/404 costs nothing).
    let parent_id = match payload.parent_id {
        None => None,
        Some(pid) => {
            let parent: Option<(Uuid, Option<Uuid>)> = sqlx::query_as(
                "SELECT statement_id, parent_id FROM discussion_comments WHERE id = $1",
            )
            .bind(pid)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
            let (parent_statement, parent_parent) =
                parent.ok_or_else(|| ApiError::NotFound("parent comment not found".to_string()))?;
            if parent_statement != stmt.id {
                // Existence is not leaked across statements (the same
                // shape as a missing parent).
                return Err(ApiError::NotFound("parent comment not found".to_string()));
            }
            if parent_parent.is_some() {
                // The two-level rule: a reply's parent must be top-level.
                return Err(ApiError::BadRequest(
                    "a reply cannot have replies — discussions are two levels deep".to_string(),
                ));
            }
            Some(pid)
        }
    };

    // Cooldown + daily cap (Phase 27 keys on the Phase 10 limiter) — after
    // every validation, before the row is created.
    rate_limit::enforce_discussion_comment(&state, caller.id()).await?;

    let body = body.to_string();
    let comment_id: Uuid = sqlx::query_scalar(
        "INSERT INTO discussion_comments (statement_id, user_id, parent_id, body) \
         VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(stmt.id)
    .bind(caller.id())
    .bind(parent_id)
    .bind(&body)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let comment = load_comment(&state, comment_id).await?;
    Ok((StatusCode::CREATED, Json(comment_dto(&comment))))
}

// ---------------------------------------------------------------- delete (soft)

/// DELETE /api/statements/{slug}/comments/{id} — SOFT delete.
///
/// Rule (documented): the comment's AUTHOR, or a MODERATOR/ADMIN — the
/// public discussion surface gets the Phase 18 moderation role pair (NOT
/// curators; the curation thread's reviewer-scope deletion does not apply
/// here). The row is kept (`deleted_at`/`deleted_by` set); the API serves it
/// with `body = null` from then on (deletion retracts the content); the UI
/// renders "[deleted]". Out-of-scope callers (statement not visible to them)
/// and already-deleted comments answer the same 404 (existence not leaked);
/// an IN-scope caller without the right (a stranger to the comment) gets a
/// clear 403 — the comment is visible in their thread. Not rate-limited: a
/// delete is not content creation (the Phase 24 stance).
pub async fn delete_discussion_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((slug, comment_id)): Path<(String, Uuid)>,
) -> Result<Json<DiscussionComment>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    // The visibility gate first (a closed statement's discussion is
    // owner-only — a non-owner, moderator included, gets the 404; the
    // moderator path for closed statements is the report queue, which is
    // role-gated only — documented).
    let stmt = load_visible_statement(&state, &slug, Some(&caller)).await?;

    let existing: Option<(Uuid, Uuid, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT statement_id, user_id, deleted_at FROM discussion_comments WHERE id = $1",
    )
    .bind(comment_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let (comment_statement, author_id, deleted_at) =
        existing.ok_or_else(|| ApiError::NotFound("comment not found".to_string()))?;
    if comment_statement != stmt.id {
        // A mismatch is a 404, never a cross-statement leak.
        return Err(ApiError::NotFound("comment not found".to_string()));
    }
    if deleted_at.is_some() {
        // Already soft-deleted — invisible from here on.
        return Err(ApiError::NotFound("comment not found".to_string()));
    }

    let is_moderator = matches!(caller.0.role, Role::Moderator | Role::Admin);
    let is_own_comment = author_id == caller.id();
    if !is_moderator && !is_own_comment {
        // The caller reached here WITHIN the statement's visibility (the
        // gate above) — i.e. they can see the thread — but are neither the
        // comment's author nor a moderator/admin. A clear 403 (not an
        // existence-hiding 404): the comment is visible in their thread.
        return Err(ApiError::Forbidden(
            "only the comment's author or a moderator/admin can delete it".to_string(),
        ));
    }

    sqlx::query("UPDATE discussion_comments SET deleted_at = now(), deleted_by = $2 WHERE id = $1")
        .bind(comment_id)
        .bind(caller.id())
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    let comment = load_comment(&state, comment_id).await?;
    Ok(Json(comment_dto(&comment)))
}

// ---------------------------------------------------------------- report

/// POST /api/statements/{slug}/comments/{id}/report — report/flag a comment
/// (auth). The reason is required (non-empty after trim, capped at
/// `MAX_COMMENT_REPORT_REASON_LEN` — 400 otherwise). Rules (documented):
/// the reporter cannot report their OWN comment (400); a comment that was
/// already soft-deleted has nothing to report (400 — the content is
/// retracted); ONE report per user per comment (the UNIQUE constraint — a
/// duplicate, including a lost insert race, is a clear 409, never a 500).
/// NOT rate-limited beyond the UNIQUE constraint (the documented stance —
/// see the module docs).
pub async fn report_discussion_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((slug, comment_id)): Path<(String, Uuid)>,
    Json(payload): Json<CommentReportRequest>,
) -> Result<(StatusCode, Json<CommentReport>), ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let stmt = load_visible_statement(&state, &slug, Some(&caller)).await?;

    let reason = payload.reason.trim();
    if reason.is_empty() {
        return Err(ApiError::BadRequest(
            "a report reason is required".to_string(),
        ));
    }
    if reason.chars().count() > MAX_COMMENT_REPORT_REASON_LEN {
        return Err(ApiError::BadRequest(format!(
            "report reason exceeds {MAX_COMMENT_REPORT_REASON_LEN} characters"
        )));
    }

    let comment: Option<(Uuid, Uuid, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT statement_id, user_id, deleted_at FROM discussion_comments WHERE id = $1",
    )
    .bind(comment_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let (comment_statement, author_id, deleted_at) =
        comment.ok_or_else(|| ApiError::NotFound("comment not found".to_string()))?;

    // The comment must belong to the statement in the path (a mismatch is a
    // 404, never a cross-statement leak).
    if comment_statement != stmt.id {
        return Err(ApiError::NotFound("comment not found".to_string()));
    }

    if author_id == caller.id() {
        return Err(ApiError::BadRequest(
            "you cannot report your own comment".to_string(),
        ));
    }
    if deleted_at.is_some() {
        return Err(ApiError::BadRequest(
            "this comment has already been deleted — there is nothing to report".to_string(),
        ));
    }

    let reason = reason.to_string();
    let report_id = match sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO comment_reports (comment_id, reporter_id, reason) \
         VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(comment_id)
    .bind(caller.id())
    .bind(&reason)
    .fetch_one(&state.pool)
    .await
    {
        Ok(id) => id,
        Err(e) => {
            // Race with a concurrent report of the same (comment, reporter):
            // the UNIQUE constraint is the invariant — a clear 409, never a
            // 500 (the Phase 26 favourites stance).
            if let sqlx::Error::Database(db) = &e {
                if db.code().as_deref() == Some("23505") {
                    return Err(ApiError::Conflict(
                        "you have already reported this comment".to_string(),
                    ));
                }
            }
            return Err(ApiError::internal(e));
        }
    };

    let report = load_report(&state, report_id).await?;
    Ok((StatusCode::CREATED, Json(report)))
}

// ---------------------------------------------------------------- admin queue

/// The queue query: the report + the reported comment's author/body + the
/// statement + the reporter + the resolver. The comment body is RETRACTED
/// (NULL) when the comment was soft-deleted (the same retraction as the
/// thread — a deleted comment's text never stays readable, queue included).
const REPORT_SELECT: &str = "
    SELECT cr.id, cr.comment_id,
           ca.id AS comment_author_id, ca.handle AS comment_author_handle,
           CASE WHEN dc.deleted_at IS NULL THEN dc.body ELSE NULL END AS comment_body,
           dc.created_at AS comment_created_at,
           s.id AS statement_id, s.slug AS statement_slug, s.title AS statement_title,
           rep.id AS reporter_id, rep.handle AS reporter_handle,
           cr.reason, cr.status,
           cr.resolved_by, ru.handle AS resolved_by_handle, cr.resolved_at, cr.created_at
    FROM comment_reports cr
    JOIN discussion_comments dc ON dc.id = cr.comment_id
    JOIN users ca ON ca.id = dc.user_id
    JOIN statements s ON s.id = dc.statement_id
    JOIN users rep ON rep.id = cr.reporter_id
    LEFT JOIN users ru ON ru.id = cr.resolved_by
";

#[derive(sqlx::FromRow)]
struct ReportRow {
    id: Uuid,
    comment_id: Uuid,
    comment_author_id: Uuid,
    comment_author_handle: String,
    comment_body: Option<String>,
    comment_created_at: DateTime<Utc>,
    statement_id: Uuid,
    statement_slug: String,
    statement_title: String,
    reporter_id: Uuid,
    reporter_handle: String,
    reason: String,
    status: CommentReportStatus,
    resolved_by: Option<Uuid>,
    resolved_by_handle: Option<String>,
    resolved_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

fn report_dto(row: &ReportRow) -> CommentReport {
    CommentReport {
        id: row.id,
        comment_id: row.comment_id,
        comment_author_id: row.comment_author_id,
        comment_author_handle: row.comment_author_handle.clone(),
        comment_body: row.comment_body.clone(),
        comment_created_at: row.comment_created_at,
        statement_id: row.statement_id,
        statement_slug: row.statement_slug.clone(),
        statement_title: row.statement_title.clone(),
        reporter_id: row.reporter_id,
        reporter_handle: row.reporter_handle.clone(),
        reason: row.reason.clone(),
        status: row.status,
        resolved_by: row.resolved_by,
        resolved_by_handle: row.resolved_by_handle.clone(),
        resolved_at: row.resolved_at,
        created_at: row.created_at,
    }
}

async fn load_report(state: &AppState, report_id: Uuid) -> Result<CommentReport, ApiError> {
    sqlx::query_as::<_, ReportRow>(&format!("{REPORT_SELECT} WHERE cr.id = $1"))
        .bind(report_id)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)
        .map(|row| report_dto(&row))
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommentReportListQuery {
    /// `pending` (default), `resolved`, `dismissed`, or `all`.
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub per_page: Option<i64>,
}

/// Parse the ?status= filter — `pending` (default), `resolved`, `dismissed`,
/// or `all` (no filter); invalid values 400 naming the vocabulary (the
/// browse/curation filter pattern).
fn parse_report_status_filter(raw: Option<&str>) -> Result<Option<CommentReportStatus>, ApiError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Some(CommentReportStatus::Pending));
    };
    if raw.eq_ignore_ascii_case("all") {
        return Ok(None);
    }
    match raw.to_ascii_lowercase().as_str() {
        "pending" => Ok(Some(CommentReportStatus::Pending)),
        "resolved" => Ok(Some(CommentReportStatus::Resolved)),
        "dismissed" => Ok(Some(CommentReportStatus::Dismissed)),
        _ => Err(ApiError::BadRequest(format!(
            "invalid status filter: {raw} (expected pending|resolved|dismissed|all)"
        ))),
    }
}

/// GET /api/admin/comment-reports — the moderator/admin report queue
/// (Phase 18 admin-surface pattern: role-gated, 403 for everyone else).
/// Paginated; `?status=` pending (default) | resolved | dismissed | all;
/// OLDEST FIRST — a FIFO queue so reports are not starved (the documented
/// ordering decision; the admin statements/audit lists are newest-first, a
/// moderation queue is not an inbox).
pub async fn list_comment_reports(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CommentReportListQuery>,
) -> Result<Json<Page<CommentReport>>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    caller.require_role(&[Role::Admin, Role::Moderator])?;

    let pagination = Pagination::new(query.page, query.per_page)?;
    let filter = parse_report_status_filter(query.status.as_deref())?;

    let (rows, total) = match filter {
        Some(status) => {
            let rows = sqlx::query_as::<_, ReportRow>(&format!(
                "{REPORT_SELECT} WHERE cr.status = $1 ORDER BY cr.created_at ASC, cr.id ASC \
                 LIMIT $2 OFFSET $3"
            ))
            .bind(status)
            .bind(pagination.limit())
            .bind(pagination.offset())
            .fetch_all(&state.pool)
            .await
            .map_err(ApiError::internal)?;

            let total = sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM comment_reports WHERE status = $1",
            )
            .bind(status)
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?;

            (rows, total)
        }
        None => {
            let rows = sqlx::query_as::<_, ReportRow>(&format!(
                "{REPORT_SELECT} ORDER BY cr.created_at ASC, cr.id ASC LIMIT $1 OFFSET $2"
            ))
            .bind(pagination.limit())
            .bind(pagination.offset())
            .fetch_all(&state.pool)
            .await
            .map_err(ApiError::internal)?;

            let total = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM comment_reports")
                .fetch_one(&state.pool)
                .await
                .map_err(ApiError::internal)?;

            (rows, total)
        }
    };

    Ok(Json(Page {
        items: rows.iter().map(report_dto).collect(),
        page: pagination.page,
        per_page: pagination.per_page,
        total,
    }))
}

/// POST /api/admin/comment-reports/{id}/resolve — act on a pending report
/// (moderator/admin; the Phase 18 admin-surface pattern). The `action`
/// selects the semantics (documented):
///
///   * `resolve` — the report is UPHELD: the reported comment is SOFT-
///     DELETED (deleted_by = the acting moderator/admin; a no-op when the
///     comment was already deleted — e.g. by its author) AND the report is
///     marked `resolved`;
///   * `dismiss` — the report is REJECTED: the comment stays and the report
///     is marked `dismissed`.
///
/// Both set `resolved_by`/`resolved_at` and record an audit event
/// (`comment_report_resolved` / `comment_report_dismissed` — the Phase 10/18
/// pattern). The report flip and the comment soft-delete commit in ONE
/// transaction (the Phase 25 atomicity stance); the audit is best-effort
/// after the commit. Pending-only: an already-actioned report is a 409 (the
/// guarded UPDATE is the race backstop). The replies of a resolved (deleted)
/// top-level comment are NOT cascade-deleted — they are separate content the
/// moderator can action individually (documented).
pub async fn resolve_comment_report(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(payload): Json<CommentReportActionRequest>,
) -> Result<Json<CommentReport>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    caller.require_role(&[Role::Admin, Role::Moderator])?;

    let action = match payload.action.trim().to_ascii_lowercase().as_str() {
        "resolve" => CommentReportStatus::Resolved,
        "dismiss" => CommentReportStatus::Dismissed,
        _ => {
            return Err(ApiError::BadRequest(
                "action must be 'resolve' or 'dismiss'".to_string(),
            ))
        }
    };

    let report: Option<(Uuid, Uuid, CommentReportStatus)> = sqlx::query_as(
        "SELECT cr.comment_id, dc.statement_id, cr.status \
         FROM comment_reports cr \
         JOIN discussion_comments dc ON dc.id = cr.comment_id \
         WHERE cr.id = $1",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let (comment_id, statement_id, status) =
        report.ok_or_else(|| ApiError::NotFound("comment report not found".to_string()))?;

    if status != CommentReportStatus::Pending {
        return Err(ApiError::Conflict(
            "this report has already been actioned".to_string(),
        ));
    }

    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;

    // The guarded flip — the race backstop for the pending-only check above
    // (two moderators acting on the same report: one wins, the other 409s).
    let updated = sqlx::query(
        "UPDATE comment_reports SET status = $2, resolved_by = $3, resolved_at = now() \
         WHERE id = $1 AND status = 'pending'",
    )
    .bind(id)
    .bind(action)
    .bind(caller.id())
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    if updated.rows_affected() == 0 {
        tx.rollback().await.map_err(ApiError::internal)?;
        return Err(ApiError::Conflict(
            "this report has already been actioned".to_string(),
        ));
    }

    if action == CommentReportStatus::Resolved {
        // Upheld → soft-delete the comment (the retraction pattern). The
        // `deleted_at IS NULL` guard makes it a no-op when the comment was
        // already deleted (e.g. by its author after the report).
        sqlx::query(
            "UPDATE discussion_comments SET deleted_at = now(), deleted_by = $2 \
             WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(comment_id)
        .bind(caller.id())
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    }

    tx.commit().await.map_err(ApiError::internal)?;

    audit::record(
        &state.pool,
        Some(caller.id()),
        if action == CommentReportStatus::Resolved {
            audit::ACTION_COMMENT_REPORT_RESOLVED
        } else {
            audit::ACTION_COMMENT_REPORT_DISMISSED
        },
        Some("comment_report"),
        Some(id),
        serde_json::json!({ "comment_id": comment_id, "statement_id": statement_id }),
    )
    .await;

    tracing::info!(
        moderator_id = %caller.id(),
        report_id = %id,
        comment_id = %comment_id,
        action = action.as_str(),
        "comment report actioned"
    );

    Ok(Json(load_report(&state, id).await?))
}
