//! Favourites (Phase 26 — roadmap 4: problem organisation).
//!
//! A favourite is a (user, statement) pair — the heart on statement pages
//! and the `?favourited=true` browse filter. Endpoints:
//!
//!   * `POST /api/statements/{slug}/favourite` — the TOGGLE (auth
//!     required). Idempotent by construction: favourite if absent,
//!     unfavourite if present; returns the NEW state. The statement must
//!     exist and be PUBLISHED (the public-detail rule — drafts 404); a
//!     CLOSED statement additionally 404s for NON-OWNERS (the Phase 18
//!     existence-hiding rule — closed keeps `status = 'published'`, so the
//!     published-only check alone would be an existence oracle; the owner
//!     can still toggle from the owner-only detail, and the favourites
//!     list filters closed statements out anyway).
//!   * `GET /api/me/favourites` — the caller's favourites as PUBLIC
//!     statement DTOs + the favourite state (`favourited_at`), newest
//!     first, paginated. Only published + OPEN statements surface (the
//!     browse/profile visibility rule — a taken-down or unpublished
//!     statement must not resurrect on a personal surface).
//!
//! The per-statement STATE endpoint is deliberately NOT a separate route:
//! `GET /api/statements/{slug}` carries `is_favourited` for authenticated
//! callers (the documented fold-in — one less round-trip; see
//! handlers/statements.rs).
//!
//! Hidden-subtask rule: only the public [`StatementSummary`] shape ever
//! surfaces here — favourites reference statements, they never extend them.

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::handlers::statements::{summary_dto, SummaryRow, SUMMARY_COLUMNS};
use crate::models::FavouriteStatement;
use crate::pagination::{Page, Pagination};
use crate::state::AppState;

// ---------------------------------------------------------------- row types

/// The favourites-list row: the public summary columns (shared with browse
/// via `SUMMARY_COLUMNS` — the surfaces must never drift) + `favourited_at`.
#[derive(sqlx::FromRow)]
struct FavouriteRow {
    #[sqlx(flatten)]
    summary: SummaryRow,
    favourited_at: DateTime<Utc>,
}

/// The pagination query for the favourites list (page/per_page only — the
/// list has no other filters; the repo's per-handler query-struct pattern).
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaginationQuery {
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub per_page: Option<i64>,
}

// ---------------------------------------------------------------- queries

/// The favourites-list SELECT: the summary columns with the favourites
/// join bolted on + `favourited_at`. Visibility: published + open only
/// (the documented scope decision above); newest-first. Built with
/// `format!` because the shared column list is a runtime-const (the
/// browse/collection surfaces append to it the same way).
fn favourite_select() -> String {
    format!(
        "{SUMMARY_COLUMNS}, f.created_at AS favourited_at
    FROM favorites f
    JOIN statements s ON s.id = f.statement_id
    JOIN users u ON u.id = s.author_id
    WHERE f.user_id = $1 AND s.status = 'published' AND s.closed_at IS NULL"
    )
}

// ---------------------------------------------------------------- handlers

/// POST /api/statements/{slug}/favourite — toggle the caller's favourite
/// (auth required). Returns the NEW state; the same call twice lands back
/// where it started. The EXISTS pre-check + ON CONFLICT DO NOTHING make
/// every concurrent interleaving land on a documented answer (a lost
/// insert race means "already favourited" → `true`, which is the state the
/// winner created — the unique constraint is the invariant, never a 500).
///
/// Phase-26 review fix (the existence oracle): a CLOSED statement keeps
/// `status = 'published'`, so the published-only lookup below would let any
/// authenticated user probe closed-statement existence (200 vs 404) — while
/// the detail endpoint deliberately hides closed existence from non-owners
/// (Phase 18). The toggle now applies the SAME rule: closed + non-owner →
/// 404 (the owner path and every open statement are unaffected; the
/// reviewer's owner-toggle pin stays green).
pub async fn toggle_favourite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<crate::models::FavouriteToggleResponse>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;

    // The statement must exist and be published — the public-detail rule
    // (a draft is "not found" publicly; the heart only ever appears on a
    // published statement page anyway). `author_id`/`closed_at` ride along
    // for the closed-existence check below.
    let row: Option<(Uuid, Uuid, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT id, author_id, closed_at FROM statements WHERE slug = $1 AND status = 'published'",
    )
    .bind(&slug)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let Some((statement_id, author_id, closed_at)) = row else {
        return Err(ApiError::NotFound("statement not found".to_string()));
    };

    // Closed + non-owner → the Phase 18 existence-hiding 404 (the SAME
    // shape as a missing statement — no oracle). The endpoint requires
    // auth, so the caller is always known here (no best-effort needed).
    if closed_at.is_some() && author_id != caller.id() {
        return Err(ApiError::NotFound("statement not found".to_string()));
    }

    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM favorites WHERE user_id = $1 AND statement_id = $2)",
    )
    .bind(caller.id())
    .bind(statement_id)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    if exists {
        sqlx::query("DELETE FROM favorites WHERE user_id = $1 AND statement_id = $2")
            .bind(caller.id())
            .bind(statement_id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;
        return Ok(Json(crate::models::FavouriteToggleResponse {
            is_favourited: false,
        }));
    }

    sqlx::query(
        "INSERT INTO favorites (user_id, statement_id) VALUES ($1, $2) \
         ON CONFLICT (user_id, statement_id) DO NOTHING",
    )
    .bind(caller.id())
    .bind(statement_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    Ok(Json(crate::models::FavouriteToggleResponse {
        is_favourited: true,
    }))
}

/// GET /api/me/favourites — the caller's favourites (auth required):
/// PUBLIC statement DTOs + the favourite state, newest-first, paginated.
/// Published + open statements only (the documented scope decision).
pub async fn list_my_favourites(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<PaginationQuery>,
) -> Result<Json<Page<FavouriteStatement>>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let pagination = Pagination::new(query.page, query.per_page)?;

    let items = sqlx::query_as::<_, FavouriteRow>(&format!(
        "{} ORDER BY f.created_at DESC, f.id DESC LIMIT $2 OFFSET $3",
        favourite_select()
    ))
    .bind(caller.id())
    .bind(pagination.limit())
    .bind(pagination.offset())
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM favorites f \
         JOIN statements s ON s.id = f.statement_id \
         WHERE f.user_id = $1 AND s.status = 'published' AND s.closed_at IS NULL",
    )
    .bind(caller.id())
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    Ok(Json(Page {
        items: items
            .into_iter()
            .map(|row| FavouriteStatement {
                statement: summary_dto(&row.summary),
                // Every row IS a favourite — the constant rides the
                // contract so a UI heart binds uniformly (documented).
                is_favourited: true,
                favourited_at: row.favourited_at,
            })
            .collect(),
        page: pagination.page,
        per_page: pagination.per_page,
        total,
    }))
}
