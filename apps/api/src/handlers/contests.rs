//! Contests (Phase 31 — roadmap 5: competitive programming features, final
//! category).
//!
//! A contest is a SCHEDULED WINDOW over an ordered problem set: create
//! (draft) → add/remove problems (draft only) → publish → participate
//! (submissions tagged `contest_id` while the window is open) → finish or
//! cancel (terminal). Standings are Phase 32 (computed live over the
//! window) — this phase is the model + management + participation tagging.
//! Endpoints:
//!
//!   * `POST /api/contests` — auth; creator = CALLER (documented decision:
//!     no admin "create for someone else" path this phase — the management
//!     surface is creator/admin, and an admin who creates a contest owns
//!     it like anyone else). Body: `slug` (user-chosen — validated +
//!     uniqueness-checked → 409 — or auto-generated from the title, the
//!     collections' shape), `title` (1..=120), `description_md`
//!     (<= 2000 — the collections' short-form budget), `starts_at` /
//!     `ends_at` (RFC 3339; `ends_at > starts_at` → 400 otherwise; the
//!     migration's CHECK is the backstop), `visibility` (default public).
//!     The contest is DRAFT by default (status is not settable here — the
//!     lifecycle endpoints own it). DECISION: the window MAY be in the
//!     past at creation — a draft is just a record; the lifecycle gates
//!     participation (tagging requires published + inside the window;
//!     `publish` requires `ends_at > now()`).
//!   * `GET /api/contests` — the visibility-filtered PUBLIC listing (no
//!     auth required; best-effort): public contests for everyone; the
//!     CALLER'S OWN (including private ones) + ADMINS see all. A plain
//!     array (no pagination — documented: contests are few and the list is
//!     identity-filtered; the collections convention). Order: published
//!     contests FIRST (live/upcoming in chronological order — `starts_at`
//!     ASC), then the rest by window start. The listing carries the public
//!     card data only (status/window/problem-count — never hidden data);
//!     `problem_count` counts only the VISIBLE problems (published + open
//!     — the collections' count rule).
//!   * `GET /api/contests/{slug}` — visibility-enforced detail: public →
//!     everyone; private → creator/admin only; EVERYONE ELSE gets the same
//!     **404** as a missing contest (documented 404-vs-403 choice —
//!     existence is HIDDEN, the repo-wide convention; a 403 would leak
//!     that the private contest exists). The detail carries the ordered
//!     problem list (PUBLIC statement DTOs, published + open only — the
//!     collections' item-visibility rule: a takedown must not resurrect
//!     through a public contest), the server-computed `window_state`
//!     (`not_started` / `open` / `ended` — now vs the window, independent
//!     of `status`), and the caller's participation state (`you` — the
//!     tagged-submission count; `null` for anonymous).
//!   * `PATCH /api/contests/{slug}` — creator/admin only (non-managers:
//!     403 on PUBLIC contests, 404 on PRIVATE — the collections' rule).
//!     EDIT RULES (documented decision): DRAFT → fully editable (title /
//!     description / window / visibility); PUBLISHED → the WINDOW is
//!     LOCKED (the contest is live — touching `starts_at`/`ends_at` is a
//!     409) but title/description/visibility stay editable; FINISHED /
//!     CANCELLED → IMMUTABLE (any PATCH is a 409 — terminal states are
//!     the records). The SLUG is never editable (URL stability — it is
//!     not in the request type; `deny_unknown_fields` 400s it).
//!   * `POST /api/contests/{slug}/problems` — creator/admin; DRAFT ONLY (a
//!     published contest's problem set is LOCKED — the contest is live and
//!     participants may have started; 409 otherwise; finished/cancelled
//!     immutable too). Body: `statement_id` + optional `position` (absent
//!     appends at max + 1; present inserts there — gaps allowed, the
//!     collection_items ordering shape; >= 0). The statement must be
//!     published + open (404 otherwise — the collections' rule; an
//!     invisible problem would never render). Duplicate → 409 (the
//!     UNIQUE constraint is the invariant; the race backstop answers the
//!     same 409). No cap this phase (documented: the set is creator-gated
//!     management, not a user-facing pick — the session's 20-cap does not
//!     apply).
//!   * `DELETE /api/contests/{slug}/problems/{statement_id}` — creator/
//!     admin; DRAFT ONLY (the same lock rule). Missing item → 404
//!     (uniform load shape).
//!   * `POST /api/contests/{slug}/publish` — creator/admin; draft →
//!     published. RULE (documented decision): the window must NOT have
//!     ended yet (`ends_at > now()` — "the window must be in the future or
//!     the present"; a fully-past window is a 409). The strict alternative
//!     (`starts_at >= now()` — the window must not have STARTED) was
//!     considered and REJECTED: it would strand a contest whose window
//!     opened moments before the publish click (uncannily easy to hit),
//!     and the lifecycle already gates participation (tagging requires
//!     inside the window), so a mid-window publish is harmless —
//!     participants simply get the remaining window. A non-draft contest
//!     → 409. The status guard on the UPDATE makes the transition
//!     race-safe (a concurrent transition → the loser 409s).
//!   * `POST /api/contests/{slug}/finish` — creator/admin; published →
//!     finished. MANUAL finish (documented: the auto-finish transition at
//!     `ends_at` — worker or lazy compute — is Phase 32's scope; a
//!     published contest past its window stays `published` until someone
//!     finishes it or Phase 32 lands). A non-published contest → 409.
//!   * `POST /api/contests/{slug}/cancel` — creator/admin; draft/published
//!     → cancelled (TERMINAL — the documented "this never/should not
//!     happen" state; there is NO contest-delete endpoint: the lifecycle
//!     IS the record). finished/cancelled → 409 (terminal states are
//!     immutable — the practice-session convention).
//!   * `GET /api/statements/{slug}/contests` — the statement-scoped
//!     participation surface: the contests that are LIVE (published +
//!     inside their window) AND include the statement, with the listing's
//!     visibility filter applied. Public (best-effort auth — private
//!     contests only for their creator/admins); the statement must be
//!     published + open (404 otherwise — uniform). Powers the statement
//!     page's "submit to this contest" offer + the submit page's tagging
//!     checkbox (the Phase 30 "solve in this session" parallel — that flow
//!     used the caller-scoped `/practice/sessions/current`; contest
//!     participation is not caller-scoped, so the query is
//!     statement-scoped instead).
//!
//! CREATOR FK stance (migration 0018): ON DELETE RESTRICT — a contest is a
//! RECORD (the community may have participated; tagged submissions
//! reference it). There is no user-delete path in the app today; if one
//! lands, contests must outlive their creators.
//!
//! DELETION stance: NO contest-delete endpoint (documented decision) —
//! `cancelled` is the terminal state. The FK stances below (problems
//! CASCADE, submissions SET NULL) are future-proofing for a delete path
//! that does not exist yet.
//!
//! Hidden-subtask rule: problems surface the PUBLIC [`StatementSummary`]
//! shape only; the listing carries titles/counts (public by design). No
//! hidden inputs/expected outputs ride any contest DTO (the phase-31
//! tests pin the key sets).
//!
//! Not rate-limited this phase (documented): contest creation is
//! auth-gated and cheap; the Phase 10 limiter is available if abuse shows.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::handlers::statements::{summary_dto, SummaryRow, SUMMARY_COLUMNS};
use crate::models::{
    AddContestProblemRequest, ContestDetail, ContestProblem, ContestStatus, ContestSummary,
    ContestVisibility, ContestWindowState, ContestYourParticipation, CreateContestRequest, Role,
    StatementContestRef, UpdateContestRequest,
};
use crate::state::AppState;
use crate::validation;

