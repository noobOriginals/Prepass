//! Revision history handlers (Phase 19).
//!
//! Two endpoints, both under the author namespace and BOTH author/curator
//! gated — the snapshots contain hidden-subtask inputs/expected outputs, so
//! they carry the same exposure class as the curation review payload and are
//! NEVER served through any public endpoint:
//!
//!   * `GET /api/author/statements/{slug}/revisions` — the revision list
//!     (newest first; revision counts are small, so a plain array — no
//!     pagination) with the server-computed change headline per revision.
//!   * `GET /api/author/statements/{slug}/revisions/{n}` — the full snapshot
//!     plus the change summary vs the previous revision, or vs an arbitrary
//!     earlier revision with `?from={m}` (the curation review page uses this
//!     for the "changed since last review" diff).
//!
//! Authorization (existence-hiding convention — everyone unauthorized gets
//! the same 404 as a missing statement):
//!   * the statement's OWNER; or
//!   * a curator/admin AND the statement has at least one curation request
//!     (the reviewer's scope — a statement nobody ever submitted for review
//!     is not in any reviewer's scope, even for admins; hidden data stays
//!     behind the curation exposure class). Moderators are deliberately NOT
//!     included.

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::models::{RevisionDetail, RevisionListItem, Role};
use crate::revisions::{self, RevisionRow};
use crate::state::AppState;

// ---------------------------------------------------------------- row types

#[derive(sqlx::FromRow)]
struct StatementAccess {
    id: Uuid,
    author_id: Uuid,
}

// ---------------------------------------------------------------- authz

/// Load the statement by slug and decide whether the caller may see its
/// revisions. Returns the statement id or a 404 (existence is not leaked —
/// the same 404 shape as every other author endpoint).
async fn load_revisions_access(
    state: &AppState,
    caller: &AuthUser,
    slug: &str,
) -> Result<Uuid, ApiError> {
    let row = sqlx::query_as::<_, StatementAccess>(
        "SELECT id, author_id FROM statements WHERE slug = $1",
    )
    .bind(slug)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;

    if row.author_id == caller.id() {
        return Ok(row.id);
    }

    // Reviewer scope: curators/admins see the revisions of statements that
    // carry a curation request. Moderators are deliberately NOT included —
    // the exposure class here is hidden-subtask data (author/curator gated,
    // same as the curation review payload).
    let is_reviewer = matches!(caller.0.role, Role::Curator | Role::Admin);
    if is_reviewer {
        let has_request: Option<(Uuid,)> = sqlx::query_as(
            "SELECT cr.id FROM curation_requests cr WHERE cr.statement_id = $1 LIMIT 1",
        )
        .bind(row.id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
        if has_request.is_some() {
            return Ok(row.id);
        }
    }

    Err(ApiError::NotFound("statement not found".to_string()))
}

// ---------------------------------------------------------------- queries

const REVISION_SELECT: &str = "
    SELECT sr.revision_no, sr.author_id, u.handle AS author_handle, sr.created_at, sr.snapshot
    FROM statement_revisions sr
    JOIN users u ON u.id = sr.author_id
";

async fn load_revision(
    state: &AppState,
    statement_id: Uuid,
    revision_no: i32,
) -> Result<Option<RevisionRow>, ApiError> {
    sqlx::query_as::<_, RevisionRow>(&format!(
        "{REVISION_SELECT} WHERE sr.statement_id = $1 AND sr.revision_no = $2"
    ))
    .bind(statement_id)
    .bind(revision_no)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)
}

// ---------------------------------------------------------------- handlers

/// GET /api/author/statements/{slug}/revisions — the revision list, newest
/// first. Each row carries the server-computed change headline vs the
/// previous revision (`null` for revision 1 — the creation baseline has no
/// predecessor).
pub async fn list_revisions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<Vec<RevisionListItem>>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let statement_id = load_revisions_access(&state, &caller, &slug).await?;

    // Oldest → newest so consecutive pairs can be diffed in one pass.
    let rows = sqlx::query_as::<_, RevisionRow>(&format!(
        "{REVISION_SELECT} WHERE sr.statement_id = $1 ORDER BY sr.revision_no ASC"
    ))
    .bind(statement_id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let mut items: Vec<RevisionListItem> = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        let headline = if i == 0 {
            None
        } else {
            let summary = revisions::change_summary(&rows[i - 1].snapshot.0, &row.snapshot.0);
            // A NO-OP save (identical content) still records a revision —
            // the computed headline is empty then, and an empty string
            // would render as a blank row. Emit the same explicit label
            // RevisionDiffView uses for the empty-summary case. `null`
            // stays reserved for revision 1 (the UI renders it as
            // "Initial version").
            Some(if summary.headline.is_empty() {
                "No content changes".to_string()
            } else {
                summary.headline
            })
        };
        items.push(RevisionListItem {
            revision_no: row.revision_no,
            author_id: row.author_id,
            author_handle: row.author_handle.clone(),
            created_at: row.created_at,
            change_headline: headline,
        });
    }
    // Newest first for the UI.
    items.reverse();

    Ok(Json(items))
}

#[derive(Debug, Deserialize)]
pub struct RevisionQuery {
    /// Compute the change summary against this earlier revision instead of
    /// the immediately previous one (the curation review page's "what moved
    /// since the reviewed version" diff). Must reference an existing
    /// revision of the same statement smaller than the requested one.
    #[serde(default)]
    pub from: Option<i32>,
}

/// GET /api/author/statements/{slug}/revisions/{n} — the snapshot + the
/// change summary. Default comparison base: the previous revision (n-1);
/// `?from={m}` compares against any earlier revision instead.
pub async fn get_revision(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((slug, revision_no)): Path<(String, i32)>,
    Query(query): Query<RevisionQuery>,
) -> Result<Json<RevisionDetail>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let statement_id = load_revisions_access(&state, &caller, &slug).await?;

    if revision_no < 1 {
        return Err(ApiError::NotFound("statement not found".to_string()));
    }

    let row = load_revision(&state, statement_id, revision_no)
        .await?
        .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;

    // The comparison base: `?from=` when given (validated), else the
    // immediately previous revision. Revision 1 has no base → no summary.
    let base: Option<RevisionRow> = match query.from {
        Some(from) => {
            if from >= revision_no {
                return Err(ApiError::BadRequest(
                    "from must reference an earlier revision of this statement".to_string(),
                ));
            }
            Some(
                load_revision(&state, statement_id, from)
                    .await?
                    .ok_or_else(|| {
                        ApiError::BadRequest(
                            "from must reference an earlier revision of this statement".to_string(),
                        )
                    })?,
            )
        }
        None if revision_no > 1 => load_revision(&state, statement_id, revision_no - 1).await?,
        None => None,
    };

    let (compared_against, change_summary) = match base {
        Some(base) => {
            let summary = revisions::change_summary(&base.snapshot.0, &row.snapshot.0);
            (Some(base.revision_no), Some(summary))
        }
        None => (None, None),
    };

    Ok(Json(RevisionDetail {
        revision_no: row.revision_no,
        author_id: row.author_id,
        author_handle: row.author_handle,
        created_at: row.created_at,
        previous_revision_no: (revision_no > 1).then_some(revision_no - 1),
        snapshot: row.snapshot.0,
        change_summary,
        compared_against,
    }))
}
