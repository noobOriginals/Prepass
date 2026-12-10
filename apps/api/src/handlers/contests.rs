//! Contests (Phase 31 — roadmap 5: competitive programming features, final
//! category; Phase 32 — standings & rules).
//!
//! A contest is a SCHEDULED WINDOW over an ordered problem set: create
//! (draft) → add/remove problems (draft only) → publish → participate
//! (submissions tagged `contest_id` while the window is open) → finish or
//! cancel (terminal). Phase 32 adds the STANDINGS (computed live over the
//! window) + the F1 race-safe mutation guards. Endpoints:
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
//!     finished. MANUAL finish — the AUTO-FINISH at `ends_at` is LAZY
//!     COMPUTE (Phase 32 decision, documented in the STANDINGS section
//!     below): the standings/detail report the ended/final state on read —
//!     NO worker job flips the status, and a published contest past its
//!     window stays `published` until a manager finishes it manually. A
//!     non-published contest → 409.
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
//!   * `GET /api/contests/{slug}/standings` — Phase 32: the contest
//!     STANDINGS, computed LIVE over the window (NOT a stored snapshot —
//!     the Phase 31 handoff). Per-problem best over the contest-tagged
//!     submissions INSIDE the closed window, user total = the sum of the
//!     per-problem bests, tie-break earliest-achieved, the caller's rank;
//!     LIVE until `ends_at`, FINAL after. Visibility per the contest's
//!     visibility (private → creator/admin — 404 for others). See the
//!     STANDINGS section below for the aggregation, the opt-out rule and
//!     the auto-finish decision.
//!
//! ## STANDINGS (Phase 32 — the spec: "standings engine")
//!
//!   * AGGREGATION (the Phase 30 `SUMMARY_PROBLEMS_SELECT` template, the
//!     Phase 31 handoff): over the contest-tagged submissions
//!     (`submissions.contest_id` — `submissions_contest_id_idx` serves it)
//!     INSIDE the CLOSED window (`starts_at <= submitted_at <= ends_at` —
//!     the same interval the tagging validation uses). Per submission: its
//!     LATEST judge run's aggregate (`ORDER BY created_at DESC, id DESC
//!     LIMIT 1` — the results page's rule); per (user, problem): the
//!     highest such aggregate, ties keeping the EARLIEST submission
//!     (`submitted_at ASC`, then `submission_id ASC` — fully deterministic).
//!     Submissions without a scored run (queued/failed — the latest run's
//!     aggregate is NULL) never raise a best (the Phase 30 stance).
//!     SCORED + IN-WINDOW ONLY, at COMPUTE time: the tagging race (a
//!     contest ends between validation and INSERT) can leave a tagged
//!     submission OUTSIDE the window — the window filter excludes it here
//!     (the Phase 31 handoff: "aggregate filters window + status at
//!     compute time"). The aggregation also covers only the contest's
//!     VISIBLE problems (published + open — the same item-visibility rule
//!     as the detail's problem list + the Phase 29 counted-statement rule:
//!     a takedown must not resurrect through a public board).
//!   * TOTALS + RANKING (the Phase 29 pattern): `total` = the SUM of the
//!     per-problem bests (a problem without a best contributes 0); rank =
//!     total DESC → `first_best` ASC → handle ASC, where `first_best` =
//!     the EARLIEST per-problem best time across the user's bests (the
//!     Phase 29 global board's tie-break semantics — "earliest achievement
//!     wins"). Ranks are 1-based over the FULL scored population; users
//!     without an in-window scored best do not appear (no zero rows — the
//!     Phase 29 rule). The FULL board is returned (no cap — the
//!     participant pool is bounded by the contest's visibility + window;
//!     the leaderboard's top N exists for the global board's scale).
//!   * STATE + THE AUTO-FINISH DECISION (the spec leaves worker vs lazy to
//!     the implementation — LAZY COMPUTE chosen): the standings report
//!     `live` while the window has not ended and `final` after — computed
//!     AT READ TIME (now vs `ends_at` + the status). NO worker job flips
//!     the status and NO read-time write happens: a published contest past
//!     its window stays `published` (the lifecycle record — the manual
//!     finish remains available, the Phase 31 semantics carry over) while
//!     the board reports FINAL. Rationale: the worker is a pure queue
//!     consumer (no scheduler to hang a sweep on); the standings are
//!     computed live anyway, so finality is a read-time function of
//!     (status, now, ends_at) — flipping a column would add no information
//!     and a read-side write would be surprising + race-prone; and a
//!     manager's cancel-after-window-end stays possible (an auto-flip to
//!     `finished` would make the terminal-after-window cancel impossible).
//!     `draft` answers an EMPTY board (state per the rule; no submission
//!     can be tagged before publication); `finished`/`cancelled` report
//!     `final` (terminal — the board is the frozen record).
//!   * VISIBILITY: per the contest's visibility (the Phase 31 rule) —
//!     public → everyone (best-effort auth); private → creator/admin only
//!     (404 for others — existence hidden). The board leaks nothing the
//!     contest page already shows (scores/titles/handles — the public
//!     surface; the key-set pins in the phase-32 tests).
//!   * OPT-OUT (the Phase 29 pattern, extended to the contest board): a
//!     public contest's standings ARE a public board, so
//!     `leaderboard_opt_out` is honored — opted-out rows are excluded from
//!     other callers' entries; the SELF view (the caller always sees their
//!     own row, flagged `is_you`, + the `you` object) and the ADMIN view
//!     ("admins see everyone") apply exactly as on the leaderboards. Ranks
//!     never move (computed over the full population) and `participants`
//!     counts the full population too. The rule applies to private
//!     contests too (the conservative reading: the opt-out promise covers
//!     every board the app renders — a participant's opt-out is honored
//!     even on their creator's private board; the self/admin exceptions
//!     still apply).
//!   * HIDDEN-SUBTASK RULE: the board carries scores/titles/handles only
//!     (public per the contest's visibility) — no hidden inputs/expected
//!     outputs ride any standings DTO (the phase-32 tests pin the key
//!     sets + run the recursive leak scan).
//!
//! ## MUTATION GUARDS (Phase 32 — the F1 carry-over from the Phase 31
//! review)
//!
//! The three contest-mutation writes (`update_contest` /
//! `add_contest_problem` / `remove_contest_problem`) are STATUS-GUARDED:
//! each carries `AND status = <the loaded status>` (the transitions'
//! race-safe shape) and maps `rows_affected() == 0` to the existing
//! "the contest state changed concurrently — reload and retry" 409. A
//! concurrent publish/finish/cancel landing between a mutation's
//! load-check and its write can no longer let a window edit touch a
//! now-published contest or an edit touch a terminal one. For the
//! contest_problems writes (INSERT/DELETE) the guard re-checks the
//! CONTEST's status at write time (the problem row itself carries no
//! status); the residual race is narrowed to the load→snapshot window and
//! is the same point-in-time class the repo documents for tagging (the
//! aggregate filters at compute time regardless). The phase-32 tests pin
//! the guard deterministically (a lock-held uncommitted publish blocks
//! the racing window edit → 409 + the window unchanged).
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
    AddContestProblemRequest, ContestDetail, ContestProblem, ContestStandingsBest,
    ContestStandingsEntry, ContestStandingsProblem, ContestStandingsResponse,
    ContestStandingsState, ContestStandingsYou, ContestStatus, ContestSummary, ContestVisibility,
    ContestWindowState, ContestYourParticipation, CreateContestRequest, Role, StatementContestRef,
    UpdateContestRequest,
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

    // The F1 race-safe write (Phase 32 carry-over): the UPDATE is guarded
    // on the LOADED status — a concurrent lifecycle transition (publish/
    // finish/cancel) landing between the load-check above and this write
    // makes rows_affected 0 → the same "state changed concurrently" 409 the
    // transitions use. Without the guard, a window edit loaded as draft
    // could touch a now-published contest (or an edit touch a terminal one).
    let updated = sqlx::query(
        "UPDATE contests SET title = $2, description_md = $3, starts_at = $4, ends_at = $5, \
                             visibility = $6
          WHERE id = $1 AND status = $7",
    )
    .bind(row.id)
    .bind(&title)
    .bind(&description)
    .bind(starts_at)
    .bind(ends_at)
    .bind(visibility)
    .bind(row.status)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    if updated.rows_affected() == 0 {
        // A concurrent transition won the race — re-read and 409.
        return Err(ApiError::Conflict(
            "the contest state changed concurrently — reload and retry".to_string(),
        ));
    }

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

    // The F1 race-safe write (Phase 32 carry-over): the INSERT is guarded
    // on the contest STILL being at the LOADED status (draft — the rule
    // above) AT WRITE TIME. A concurrent publish/finish/cancel landing
    // between the load-check and this INSERT is blocked by the guard (the
    // snapshot reads the committed status; a transition that committed
    // before the INSERT's snapshot is seen). rows_affected 0 is then
    // EITHER the guard (state changed concurrently → the transitions' 409)
    // OR the UNIQUE backstop (a duplicate) — the re-read below tells them
    // apart so each keeps its honest message.
    let inserted = sqlx::query(
        "WITH guard AS (SELECT 1 FROM contests WHERE id = $1 AND status = $4)
         INSERT INTO contest_problems (contest_id, statement_id, position)
         SELECT $1, $2, $3 FROM guard
         ON CONFLICT (contest_id, statement_id) DO NOTHING",
    )
    .bind(row.id)
    .bind(payload.statement_id)
    .bind(position)
    .bind(row.status)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    if inserted.rows_affected() == 0 {
        // Guard vs UNIQUE backstop — the status re-read decides which 409.
        let current_status =
            sqlx::query_scalar::<_, ContestStatus>("SELECT status FROM contests WHERE id = $1")
                .bind(row.id)
                .fetch_one(&state.pool)
                .await
                .map_err(ApiError::internal)?;
        if current_status != row.status {
            return Err(ApiError::Conflict(
                "the contest state changed concurrently — reload and retry".to_string(),
            ));
        }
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

    // The F1 race-safe write (Phase 32 carry-over): the DELETE is guarded
    // on the contest STILL being at the LOADED status (draft) AT WRITE
    // TIME — a concurrent publish/finish/cancel landing between the
    // load-check and this DELETE is blocked (the same narrowed race window
    // as the add guard; documented in the module docs). rows_affected 0 is
    // EITHER the guard (state changed concurrently → the transitions' 409)
    // OR the item is simply missing (the existing 404) — the re-read below
    // tells them apart.
    let deleted = sqlx::query(
        "DELETE FROM contest_problems
          WHERE contest_id = $1 AND statement_id = $2
            AND EXISTS (SELECT 1 FROM contests WHERE id = $1 AND status = $3)",
    )
    .bind(row.id)
    .bind(statement_id)
    .bind(row.status)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    if deleted.rows_affected() == 0 {
        // Guard vs missing item — the status re-read decides which error.
        let current_status =
            sqlx::query_scalar::<_, ContestStatus>("SELECT status FROM contests WHERE id = $1")
                .bind(row.id)
                .fetch_one(&state.pool)
                .await
                .map_err(ApiError::internal)?;
        if current_status != row.status {
            return Err(ApiError::Conflict(
                "the contest state changed concurrently — reload and retry".to_string(),
            ));
        }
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

// ---------------------------------------------------------------- standings
// (Phase 32 — the module docs' STANDINGS section documents the
// aggregation, the tie-breaks, the opt-out rule and the auto-finish
// decision; the SQL below is that contract.)

/// The standings aggregation (the Phase 30 `SUMMARY_PROBLEMS_SELECT`
/// template, adapted to the contest window — see the module docs):
///
///   * `contest_submissions` — the contest-tagged submissions INSIDE the
///     CLOSED window (`starts_at <= submitted_at <= ends_at` — the tagging
///     validation's interval; the tagging-race out-of-window tags are
///     excluded HERE, at compute time), restricted to the contest's
///     VISIBLE problems (published + open — the takedown rule), each
///     scored by its LATEST judge run's aggregate (the results page's
///     rule; `jr.id DESC` breaks a created_at tie — the higher id is the
///     later insert).
///   * `problem_bests` — per (user, problem): the highest aggregate, ties
///     keeping the EARLIEST submission (`submitted_at ASC`, then
///     `submission_id ASC` — fully deterministic); submissions whose
///     latest run never scored (NULL aggregate) never raise a best.
///   * `user_totals` — `total` = the SUM of the per-problem bests;
///     `first_best` = the EARLIEST best time (the tie-break key);
///     `problems_scored` counts the bests.
///   * `ranked_users` — the board order: total DESC → first_best ASC →
///     handle ASC (the Phase 29 global-board semantics), 1-based ranks
///     over the FULL scored population (opt-out never moves ranks).
///
/// Binds: `$1` contest_id, `$2` starts_at, `$3` ends_at (the window).
const STANDINGS_AGG: &str = "
    WITH contest_submissions AS (
        SELECT sub.id AS submission_id,
               sub.user_id,
               sub.statement_id,
               sub.created_at AS submitted_at,
               (SELECT jr.aggregate_score FROM judge_runs jr
                 WHERE jr.submission_id = sub.id
                 ORDER BY jr.created_at DESC, jr.id DESC LIMIT 1) AS score
        FROM submissions sub
        JOIN contest_problems cp
          ON cp.contest_id = sub.contest_id AND cp.statement_id = sub.statement_id
        JOIN statements s
          ON s.id = sub.statement_id
         AND s.status = 'published' AND s.closed_at IS NULL
        WHERE sub.contest_id = $1
          AND sub.created_at >= $2
          AND sub.created_at <= $3
    ),
    problem_bests AS (
        SELECT ranked.user_id, ranked.statement_id, ranked.score, ranked.submitted_at
        FROM (
            SELECT cs.user_id, cs.statement_id, cs.submission_id,
                   cs.score, cs.submitted_at,
                   ROW_NUMBER() OVER (
                       PARTITION BY cs.user_id, cs.statement_id
                       ORDER BY cs.score DESC NULLS LAST,
                                cs.submitted_at ASC,
                                cs.submission_id ASC
                   ) AS rn
            FROM contest_submissions cs
        ) ranked
        WHERE ranked.rn = 1 AND ranked.score IS NOT NULL
    ),
    user_totals AS (
        SELECT pb.user_id,
               SUM(pb.score) AS total,
               MIN(pb.submitted_at) AS first_best,
               COUNT(*)::bigint AS problems_scored
        FROM problem_bests pb
        GROUP BY pb.user_id
    ),
    ranked_users AS (
        SELECT ut.user_id, u.handle, u.role, u.leaderboard_opt_out,
               ut.total, ut.first_best, ut.problems_scored,
               ROW_NUMBER() OVER (
                   ORDER BY ut.total DESC, ut.first_best ASC, u.handle ASC
               ) AS rank
        FROM user_totals ut
        JOIN users u ON u.id = ut.user_id
    )
";

/// The board row — one row per (user, problem-best) pair (the user data
/// repeats per best row; [`assemble_entries`] groups it). `user_id` rides
/// the row for the `is_you` comparison ONLY — it never reaches the
/// response (the DTOs are built explicitly — the Phase 29 leak rule).
#[derive(sqlx::FromRow)]
struct StandingsBoardRow {
    rank: i64,
    user_id: Uuid,
    handle: String,
    role: Role,
    total: f64,
    first_best: DateTime<Utc>,
    best_statement_id: Option<Uuid>,
    best_score: Option<f64>,
    best_achieved_at: Option<DateTime<Utc>>,
}

/// Group the board rows (ordered by rank, then statement_id — every user's
/// bests are contiguous) into the entry DTOs.
fn assemble_entries(
    rows: Vec<StandingsBoardRow>,
    caller: Option<&AuthUser>,
) -> Vec<ContestStandingsEntry> {
    use std::collections::HashMap;
    let mut entries: Vec<ContestStandingsEntry> = Vec::new();
    let mut index_by_user: HashMap<Uuid, usize> = HashMap::new();
    for row in rows {
        let idx = match index_by_user.get(&row.user_id) {
            Some(i) => *i,
            None => {
                entries.push(ContestStandingsEntry {
                    rank: row.rank,
                    handle: row.handle.clone(),
                    role: row.role,
                    total: row.total,
                    first_best: row.first_best,
                    problems: Vec::new(),
                    is_you: caller.is_some_and(|c| c.id() == row.user_id),
                });
                let idx = entries.len() - 1;
                index_by_user.insert(row.user_id, idx);
                idx
            }
        };
        if let (Some(statement_id), Some(score), Some(achieved_at)) =
            (row.best_statement_id, row.best_score, row.best_achieved_at)
        {
            entries[idx].problems.push(ContestStandingsBest {
                statement_id,
                best_score: score,
                achieved_at,
            });
        }
    }
    entries
}

/// The standings' lifecycle state — computed LAZILY at read time (the
/// auto-finish decision — the module docs): `final` when the window has
/// ended or the contest is terminal (finished/cancelled — no new tags can
/// arrive); `live` otherwise (a published contest whose window has not
/// opened yet is `live` too — the board is simply empty until it opens).
fn standings_state(status: ContestStatus, ends_at: DateTime<Utc>) -> ContestStandingsState {
    match status {
        ContestStatus::Finished | ContestStatus::Cancelled => ContestStandingsState::Final,
        _ if Utc::now() > ends_at => ContestStandingsState::Final,
        _ => ContestStandingsState::Live,
    }
}

/// GET /api/contests/{slug}/standings — the contest standings (Phase 32 —
/// computed LIVE over the window; see the module docs' STANDINGS section
/// for the aggregation, the tie-breaks, the opt-out rule and the
/// auto-finish decision). Best-effort auth (the board is public per the
/// contest's visibility); private contests 404 for non-managers (the
/// Phase 31 rule — existence hidden).
pub async fn get_contest_standings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<ContestStandingsResponse>, ApiError> {
    let caller = AuthUser::optional_from_headers(&state, &headers).await;
    let row = load_contest(&state, caller.as_ref(), &slug).await?;
    ensure_visible(&row)?;

    let standings_state = standings_state(row.status, row.ends_at);

    // A draft has no board: no submission can be tagged before publication
    // (the tagging validation requires published + inside the window) —
    // the board arrives with the publish (documented in the module docs).
    if row.status == ContestStatus::Draft {
        return Ok(Json(ContestStandingsResponse {
            state: standings_state,
            problems: Vec::new(),
            entries: Vec::new(),
            you: None,
            participants: 0,
        }));
    }

    // The problem COLUMNS — the contest's VISIBLE problems (the same
    // item-visibility rule + order as the detail's problem list).
    let problem_rows = sqlx::query_as::<_, (Uuid, String, String, i32)>(
        "SELECT cp.statement_id, s.slug, s.title, cp.position
         FROM contest_problems cp
         JOIN statements s ON s.id = cp.statement_id
         WHERE cp.contest_id = $1 AND s.status = 'published' AND s.closed_at IS NULL
         ORDER BY cp.position ASC, cp.id ASC",
    )
    .bind(row.id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let problems: Vec<ContestStandingsProblem> = problem_rows
        .into_iter()
        .map(
            |(statement_id, statement_slug, statement_title, position)| ContestStandingsProblem {
                statement_id,
                statement_slug,
                statement_title,
                position,
            },
        )
        .collect();

    // The board rows — $4 (nullable) the caller's id + $5 the admin flag
    // drive the opt-out display predicate (the Phase 29 visibility rule:
    // opted-out rows render ONLY to the caller themselves or admins).
    let (caller_id, is_admin) = match &caller {
        Some(c) => (Some(c.id()), is_admin(c)),
        None => (None, false),
    };
    let board_rows = sqlx::query_as::<_, StandingsBoardRow>(&format!(
        "{STANDINGS_AGG}
         SELECT ru.rank, ru.user_id, ru.handle, ru.role, ru.total, ru.first_best,
                pb.statement_id AS best_statement_id, pb.score AS best_score,
                pb.submitted_at AS best_achieved_at
         FROM ranked_users ru
         LEFT JOIN problem_bests pb ON pb.user_id = ru.user_id
         WHERE NOT ru.leaderboard_opt_out OR ru.user_id = $4 OR $5
         ORDER BY ru.rank ASC, pb.statement_id ASC"
    ))
    .bind(row.id)
    .bind(row.starts_at)
    .bind(row.ends_at)
    .bind(caller_id)
    .bind(is_admin)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let entries = assemble_entries(board_rows, caller.as_ref());

    // The caller's standing (the Phase 29 pattern — same population, same
    // order; skipped for anonymous callers). NO visibility filter: the
    // SELF view always shows the caller's own row (even when opted out).
    let you = match &caller {
        Some(caller) => sqlx::query_as::<_, (i64, f64, i64)>(&format!(
            "{STANDINGS_AGG}
                 SELECT ru.rank, ru.total, ru.problems_scored
                 FROM ranked_users ru
                 WHERE ru.user_id = $4"
        ))
        .bind(row.id)
        .bind(row.starts_at)
        .bind(row.ends_at)
        .bind(caller.id())
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .map(|(rank, total, problems_scored)| ContestStandingsYou {
            rank,
            total,
            problems_scored,
            opted_out: caller.0.leaderboard_opt_out,
        }),
        None => None,
    };

    // The rank population — every user with at least one in-window scored
    // best (opt-out does NOT change it — the Phase 29 rule).
    let participants: i64 = sqlx::query_scalar(&format!(
        "{STANDINGS_AGG} SELECT COUNT(*)::bigint FROM user_totals"
    ))
    .bind(row.id)
    .bind(row.starts_at)
    .bind(row.ends_at)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    Ok(Json(ContestStandingsResponse {
        state: standings_state,
        problems,
        entries,
        you,
        participants,
    }))
}