// ---------------------------------------------------------------- bounds
// (the collections' short-form budget — contests are management records,
// not statements; documented in the phase report.)

const MAX_CONTEST_TITLE_LEN: usize = 120;
const MAX_CONTEST_DESCRIPTION_LEN: usize = 2_000;
const MIN_CONTEST_SLUG_LEN: usize = 3;
const MAX_CONTEST_SLUG_LEN: usize = 64;

// ---------------------------------------------------------------- row types

#[derive(sqlx::FromRow)]
struct ContestRow {
    id: Uuid,
    slug: String,
    title: String,
    status: ContestStatus,
    visibility: ContestVisibility,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    creator_id: Uuid,
    creator_handle: String,
    problem_count: i64,
    /// Decoded from the SELECT's `(COALESCE(c.creator_id = $1::uuid, FALSE)
    /// OR $2::bool)` expression — the caller's id is ALWAYS bound ($1, NULL
    /// for anonymous callers) and the admin flag ($2) is ALWAYS bound.
    is_manager: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct ProblemRow {
    statement_id: Uuid,
    position: i32,
    #[sqlx(flatten)]
    summary: SummaryRow,
}

#[derive(sqlx::FromRow)]
struct StatementContestRow {
    id: Uuid,
    slug: String,
    title: String,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
}

// ---------------------------------------------------------------- queries

/// The contest SELECT. `$1` (nullable) is the caller's id + `$2` is the
/// caller's admin flag — together they drive the per-row `is_manager`
/// flag (COALESCE: a NULL bind yields FALSE, never a decode error).
/// `problem_count` counts only the contest's VISIBLE problems (published +
/// open — the collections' count rule, so the count never disagrees with
/// what the detail page renders).
const CONTEST_SELECT: &str = "
    SELECT c.id, c.slug, c.title, c.status, c.visibility, c.starts_at, c.ends_at,
           c.creator_id, u.handle AS creator_handle,
           (SELECT COUNT(*)::bigint FROM contest_problems cp
              JOIN statements s2 ON s2.id = cp.statement_id
             WHERE cp.contest_id = c.id
               AND s2.status = 'published' AND s2.closed_at IS NULL) AS problem_count,
           (COALESCE(c.creator_id = $1::uuid, FALSE) OR $2::bool) AS is_manager,
           c.created_at, c.updated_at
    FROM contests c
    JOIN users u ON u.id = c.creator_id
";

/// The problems SELECT — the PUBLIC summary columns (shared with browse via
/// `SUMMARY_COLUMNS`) + the position/statement_id. Published + open only
/// (the documented item-visibility rule — a takedown must not resurrect
/// through a public contest); deterministic order (position, id).
fn problems_select() -> String {
    format!(
        "{SUMMARY_COLUMNS}, cp.statement_id AS statement_id, cp.position AS position
    FROM contest_problems cp
    JOIN statements s ON s.id = cp.statement_id
    JOIN users u ON u.id = s.author_id
    WHERE cp.contest_id = $1 AND s.status = 'published' AND s.closed_at IS NULL
    ORDER BY cp.position ASC, cp.id ASC"
    )
}

// ---------------------------------------------------------------- helpers

/// Load a contest by slug (404 when missing — the uniform load shape).
/// `caller` feeds the row's `is_manager` flag (None = anonymous).
async fn load_contest(
    state: &AppState,
    caller: Option<&AuthUser>,
    slug: &str,
) -> Result<ContestRow, ApiError> {
    let (caller_id, is_admin) = match caller {
        Some(c) => (Some(c.id()), is_admin(c)),
        None => (None, false),
    };
    sqlx::query_as::<_, ContestRow>(&format!("{CONTEST_SELECT} WHERE c.slug = $3"))
        .bind(caller_id)
        .bind(is_admin)
        .bind(slug)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::NotFound("contest not found".to_string()))
}

