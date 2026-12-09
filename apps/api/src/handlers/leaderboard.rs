//! Leaderboards (Phase 29 — roadmap 5: competitive rankings).
//!
//! Two PUBLIC boards (the spec: "public by default"):
//!
//!   * `GET /api/statements/{slug}/leaderboard` — the per-statement board:
//!     top N by BEST score (`best_score` DESC), tie-break EARLIEST-
//!     ACHIEVED (`best_achieved_at` ASC), then handle ASC (full
//!     determinism), + the caller's "your rank" row.
//!   * `GET /api/leaderboards` — the GLOBAL board: the SUM of the user's
//!     per-statement bests (the formula is documented below), top N by the
//!     sum, tie-break EARLIEST best_achieved_at, then handle ASC.
//!
//! ## The global formula (the spec's "formula documented")
//!
//!   * COUNTED STATEMENTS: every statement with `status = 'published' AND
//!     closed_at IS NULL` — the exact browse/profile visibility rule (the
//!     Phase 25 profile contribution-history rule). A statement's scores
//!     STOP counting the moment it is unpublished or closed (taken down):
//!     takedown must not resurrect a user's global standing.
//!   * PER USER: `total = SUM(best_score)` over the user's scores rows on
//!     counted statements; `statements_scored = COUNT(*)` of those rows;
//!     `first_best = MIN(best_achieved_at)` (the tie-break key).
//!   * DECISION — attempted-only: the sum spans the statements the user
//!     HAS a score on, NOT every published+open statement. A user is never
//!     penalized for statements they never attempted (every user would
//!     share the same "missing" baseline, so the ranking is identical —
//!     but the DTO's `total` stays meaningful as "points earned"). Users
//!     without any counted best do not appear (no zero rows).
//!   * TIE-BREAK: total DESC, then `first_best` ASC — the EARLIEST best
//!     across the user's counted bests wins (the same "earliest
//!     achievement wins" philosophy as the per-statement board; no
//!     submissions join needed), then handle ASC for full determinism.
//!   * RANKS are 1-based over the FULL counted population.
//!
//! ## Opt-out (the spec: "opt-out honored (except self/admin views)")
//!
//! `users.leaderboard_opt_out` (migration 0016, default false):
//!
//!   * PUBLIC BOARD ROWS: opted-out users are EXCLUDED from other
//!     callers' `entries`.
//!   * SELF VIEW (documented decision): the caller ALWAYS sees their own
//!     row — it rides `entries` flagged `is_you` (even when opted out) —
//!     PLUS the `you` object (rank + scores; present even outside the top
//!     N, and for the unscored it is simply absent). It is their own
//!     data; the UI explains the hidden-from-others row from
//!     `you.opted_out`.
//!   * ADMIN VIEW (documented decision): an ADMIN caller sees opted-out
//!     rows in `entries` ("admins see everyone" — the spec). Moderators
//!     are NOT included (the exception stays minimal — documented).
//!   * RANKS NEVER MOVE: a user's rank is computed over the FULL scored
//!     population regardless of opt-out — toggling opt-out hides/shows
//!     one row, it never reshuffles other users' ranks (stable standings;
//!     `participants` counts the full population too).
//!
//! ## Statement visibility
//!
//! The per-statement board follows the statement's OWN visibility rule
//! (the Phase 18 close rule, same as `GET /api/statements/{slug}` and the
//! discussion thread): published → everyone (incl. anonymous); closed →
//! the owner only; draft/missing → 404 for everyone. The board leaks
//! nothing a statement page doesn't already show.
//!
//! ## "Your rank" for anonymous callers (documented)
//!
//! Anonymous callers get `you: null` (no rank row) — the UI prompts them
//! to sign in. Authenticated callers without a score also get `you: null`
//! (nothing to rank yet).
//!
//! ## Shape + performance
//!
//! Both boards carry ONLY public surface (rank, handle, role, scores,
//! timestamps — no user ids, no emails; the phase-29 API tests pin the
//! key sets). The boards are computed LIVE per request (no materialized
//! view — deliberate for this scale; the migration's
//! `scores_statement_best_idx` serves both boards' hot paths). The
//! per-statement board runs at most three small indexed queries (top N,
//! the caller's rank row, the participant count); the global board
//! aggregates the scores table once per request.
//!
//! Not rate-limited: public reads (the Phase 10 limiter guards writes).

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::models::{
    GlobalLeaderboardEntry, GlobalLeaderboardResponse, GlobalLeaderboardYou, LeaderboardEntry,
    LeaderboardYou, Role, StatementLeaderboardResponse, StatementStatus,
};
use crate::state::AppState;