fn is_admin(caller: &AuthUser) -> bool {
    matches!(caller.0.role, Role::Admin)
}

/// The detail visibility gate: private contests answer 404 for everyone
/// except their creator/admins (existence hidden — the documented
/// 404-vs-403 choice; a 403 would leak that the private contest exists).
fn ensure_visible(row: &ContestRow) -> Result<(), ApiError> {
    if row.visibility == ContestVisibility::Private && !row.is_manager {
        return Err(ApiError::NotFound("contest not found".to_string()));
    }
    Ok(())
}

/// The manager gate for mutations: creator or admin. 403 on PUBLIC contests
/// (their existence is already public), 404 on PRIVATE ones (existence
/// hidden — the collections' convention, applied to the creator/admin
/// tier). Checks the relationship directly (not the precomputed flag —
/// defense in depth).
fn require_manager(row: &ContestRow, caller: &AuthUser) -> Result<(), ApiError> {
    if caller.id() == row.creator_id || is_admin(caller) {
        Ok(())
    } else {
        Err(match row.visibility {
            ContestVisibility::Public => ApiError::Forbidden(
                "only the contest's creator or an admin can perform this action".to_string(),
            ),
            ContestVisibility::Private => ApiError::NotFound("contest not found".to_string()),
        })
    }
}

/// The server-computed window state (now vs the window) — independent of
/// `status` (a draft's window may be "open" time-wise; participation is
/// still blocked — the tagging validation requires published + inside the
/// window).
fn window_state(starts_at: DateTime<Utc>, ends_at: DateTime<Utc>) -> ContestWindowState {
    let now = Utc::now();
    if now < starts_at {
        ContestWindowState::NotStarted
    } else if now <= ends_at {
        ContestWindowState::Open
    } else {
        ContestWindowState::Ended
    }
}

fn summary_dto_for(row: &ContestRow) -> ContestSummary {
    ContestSummary {
        id: row.id,
        slug: row.slug.clone(),
        title: row.title.clone(),
        status: row.status,
        visibility: row.visibility,
        starts_at: row.starts_at,
        ends_at: row.ends_at,
        problem_count: row.problem_count,
        creator_handle: row.creator_handle.clone(),
        is_manager: row.is_manager,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

async fn load_problems(
    state: &AppState,
    contest_id: Uuid,
) -> Result<Vec<ContestProblem>, ApiError> {
    let rows = sqlx::query_as::<_, ProblemRow>(&problems_select())
        .bind(contest_id)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| ContestProblem {
            statement_id: row.statement_id,
            position: row.position,
            statement: summary_dto(&row.summary),
        })
        .collect())
}

/// The caller's participation state (`you` on the detail) — the count of
/// the caller's submissions tagged with the contest. `None` for anonymous
/// callers (the field rides the DTO as null).
async fn your_participation(
    state: &AppState,
    contest_id: Uuid,
    caller: Option<&AuthUser>,
) -> Result<Option<ContestYourParticipation>, ApiError> {
    let Some(caller) = caller else {
        return Ok(None);
    };
    let submission_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM submissions WHERE contest_id = $1 AND user_id = $2",
    )
    .bind(contest_id)
    .bind(caller.id())
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(Some(ContestYourParticipation { submission_count }))
}

fn detail_dto(
    row: &ContestRow,
    description_md: String,
    problems: Vec<ContestProblem>,
    you: Option<ContestYourParticipation>,
) -> ContestDetail {
    ContestDetail {
        summary: summary_dto_for(row),
        description_md,
        problems,
        window_state: window_state(row.starts_at, row.ends_at),
        you,
    }
}

/// Validate + normalize the title/description of a create/update payload
/// (the collections' short-form budget — documented bounds).
fn validate_texts(title: &str, description: &str) -> Result<(String, String), ApiError> {
    let title = title.trim().to_string();
    if title.is_empty() || title.chars().count() > MAX_CONTEST_TITLE_LEN {
        return Err(ApiError::BadRequest(format!(
            "title must be between 1 and {MAX_CONTEST_TITLE_LEN} characters"
        )));
    }
    let description = description.trim().to_string();
    if description.chars().count() > MAX_CONTEST_DESCRIPTION_LEN {
        return Err(ApiError::BadRequest(format!(
            "description_md must be at most {MAX_CONTEST_DESCRIPTION_LEN} characters"
        )));
    }
    Ok((title, description))
}