/// Default top-N (documented): boards are leaderboards, not lists — the
/// top 10 is the competitive surface; `?limit=` raises it up to the cap.
const DEFAULT_LIMIT: i64 = 10;
/// The cap (documented): 50 rows is generous for a board; beyond that the
/// caller is asking for a full export, which this surface is not.
const MAX_LIMIT: i64 = 50;

/// `?limit=` — the top-N size (default [`DEFAULT_LIMIT`], 1..=[`MAX_LIMIT`],
/// anything else a 400 with the documented bound).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardQuery {
    #[serde(default)]
    pub limit: Option<i64>,
}

impl LeaderboardQuery {
    fn limit(&self) -> Result<i64, ApiError> {
        match self.limit {
            None => Ok(DEFAULT_LIMIT),
            Some(l) if (1..=MAX_LIMIT).contains(&l) => Ok(l),
            Some(l) => Err(ApiError::BadRequest(format!(
                "`limit` must be between 1 and {MAX_LIMIT} (got {l})"
            ))),
        }
    }
}

/// The statement row the board's visibility gate reads (same shape/rules
/// as `GET /api/statements/{slug}` — see the module docs).
#[derive(sqlx::FromRow)]
struct BoardStatementRow {
    id: Uuid,
    status: StatementStatus,
    author_id: Uuid,
    closed_at: Option<DateTime<Utc>>,
}

/// Resolve the statement for a board: published → everyone; closed → the
/// owner only; draft/missing → 404 (existence is not leaked — the Phase 18
/// stance). Authenticates best-effort (a missing/invalid token is simply
/// anonymous — the boards are public).
async fn resolve_board_statement(
    state: &AppState,
    headers: &HeaderMap,
    slug: &str,
) -> Result<(BoardStatementRow, Option<AuthUser>), ApiError> {
    let row = sqlx::query_as::<_, BoardStatementRow>(
        "SELECT id, status, author_id, closed_at FROM statements WHERE slug = $1",
    )
    .bind(slug)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;

    let caller = AuthUser::optional_from_headers(state, headers).await;

    if row.status != StatementStatus::Published {
        return Err(ApiError::NotFound("statement not found".to_string()));
    }
    if row.closed_at.is_some() {
        let is_owner = caller.as_ref().is_some_and(|c| c.id() == row.author_id);
        if !is_owner {
            return Err(ApiError::NotFound("statement not found".to_string()));
        }
    }

    Ok((row, caller))
}

/// The visibility predicate shared by both boards' entry queries: show
/// opted-out rows ONLY to the caller themselves (self view) or admins.
/// `caller_id` is NULL for anonymous callers; `is_admin` is the caller's
/// role check (moderators are NOT included — documented).
///
/// TWO copies because the bind positions differ per board (the
/// per-statement query binds statement_id first; the global query binds
/// the caller first) — the predicate itself is identical.
const STATEMENT_BOARD_VISIBILITY_WHERE: &str =
    "NOT ranked.leaderboard_opt_out OR ranked.user_id = $2 OR $3";
const GLOBAL_BOARD_VISIBILITY_WHERE: &str =
    "NOT ranked.leaderboard_opt_out OR ranked.user_id = $1 OR $2";

// Internal row — carries the user id for the `is_you` comparison ONLY;
// the id never reaches the response (the DTOs are built explicitly).
#[derive(sqlx::FromRow)]
struct BoardEntryRow {
    user_id: Uuid,
    handle: String,
    role: Role,
    best_score: f64,
    latest_score: f64,
    best_achieved_at: DateTime<Utc>,
    rank: i64,
}