/// Validate an explicit slug (the statement/collection authoring rules —
/// 3..=64 lowercase letters/digits/hyphens).
fn validate_slug(slug: &str) -> Result<(), ApiError> {
    if slug.len() < MIN_CONTEST_SLUG_LEN
        || slug.len() > MAX_CONTEST_SLUG_LEN
        || !slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(ApiError::BadRequest(format!(
            "slug must be {MIN_CONTEST_SLUG_LEN}-{MAX_CONTEST_SLUG_LEN} characters of lowercase letters, digits and hyphens"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------- handlers

/// POST /api/contests — create a contest (auth; creator = the caller — the
/// documented decision: no admin "create for someone else" path this
/// phase). Draft by default; the window may be in the past (documented —
/// the lifecycle gates participation).
pub async fn create_contest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<CreateContestRequest>,
) -> Result<(StatusCode, Json<ContestDetail>), ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;

    let description = payload.description_md.unwrap_or_default();
    let (title, description) = validate_texts(&payload.title, &description)?;

    // The window (the migration's CHECK is the backstop).
    if payload.ends_at <= payload.starts_at {
        return Err(ApiError::BadRequest(
            "ends_at must be after starts_at".to_string(),
        ));
    }
    let visibility = payload.visibility.unwrap_or(ContestVisibility::Public);

    // Slug: explicit (validated + uniqueness-checked → 409) or generated
    // from the title (the collections' shape — suffixed until free). The
    // slug namespace is contests-only (statement/collection slugs live in
    // their own tables — no cross-table collision possible).
    let slug = match &payload.slug {
        Some(raw) => {
            let slug = raw.trim().to_ascii_lowercase();
            validate_slug(&slug)?;
            let taken: Option<(String,)> =
                sqlx::query_as("SELECT slug FROM contests WHERE slug = $1")
                    .bind(&slug)
                    .fetch_optional(&state.pool)
                    .await
                    .map_err(ApiError::internal)?;
            if taken.is_some() {
                return Err(ApiError::Conflict("slug already in use".to_string()));
            }
            slug
        }
        None => {
            let base = validation::generate_slug(&title);
            let mut candidate = base.clone();
            let mut n = 2;
            loop {
                // The collision suffix can push the candidate past the slug
                // cap — truncate to the cap BEFORE the uniqueness check
                // (the collections' Phase-26-review fix, mirrored).
                let checked: String = candidate.chars().take(MAX_CONTEST_SLUG_LEN).collect();
                let taken: Option<(String,)> =
                    sqlx::query_as("SELECT slug FROM contests WHERE slug = $1")
                        .bind(&checked)
                        .fetch_optional(&state.pool)
                        .await
                        .map_err(ApiError::internal)?;
                if taken.is_none() {
                    break checked;
                }
                candidate = format!("{base}-{n}");
                n += 1;
                if n > 500 {
                    return Err(ApiError::Internal("slug generation exhausted".to_string()));
                }
            }
        }
    };

    sqlx::query(
        "INSERT INTO contests (slug, title, description_md, starts_at, ends_at, creator_id, \
                               visibility)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(&slug)
    .bind(&title)
    .bind(&description)
    .bind(payload.starts_at)
    .bind(payload.ends_at)
    .bind(caller.id())
    .bind(visibility)
    .execute(&state.pool)
    .await
    .map_err(|e| {
        // Race with a concurrent create on the same slug: a conflict, not
        // a 500.
        if let sqlx::Error::Database(db) = &e {
            if db.code().as_deref() == Some("23505") {
                return ApiError::Conflict("slug already in use".to_string());
            }
        }
        ApiError::internal(e)
    })?;

    let row = load_contest(&state, Some(&caller), &slug).await?;
    let problems = load_problems(&state, row.id).await?;
    let you = your_participation(&state, row.id, Some(&caller)).await?;
    Ok((
        StatusCode::CREATED,
        Json(detail_dto(&row, description.clone(), problems, you)),
    ))
}

/// GET /api/contests — the visibility-filtered PUBLIC listing (best-effort
/// auth: public contests for everyone; the caller's own + admins see all).
/// Published first (live/upcoming in chronological order), then the rest by
/// window start.
pub async fn list_contests(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<ContestSummary>>, ApiError> {
    let caller = AuthUser::optional_from_headers(&state, &headers).await;
    let (caller_id, is_admin) = match &caller {
        Some(c) => (Some(c.id()), is_admin(c)),
        None => (None, false),
    };

    let rows = sqlx::query_as::<_, ContestRow>(&format!(
        "{CONTEST_SELECT} WHERE c.visibility = 'public' \
             OR c.creator_id = $1::uuid \
             OR $2::bool \
         ORDER BY (c.status = 'published') DESC, c.starts_at ASC, c.id ASC"
    ))
    .bind(caller_id)
    .bind(is_admin)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    Ok(Json(rows.iter().map(summary_dto_for).collect()))
}

/// GET /api/contests/{slug} — the visibility-enforced detail (best-effort
/// auth). Private contests 404 for non-managers (existence hidden); the
/// detail carries the ordered problems + the window state + the caller's
/// participation (when authed).
pub async fn get_contest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<ContestDetail>, ApiError> {
    let caller = AuthUser::optional_from_headers(&state, &headers).await;
    let row = load_contest(&state, caller.as_ref(), &slug).await?;
    ensure_visible(&row)?;

    let problems = load_problems(&state, row.id).await?;
    let you = your_participation(&state, row.id, caller.as_ref()).await?;
    let description_md = load_description(&state, row.id).await?;
    Ok(Json(detail_dto(&row, description_md, problems, you)))
}

/// The detail-only text field (kept off the listing SELECT — the listing
/// carries the public card data only).
async fn load_description(state: &AppState, contest_id: Uuid) -> Result<String, ApiError> {
    sqlx::query_scalar::<_, String>("SELECT description_md FROM contests WHERE id = $1")
        .bind(contest_id)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)
}

/// PATCH /api/contests/{slug} — creator/admin only. EDIT RULES (documented
/// in the module docs): draft → fully editable; published → the WINDOW is
/// locked (409 on a window touch) but title/description/visibility stay
/// editable; finished/cancelled → immutable (409). The slug is never
/// editable.
pub async fn update_contest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Json(payload): Json<UpdateContestRequest>,
) -> Result<Json<ContestDetail>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_contest(&state, Some(&caller), &slug).await?;

    // Authz FIRST (leak-safe — a stranger never learns a private
    // contest's existence through a field-level error).
    require_manager(&row, &caller)?;

    // Terminal states are immutable.
    if row.status == ContestStatus::Finished || row.status == ContestStatus::Cancelled {
        return Err(ApiError::Conflict(format!(
            "a {} contest is immutable — its record is frozen",
            row.status.as_str()
        )));
    }

    let touches_window = payload.starts_at.is_some() || payload.ends_at.is_some();
    let touches_details =
        payload.title.is_some() || payload.description_md.is_some() || payload.visibility.is_some();
    if !touches_window && !touches_details {
        return Err(ApiError::BadRequest("nothing to update".to_string()));
    }

    // Published contests: the window is LOCKED (the contest is live —
    // participants may have started; the problem set locks with it).
    if row.status == ContestStatus::Published && touches_window {
        return Err(ApiError::Conflict(
            "a published contest's window is locked — the contest is live".to_string(),
        ));
    }

    // Compute the post-update values (absent fields keep their current
    // value; the window is validated as the MERGED pair). The current
    // description is loaded for the merged-text validation (it is not on
    // the listing SELECT).
    let current_description = load_description(&state, row.id).await?;
    let (title, description) = match (&payload.title, &payload.description_md) {
        (Some(t), Some(d)) => validate_texts(t, d)?,
        (Some(t), None) => {
            let (title, _) = validate_texts(t, &current_description)?;
            (title, current_description)
        }
        (None, Some(d)) => {
            let (_, description) = validate_texts(&row.title, d)?;
            (row.title.clone(), description)
        }
        (None, None) => (row.title.clone(), current_description),
    };
    let (starts_at, ends_at) = if touches_window {
        let starts_at = payload.starts_at.unwrap_or(row.starts_at);
        let ends_at = payload.ends_at.unwrap_or(row.ends_at);
        if ends_at <= starts_at {
            return Err(ApiError::BadRequest(
                "ends_at must be after starts_at".to_string(),
            ));
        }
        (starts_at, ends_at)
    } else {
        (row.starts_at, row.ends_at)
    };
    let visibility = payload.visibility.unwrap_or(row.visibility);

    sqlx::query(
        "UPDATE contests SET title = $2, description_md = $3, starts_at = $4, ends_at = $5, \
                             visibility = $6
          WHERE id = $1",
    )
    .bind(row.id)
    .bind(&title)
    .bind(&description)
    .bind(starts_at)
    .bind(ends_at)
    .bind(visibility)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let row = load_contest(&state, Some(&caller), &row.slug).await?;
    let problems = load_problems(&state, row.id).await?;
    let you = your_participation(&state, row.id, Some(&caller)).await?;
    let description_md = load_description(&state, row.id).await?;
    Ok(Json(detail_dto(&row, description_md, problems, you)))
}

/// POST /api/contests/{slug}/problems — add a problem (creator/admin;
/// DRAFT ONLY — a published contest's problem set is locked). The statement
/// must be published + open (404 otherwise); duplicate → 409.
pub async fn add_contest_problem(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Json(payload): Json<AddContestProblemRequest>,
) -> Result<(StatusCode, Json<ContestDetail>), ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_contest(&state, Some(&caller), &slug).await?;
    require_manager(&row, &caller)?;

    // The edit rule: problems are mutable ONLY while the contest is draft.
    if row.status != ContestStatus::Draft {
        return Err(ApiError::Conflict(format!(
            "a {} contest's problems are locked — problems can only change while the contest is a draft",
            row.status.as_str()
        )));
    }

    let position = match payload.position {
        Some(p) if p >= 0 => p,
        Some(_) => return Err(ApiError::BadRequest("position must be >= 0".to_string())),
        None => sqlx::query_scalar::<_, i32>(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM contest_problems WHERE contest_id = $1",
        )
        .bind(row.id)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?,
    };

    // The statement must be publicly visible to belong in a contest (the
    // problems list filters it out otherwise — never create invisible
    // problems; the collections' rule).
    let statement_exists: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM statements WHERE id = $1 AND status = 'published' AND closed_at IS NULL",
    )
    .bind(payload.statement_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if statement_exists.is_none() {
        return Err(ApiError::NotFound("statement not found".to_string()));
    }

    let inserted = sqlx::query(
        "INSERT INTO contest_problems (contest_id, statement_id, position)
         VALUES ($1, $2, $3)
         ON CONFLICT (contest_id, statement_id) DO NOTHING",
    )
    .bind(row.id)
    .bind(payload.statement_id)
    .bind(position)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    if inserted.rows_affected() == 0 {
        return Err(ApiError::Conflict(
            "statement is already in this contest".to_string(),
        ));
    }

    let row = load_contest(&state, Some(&caller), &row.slug).await?;
    let problems = load_problems(&state, row.id).await?;
    let you = your_participation(&state, row.id, Some(&caller)).await?;
    let description_md = load_description(&state, row.id).await?;
    Ok((
        StatusCode::CREATED,
        Json(detail_dto(&row, description_md, problems, you)),
    ))
}

/// DELETE /api/contests/{slug}/problems/{statement_id} — remove a problem
/// (creator/admin; DRAFT ONLY — the same lock rule). Missing item → 404.
pub async fn remove_contest_problem(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((slug, statement_id)): Path<(String, Uuid)>,
) -> Result<StatusCode, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_contest(&state, Some(&caller), &slug).await?;
    require_manager(&row, &caller)?;

    if row.status != ContestStatus::Draft {
        return Err(ApiError::Conflict(format!(
            "a {} contest's problems are locked — problems can only change while the contest is a draft",
            row.status.as_str()
        )));
    }

    let deleted =
        sqlx::query("DELETE FROM contest_problems WHERE contest_id = $1 AND statement_id = $2")
            .bind(row.id)
            .bind(statement_id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;

    if deleted.rows_affected() == 0 {
        return Err(ApiError::NotFound("problem not found".to_string()));
    }

    Ok(StatusCode::NO_CONTENT)
}

/// POST /api/contests/{slug}/publish — draft → published (creator/admin).
/// RULE (documented): the window must NOT have ended yet (`ends_at > now()`
/// — "the window must be in the future or the present"); a fully-past
/// window is a 409. The status guard makes the transition race-safe.
pub async fn publish_contest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<ContestDetail>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_contest(&state, Some(&caller), &slug).await?;
    require_manager(&row, &caller)?;

    if row.status != ContestStatus::Draft {
        return Err(ApiError::Conflict(format!(
            "only a draft contest can be published — this one is {}",
            row.status.as_str()
        )));
    }
    // The window rule: not ended yet (the documented decision — a
    // mid-window publish is allowed; participation still requires the
    // window to be open).
    if row.ends_at <= Utc::now() {
        return Err(ApiError::Conflict(
            "the contest window has already ended — it can no longer be published".to_string(),
        ));
    }

    let updated =
        sqlx::query("UPDATE contests SET status = 'published' WHERE id = $1 AND status = 'draft'")
            .bind(row.id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;

    if updated.rows_affected() == 0 {
        // A concurrent transition won the race — re-read and 409.
        return Err(ApiError::Conflict(
            "the contest state changed concurrently — reload and retry".to_string(),
        ));
    }

    detail_for_manager(&state, &caller, &row.slug).await
}