/// GET /api/statements/{slug}/leaderboard — the per-statement board
/// (public; top N by best, earliest-achieved tie-break; opt-out honored
/// with the documented self/admin exceptions).
pub async fn get_statement_leaderboard(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Query(query): Query<LeaderboardQuery>,
) -> Result<Json<StatementLeaderboardResponse>, ApiError> {
    let limit = query.limit()?;
    let (stmt, caller) = resolve_board_statement(&state, &headers, &slug).await?;

    let (caller_id, is_admin) = match &caller {
        Some(c) => (Some(c.id()), c.0.role == Role::Admin),
        None => (None, false),
    };

    // Top N over the FULL scored population (the rank window runs over
    // every score row — opt-out only filters which rows RENDER). The
    // statement-side filter + order ride scores_statement_best_idx.
    let entries_sql = format!(
        "WITH ranked AS ( \
             SELECT s.user_id, u.handle, u.role, s.best_score, s.latest_score, \
                    s.best_achieved_at, u.leaderboard_opt_out, \
                    ROW_NUMBER() OVER ( \
                        ORDER BY s.best_score DESC, s.best_achieved_at ASC, u.handle ASC \
                    ) AS rank \
             FROM scores s \
             JOIN users u ON u.id = s.user_id \
             WHERE s.statement_id = $1 \
           ) \
           SELECT ranked.user_id, ranked.handle, ranked.role, ranked.best_score, \
                  ranked.latest_score, ranked.best_achieved_at, ranked.rank \
           FROM ranked \
           WHERE {STATEMENT_BOARD_VISIBILITY_WHERE} \
           ORDER BY ranked.rank \
           LIMIT $4"
    );
    let entry_rows = sqlx::query_as::<_, BoardEntryRow>(&entries_sql)
        .bind(stmt.id)
        .bind(caller_id)
        .bind(is_admin)
        .bind(limit)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    let entries = entry_rows
        .into_iter()
        .map(|row| LeaderboardEntry {
            rank: row.rank,
            handle: row.handle,
            role: row.role,
            best_score: row.best_score,
            latest_score: row.latest_score,
            best_achieved_at: row.best_achieved_at,
            is_you: caller.as_ref().is_some_and(|c| c.id() == row.user_id),
        })
        .collect();

    // The caller's standing (the "your rank" row) — same population, same
    // order; skipped entirely for anonymous callers.
    let you = match &caller {
        Some(caller) => {
            let you_sql = " \
                WITH ranked AS ( \
                     SELECT s.user_id, s.best_score, s.latest_score, s.best_achieved_at, \
                            ROW_NUMBER() OVER ( \
                                ORDER BY s.best_score DESC, s.best_achieved_at ASC, u.handle ASC \
                            ) AS rank \
                     FROM scores s \
                     JOIN users u ON u.id = s.user_id \
                     WHERE s.statement_id = $1 \
                   ) \
                   SELECT ranked.rank, ranked.best_score, ranked.latest_score, \
                          ranked.best_achieved_at \
                   FROM ranked \
                   WHERE ranked.user_id = $2";
            sqlx::query_as::<_, (i64, f64, f64, DateTime<Utc>)>(you_sql)
                .bind(stmt.id)
                .bind(caller.id())
                .fetch_optional(&state.pool)
                .await
                .map_err(ApiError::internal)?
                .map(|(rank, best, latest, achieved)| LeaderboardYou {
                    rank,
                    best_score: best,
                    latest_score: latest,
                    best_achieved_at: achieved,
                    opted_out: caller.0.leaderboard_opt_out,
                })
        }
        None => None,
    };

    // Participants = every user with a score on the statement (the rank
    // population — opt-out does not change it; documented).
    let participants: i64 =
        sqlx::query_scalar("SELECT COUNT(*)::bigint FROM scores WHERE statement_id = $1")
            .bind(stmt.id)
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?;

    Ok(Json(StatementLeaderboardResponse {
        entries,
        you,
        participants,
    }))
}

// Internal row — carries the user id for the `is_you` comparison ONLY.
#[derive(sqlx::FromRow)]
struct GlobalBoardEntryRow {
    user_id: Uuid,
    handle: String,
    role: Role,
    total: f64,
    statements_scored: i64,
    rank: i64,
}