/// POST /api/contests/{slug}/finish — published → finished (creator/admin;
/// MANUAL finish — the auto-finish transition at `ends_at` is Phase 32's
/// scope). A non-published contest → 409.
pub async fn finish_contest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<ContestDetail>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_contest(&state, Some(&caller), &slug).await?;
    require_manager(&row, &caller)?;

    if row.status != ContestStatus::Published {
        return Err(ApiError::Conflict(format!(
            "only a published contest can be finished — this one is {}",
            row.status.as_str()
        )));
    }

    let updated = sqlx::query(
        "UPDATE contests SET status = 'finished' WHERE id = $1 AND status = 'published'",
    )
    .bind(row.id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    if updated.rows_affected() == 0 {
        return Err(ApiError::Conflict(
            "the contest state changed concurrently — reload and retry".to_string(),
        ));
    }

    detail_for_manager(&state, &caller, &row.slug).await
}

/// POST /api/contests/{slug}/cancel — draft/published → cancelled
/// (creator/admin; TERMINAL — the documented "this never/should not happen"
/// state; there is no contest-delete endpoint). finished/cancelled → 409
/// (terminal states are immutable).
pub async fn cancel_contest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<ContestDetail>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_contest(&state, Some(&caller), &slug).await?;
    require_manager(&row, &caller)?;

    if row.status == ContestStatus::Finished || row.status == ContestStatus::Cancelled {
        return Err(ApiError::Conflict(format!(
            "a {} contest is already terminal — it cannot be cancelled",
            row.status.as_str()
        )));
    }

    let updated = sqlx::query(
        "UPDATE contests SET status = 'cancelled' \
          WHERE id = $1 AND status IN ('draft', 'published')",
    )
    .bind(row.id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    if updated.rows_affected() == 0 {
        return Err(ApiError::Conflict(
            "the contest state changed concurrently — reload and retry".to_string(),
        ));
    }

    detail_for_manager(&state, &caller, &row.slug).await
}