/// GET /api/leaderboards — the global board (public; the documented sum
/// of per-statement bests; opt-out honored with the documented self/admin
/// exceptions).
pub async fn get_global_leaderboard(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<LeaderboardQuery>,
) -> Result<Json<GlobalLeaderboardResponse>, ApiError> {
    let limit = query.limit()?;
    let caller = AuthUser::optional_from_headers(&state, &headers).await;
    let (caller_id, is_admin) = match &caller {
        Some(c) => (Some(c.id()), c.0.role == Role::Admin),
        None => (None, false),
    };

    // The documented formula (module docs): counted statements =
    // published + open; total = SUM(best_score) over the user's scores on
    // them; order = total DESC, earliest best_achieved_at ASC, handle ASC.
    // The scores side filters/joins through scores_statement_best_idx.
    let entries_sql = format!(
        "WITH bests AS ( \
             SELECT s.user_id, s.best_score, s.best_achieved_at \
             FROM scores s \
             JOIN statements st ON st.id = s.statement_id \
             WHERE st.status = 'published' AND st.closed_at IS NULL \
           ), \
           agg AS ( \
             SELECT user_id, \
                    SUM(best_score) AS total, \
                    MIN(best_achieved_at) AS first_best, \
                    COUNT(*)::bigint AS statements_scored \
             FROM bests \
             GROUP BY user_id \
           ), \
           ranked AS ( \
             SELECT a.user_id, u.handle, u.role, u.leaderboard_opt_out, \
                    a.total, a.statements_scored, \
                    ROW_NUMBER() OVER ( \
                        ORDER BY a.total DESC, a.first_best ASC, u.handle ASC \
                    ) AS rank \
             FROM agg a \
             JOIN users u ON u.id = a.user_id \
           ) \
           SELECT ranked.user_id, ranked.handle, ranked.role, ranked.total, \
                  ranked.statements_scored, ranked.rank \
           FROM ranked \
           WHERE {GLOBAL_BOARD_VISIBILITY_WHERE} \
           ORDER BY ranked.rank \
           LIMIT $3"
    );
    let entry_rows = sqlx::query_as::<_, GlobalBoardEntryRow>(&entries_sql)
        .bind(caller_id)
        .bind(is_admin)
        .bind(limit)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    let entries = entry_rows
        .into_iter()
        .map(|row| GlobalLeaderboardEntry {
            rank: row.rank,
            handle: row.handle,
            role: row.role,
            total: row.total,
            statements_scored: row.statements_scored,
            is_you: caller.as_ref().is_some_and(|c| c.id() == row.user_id),
        })
        .collect();

    // The caller's standing (same CTE, filtered to the caller) — skipped
    // for anonymous callers.
    let you = match &caller {
        Some(caller) => {
            let you_sql = " \
                WITH bests AS ( \
                     SELECT s.user_id, s.best_score, s.best_achieved_at \
                     FROM scores s \
                     JOIN statements st ON st.id = s.statement_id \
                     WHERE st.status = 'published' AND st.closed_at IS NULL \
                   ), \
                   agg AS ( \
                     SELECT user_id, \
                            SUM(best_score) AS total, \
                            MIN(best_achieved_at) AS first_best, \
                            COUNT(*)::bigint AS statements_scored \
                     FROM bests \
                     GROUP BY user_id \
                   ), \
                   ranked AS ( \
                     SELECT a.user_id, a.total, a.statements_scored, \
                            ROW_NUMBER() OVER ( \
                                ORDER BY a.total DESC, a.first_best ASC, u.handle ASC \
                            ) AS rank \
                     FROM agg a \
                     JOIN users u ON u.id = a.user_id \
                   ) \
                   SELECT ranked.rank, ranked.total, ranked.statements_scored \
                   FROM ranked \
                   WHERE ranked.user_id = $1";
            sqlx::query_as::<_, (i64, f64, i64)>(you_sql)
                .bind(caller.id())
                .fetch_optional(&state.pool)
                .await
                .map_err(ApiError::internal)?
                .map(|(rank, total, statements_scored)| GlobalLeaderboardYou {
                    rank,
                    total,
                    statements_scored,
                    opted_out: caller.0.leaderboard_opt_out,
                })
        }
        None => None,
    };

    // Participants = every user with at least one counted best (the rank
    // population — opt-out does not change it; documented).
    let participants: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT s.user_id)::bigint \
         FROM scores s \
         JOIN statements st ON st.id = s.statement_id \
         WHERE st.status = 'published' AND st.closed_at IS NULL",
    )
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    Ok(Json(GlobalLeaderboardResponse {
        entries,
        you,
        participants,
    }))
}