/// The shared detail response for a manager transition (reload as the
/// caller — the row's is_manager is already true by the gate).
async fn detail_for_manager(
    state: &AppState,
    caller: &AuthUser,
    slug: &str,
) -> Result<Json<ContestDetail>, ApiError> {
    let row = load_contest(state, Some(caller), slug).await?;
    let problems = load_problems(state, row.id).await?;
    let you = your_participation(state, row.id, Some(caller)).await?;
    let description_md = load_description(state, row.id).await?;
    Ok(Json(detail_dto(&row, description_md, problems, you)))
}

/// GET /api/statements/{slug}/contests — the contests that are LIVE
/// (published + inside their window) AND include the statement, with the
/// listing's visibility filter (best-effort auth). The statement must be
/// published + open (404 otherwise — uniform). Powers the statement page's
/// "submit to this contest" offer + the submit page's tagging checkbox.
pub async fn list_statement_contests(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<Vec<StatementContestRef>>, ApiError> {
    let caller = AuthUser::optional_from_headers(&state, &headers).await;
    let (caller_id, is_admin) = match &caller {
        Some(c) => (Some(c.id()), is_admin(c)),
        None => (None, false),
    };

    // The statement must be publicly visible (the uniform rule — a hidden
    // statement has no contest surface).
    let statement_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM statements WHERE slug = $1 AND status = 'published' AND closed_at IS NULL",
    )
    .bind(&slug)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let Some(statement_id) = statement_id else {
        return Err(ApiError::NotFound("statement not found".to_string()));
    };

    // Bind order: $1 = caller_id, $2 = is_admin, $3 = statement_id.
    let rows = sqlx::query_as::<_, StatementContestRow>(
        "SELECT c.id, c.slug, c.title, c.starts_at, c.ends_at
         FROM contests c
         JOIN contest_problems cp ON cp.contest_id = c.id
         WHERE cp.statement_id = $3
           AND c.status = 'published'
           AND c.starts_at <= now() AND c.ends_at >= now()
           AND (c.visibility = 'public'
                OR c.creator_id = $1::uuid
                OR $2::bool)
         ORDER BY c.starts_at ASC, c.id ASC",
    )
    .bind(caller_id)
    .bind(is_admin)
    .bind(statement_id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    Ok(Json(
        rows.into_iter()
            .map(|row| StatementContestRef {
                id: row.id,
                slug: row.slug,
                title: row.title,
                starts_at: row.starts_at,
                ends_at: row.ends_at,
            })
            .collect(),
    ))
}
