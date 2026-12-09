//! Statement handlers: browse (public) + authoring (owner-only).
//!
//! Public responses are built explicitly from the public DTOs — hidden
//! subtasks, evaluator sources and reference solutions are never included.
//! Author views include everything and are owner-only; the slug that
//! identifies a statement is never guessable enough to be safe anyway, and
//! a non-owner receives the same 404 as a missing statement.
//!
//! Lifecycle (Phase 18): draft → published → closed. **Closed is NOT a
//! `status` value** — it is represented by `statements.closed_at IS NOT NULL`
//! (the columns were planted inert by migration 0007; no migration is
//! needed). A closed statement was published when it was closed, so it keeps
//! `status = 'published'` and the close fields carry the moderation state.
//! Closed statements vanish from the public surfaces (browse, public detail,
//! new submissions, reference solutions) while the OWNER keeps access
//! (author views, results, and the public detail served owner-only).

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::models::{
    AuthorStatement, ComparisonType, CreateStatementRequest, CurationStatus, FileEntry, IoMode,
    Language, PublicExampleSubtask, ReferenceSolution, StatementCategory, StatementDetail,
    StatementStatus, StatementSummary, SubtaskAuthor, TagRef,
};
use crate::pagination::{Page, Pagination};
use crate::rate_limit;
use crate::state::AppState;
use crate::validation;

// ---------------------------------------------------------------- row types

#[derive(sqlx::FromRow)]
struct StatementRow {
    id: Uuid,
    slug: String,
    title: String,
    statement_md: String,
    language: Language,
    io_mode: IoMode,
    category: StatementCategory,
    curation_status: CurationStatus,
    status: StatementStatus,
    author_id: Uuid,
    /// Decoded as a plain Value; converted to Vec<ReferenceSolution> once.
    reference_solutions: Value,
    /// Phase 23: the author's test-generator program + optional JSON args
    /// (author-only data — the generator is problem-setting tooling).
    generator_source: Option<String>,
    generator_args: Option<Value>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    author_handle: String,
    /// Phase 18 close lifecycle: `closed_at IS NOT NULL` means closed (the
    /// statement keeps its `status` value — see the module docs).
    closed_at: Option<DateTime<Utc>>,
    closed_reason: Option<String>,
    /// Phase 28: the author-set difficulty (1..=5; null = unset).
    difficulty: Option<i16>,
    /// Phase 28: the statement's tags (jsonb array of `{name, slug}`,
    /// ordered by name — the correlated subquery in DETAIL_SELECT).
    tags: SqlxJson<Vec<TagRef>>,
}

#[derive(sqlx::FromRow)]
pub(crate) struct SummaryRow {
    pub slug: String,
    pub title: String,
    pub language: Language,
    pub io_mode: IoMode,
    pub category: StatementCategory,
    pub curation_status: CurationStatus,
    pub status: StatementStatus,
    pub author_handle: String,
    pub created_at: DateTime<Utc>,
    pub hidden_subtask_count: i64,
    pub closed_at: Option<DateTime<Utc>>,
    /// Phase 28: the author-set difficulty (1..=5; null = unset).
    pub difficulty: Option<i16>,
    /// Phase 28: the statement's tags (jsonb array of `{name, slug}`,
    /// ordered by name — the correlated subquery in SUMMARY_COLUMNS).
    pub tags: SqlxJson<Vec<TagRef>>,
}

#[derive(sqlx::FromRow)]
struct SubtaskRow {
    position: i32,
    weight: f64,
    is_example: bool,
    hidden: bool,
    io_mode: Option<IoMode>,
    input_text: Option<String>,
    input_files: Option<SqlxJson<Vec<FileEntry>>>,
    expected_output: Option<String>,
    expected_files: Option<SqlxJson<Vec<FileEntry>>>,
    time_target_ms: i32,
    time_limit_ms: i32,
    memory_limit_mb: i32,
    comparison: ComparisonType,
    tolerance: Option<f64>,
    evaluator_source: Option<String>,
    evaluator_args: Option<Value>,
}

// ---------------------------------------------------------------- queries

// Phase 28 TAGS SUBQUERY (inlined in BOTH [`SUMMARY_COLUMNS`] and
// [`DETAIL_SELECT`] below — `concat!` cannot interpolate a const, and the
// two must not drift, so each carries a copy with this note):
//
//   (SELECT COALESCE(jsonb_agg(jsonb_build_object('name', t.name, 'slug', t.slug)
//        ORDER BY t.name), '[]'::jsonb)
//      FROM statement_tags stg JOIN tags t ON t.id = stg.tag_id
//      WHERE stg.statement_id = s.id) AS tags
//
// A jsonb array of `{name, slug}` ordered by name (`[]` when untagged) —
// decoded as `SqlxJson<Vec<TagRef>>` by the row structs.

/// The public summary column list (the SELECT clause only — no FROM). The
/// browse, favourites and collection-items surfaces ALL build on this
/// (Phase 26), so a statement's public card never drifts between them —
/// one column list, every public surface. Phase 28: `difficulty` + the
/// tags subquery (see the note above) ride it too — every card surface
/// carries the metadata.
pub(crate) const SUMMARY_COLUMNS: &str = "
    SELECT s.slug, s.title, s.language, s.io_mode, s.category, s.curation_status, s.status,
           u.handle AS author_handle, s.created_at, s.closed_at, s.difficulty,
           (SELECT COUNT(*)::bigint FROM subtasks st WHERE st.statement_id = s.id AND st.hidden AND st.is_current) AS hidden_subtask_count,
           (SELECT COALESCE(jsonb_agg(jsonb_build_object('name', t.name, 'slug', t.slug) ORDER BY t.name), '[]'::jsonb)
              FROM statement_tags stg JOIN tags t ON t.id = stg.tag_id
             WHERE stg.statement_id = s.id) AS tags
";

/// The browse summary query: [`SUMMARY_COLUMNS`] + the statements/users
/// join. A runtime helper (not a `concat!` const) because the column list
/// is shared with the favourites/collection surfaces, which append their
/// own FROM/JOIN clauses to [`SUMMARY_COLUMNS`] directly.
pub(crate) fn summary_select() -> String {
    format!(
        "{SUMMARY_COLUMNS}
    FROM statements s
    JOIN users u ON u.id = s.author_id
"
    )
}

const DETAIL_SELECT: &str = "
    SELECT s.id, s.slug, s.title, s.statement_md, s.language, s.io_mode, s.category,
           s.curation_status, s.status, s.author_id, s.reference_solutions,
           s.generator_source, s.generator_args,
           s.created_at, s.updated_at, u.handle AS author_handle,
           s.closed_at, s.closed_reason, s.difficulty,
           (SELECT COALESCE(jsonb_agg(jsonb_build_object('name', t.name, 'slug', t.slug) ORDER BY t.name), '[]'::jsonb)
              FROM statement_tags stg JOIN tags t ON t.id = stg.tag_id
             WHERE stg.statement_id = s.id) AS tags
    FROM statements s
    JOIN users u ON u.id = s.author_id
";

// Phase 17: every subtask read filters `is_current = TRUE` — superseded rows
// (from earlier edits) survive in the table for judge history, but are never
// exposed. The exception is the results path (`submissions.rs`), which joins
// subtasks to read the POSITION recorded with an old result; that join must
// NOT filter, or superseded results would lose their positions.
const SUBTASK_SELECT: &str = "
    SELECT position, weight, is_example, hidden, io_mode, input_text, input_files,
           expected_output, expected_files, time_target_ms, time_limit_ms, memory_limit_mb,
           comparison, tolerance, evaluator_source, evaluator_args
    FROM subtasks
    WHERE is_current = TRUE
";

// ---------------------------------------------------------------- helpers

/// Reject the caller unless they are the owner of the statement.
async fn load_own_statement(
    state: &AppState,
    caller: &AuthUser,
    slug: &str,
) -> Result<StatementRow, ApiError> {
    sqlx::query_as::<_, StatementRow>(&format!(
        "{DETAIL_SELECT} WHERE s.slug = $1 AND s.author_id = $2"
    ))
    .bind(slug)
    .bind(caller.id())
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))
}

async fn load_subtasks(state: &AppState, statement_id: Uuid) -> Result<Vec<SubtaskRow>, ApiError> {
    sqlx::query_as::<_, SubtaskRow>(&format!(
        "{SUBTASK_SELECT} AND statement_id = $1 ORDER BY position ASC"
    ))
    .bind(statement_id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)
}

fn reference_solutions_of(row: &StatementRow) -> Result<Vec<ReferenceSolution>, ApiError> {
    serde_json::from_value::<Vec<ReferenceSolution>>(row.reference_solutions.clone())
        .map_err(ApiError::internal)
}

pub(crate) fn summary_dto(row: &SummaryRow) -> StatementSummary {
    StatementSummary {
        slug: row.slug.clone(),
        title: row.title.clone(),
        language: row.language,
        io_mode: row.io_mode,
        category: row.category,
        curation_status: row.curation_status,
        status: row.status,
        author_handle: row.author_handle.clone(),
        created_at: row.created_at,
        hidden_subtask_count: row.hidden_subtask_count,
        closed_at: row.closed_at,
        tags: row.tags.0.clone(),
        difficulty: row.difficulty,
    }
}

fn author_dto(row: &StatementRow, subtasks: Vec<SubtaskRow>) -> Result<AuthorStatement, ApiError> {
    let subtasks: Vec<SubtaskAuthor> = subtasks
        .into_iter()
        .map(|s| SubtaskAuthor {
            position: s.position,
            weight: s.weight,
            is_example: s.is_example,
            hidden: s.hidden,
            io_mode: s.io_mode,
            input_text: s.input_text,
            input_files: s.input_files.map(|j| j.0),
            expected_output: s.expected_output,
            expected_files: s.expected_files.map(|j| j.0),
            time_target_ms: s.time_target_ms,
            time_limit_ms: s.time_limit_ms,
            memory_limit_mb: s.memory_limit_mb,
            comparison: s.comparison,
            tolerance: s.tolerance,
            evaluator_source: s.evaluator_source,
            evaluator_args: s.evaluator_args,
        })
        .collect();
    Ok(AuthorStatement {
        id: row.id,
        slug: row.slug.clone(),
        title: row.title.clone(),
        statement_md: row.statement_md.clone(),
        language: row.language,
        io_mode: row.io_mode,
        category: row.category,
        curation_status: row.curation_status,
        status: row.status,
        author_id: row.author_id,
        author_handle: row.author_handle.clone(),
        reference_solutions: reference_solutions_of(row)?,
        generator_source: row.generator_source.clone(),
        generator_args: row.generator_args.clone(),
        created_at: row.created_at,
        updated_at: row.updated_at,
        subtasks,
        closed_at: row.closed_at,
        closed_reason: row.closed_reason.clone(),
        tags: row.tags.0.clone(),
        difficulty: row.difficulty,
    })
}

async fn author_view(state: &AppState, row: &StatementRow) -> Result<AuthorStatement, ApiError> {
    let subtasks = load_subtasks(state, row.id).await?;
    author_dto(row, subtasks)
}

/// Resolve the (explicit or auto-generated) slug for a new statement.
async fn resolve_slug(
    state: &AppState,
    validated: &validation::ValidatedStatement,
) -> Result<String, ApiError> {
    match &validated.slug {
        Some(slug) => {
            let taken: Option<(String,)> =
                sqlx::query_as("SELECT slug FROM statements WHERE slug = $1")
                    .bind(slug)
                    .fetch_optional(&state.pool)
                    .await
                    .map_err(ApiError::internal)?;
            if taken.is_some() {
                return Err(ApiError::Conflict("slug already in use".to_string()));
            }
            Ok(slug.clone())
        }
        None => {
            let base = validation::generate_slug(&validated.title);
            let mut candidate = base.clone();
            let mut n = 2;
            loop {
                let taken: Option<(String,)> =
                    sqlx::query_as("SELECT slug FROM statements WHERE slug = $1")
                        .bind(&candidate)
                        .fetch_optional(&state.pool)
                        .await
                        .map_err(ApiError::internal)?;
                if taken.is_none() {
                    return Ok(candidate);
                }
                candidate = format!("{base}-{n}");
                n += 1;
                if n > 500 {
                    // Pathological case; the explicit-slug path makes this
                    // rare in practice.
                    return Err(ApiError::Internal("slug generation exhausted".to_string()));
                }
            }
        }
    }
}

fn hidden_of(is_example: bool) -> bool {
    !is_example
}

// ---------------------------------------------------------------- handlers

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub category: Option<StatementCategory>,
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub per_page: Option<i64>,
}

/// Phase 22: query parameters of the PUBLIC browse list — the existing
/// `category` + pagination plus the search/filter/sort trio. Distinct from
/// [`ListQuery`] (the author list keeps its exact old surface).
#[derive(Debug, Deserialize)]
pub struct BrowseQuery {
    #[serde(default)]
    pub category: Option<StatementCategory>,
    /// Title search (case-insensitive ILIKE, meta-characters escaped).
    /// Absent, empty or whitespace-only = no filter. See [`MAX_Q_LEN`].
    #[serde(default)]
    pub q: Option<String>,
    /// Language filter — validated against the language enum
    /// (python|cpp|java|rust|c|go, case-insensitive). Absent = all.
    #[serde(default)]
    pub language: Option<String>,
    /// Sort whitelist: `newest` (default) | `oldest` | `title`.
    #[serde(default)]
    pub sort: Option<String>,
    /// Phase 26: restrict to the CALLER's favourites (`true` only —
    /// `false`/absent = no filter). Meaningful for authenticated users;
    /// for ANONYMOUS callers the filter yields an EMPTY page (documented
    /// decision — a shared URL must never 500/400-loop the public browse
    /// page; the UI hints at sign-in instead). Invalid values are a 400
    /// (the same strictness as `language`/`sort`).
    #[serde(default)]
    pub favourited: Option<String>,
    /// Phase 28: tag filter — a tag SLUG (the `/tags/{slug}` route key;
    /// documented decision: slugs only, names are NOT accepted — the
    /// route key is the deterministic identifier and every UI control
    /// writes slugs). Absent/empty = no filter; an UNKNOWN slug yields an
    /// EMPTY page (the Phase 26 favourites-anonymous precedent — a
    /// shared URL must never 400-loop the public browse page).
    #[serde(default)]
    pub tag: Option<String>,
    /// Phase 28: difficulty filter — a single digit 1..=5 (the spec's
    /// scale). Absent/empty = no filter; anything else is a clear 400
    /// (the same strictness as `language`/`sort`/`favourited`).
    #[serde(default)]
    pub difficulty: Option<String>,
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub per_page: Option<i64>,
}

/// Maximum length of the `q` search term (Phase 22, documented decision):
/// longer terms are TRUNCATED to this many characters, never rejected —
/// search is a best-effort UX affordance, a shared/bookmarked URL must not
/// 400, and the cap bounds the ILIKE cost. (Truncation keeps the FIRST 200
/// characters, so a pasted long query still matches on its prefix.)
const MAX_Q_LEN: usize = 200;

/// The browse sort whitelist (Phase 22; Phase 28 added `difficulty`).
/// `newest` is the default and the historical order — the Phase 18 e2e +
/// lifecycle specs assume newest-first page-1 placement, so the default
/// must not drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BrowseSort {
    Newest,
    Oldest,
    Title,
    /// Phase 28: difficulty ascending (easiest first), UNSET LAST
    /// (`NULLS LAST` — an unrated statement never jumps the queue), then
    /// newest-first within a difficulty.
    Difficulty,
}

impl BrowseSort {
    fn order_by(self) -> &'static str {
        match self {
            BrowseSort::Newest => "s.created_at DESC, s.id DESC",
            BrowseSort::Oldest => "s.created_at ASC, s.id ASC",
            // Case-insensitive title order; `id` keeps it deterministic for
            // equal titles.
            BrowseSort::Title => "lower(s.title) ASC, s.id ASC",
            BrowseSort::Difficulty => "s.difficulty ASC NULLS LAST, s.created_at DESC, s.id DESC",
        }
    }
}

/// Trim + normalize the `q` term: whitespace-only (or absent) means "no
/// filter"; longer terms are truncated to [`MAX_Q_LEN`] characters.
fn parse_q(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(MAX_Q_LEN).collect())
}

/// Validate the `?language=` filter against the language enum. Case-
/// insensitive (mirrors the admin `?status=` filter style); absent or
/// whitespace-only = no filter; anything else is a clear 400.
fn parse_language_filter(raw: Option<&str>) -> Result<Option<Language>, ApiError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let language = match raw.to_ascii_lowercase().as_str() {
        "python" => Language::Python,
        "cpp" => Language::Cpp,
        "java" => Language::Java,
        "rust" => Language::Rust,
        "c" => Language::C,
        "go" => Language::Go,
        _ => {
            return Err(ApiError::BadRequest(format!(
                "invalid language filter: {raw} (expected python|cpp|java|rust|c|go)"
            )))
        }
    };
    Ok(Some(language))
}

/// Validate the `?sort=` whitelist. Absent or whitespace-only keeps the
/// DEFAULT (`newest` — the historical order); anything else is a clear 400.
fn parse_sort(raw: Option<&str>) -> Result<BrowseSort, ApiError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(BrowseSort::Newest);
    };
    match raw.to_ascii_lowercase().as_str() {
        "newest" => Ok(BrowseSort::Newest),
        "oldest" => Ok(BrowseSort::Oldest),
        "title" => Ok(BrowseSort::Title),
        // Phase 28: the difficulty sort (the spec's "browse filter/sort").
        "difficulty" => Ok(BrowseSort::Difficulty),
        _ => Err(ApiError::BadRequest(format!(
            "invalid sort: {raw} (expected newest|oldest|title|difficulty)"
        ))),
    }
}

/// Validate the `?difficulty=` filter (Phase 28). Absent, empty or
/// whitespace-only = no filter; a single digit 1..=5 = the filter;
/// anything else is a clear 400 (the same strictness as language/sort —
/// the browse page is the forgiving consumer and converges crafted values
/// before they ever reach the API).
fn parse_difficulty_filter(raw: Option<&str>) -> Result<Option<i16>, ApiError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    // A single ASCII digit only — "01"/"3.0"/garbage are 400s.
    let mut chars = raw.chars();
    let Some(c) = chars.next() else {
        return Err(ApiError::BadRequest(
            "invalid difficulty filter (expected 1-5)".to_string(),
        ));
    };
    if chars.next().is_some() || !c.is_ascii_digit() {
        return Err(ApiError::BadRequest(
            "invalid difficulty filter (expected 1-5)".to_string(),
        ));
    }
    let value = c as i16 - '0' as i16;
    if !(1..=5).contains(&value) {
        return Err(ApiError::BadRequest(
            "invalid difficulty filter (expected 1-5)".to_string(),
        ));
    }
    Ok(Some(value))
}

/// The resolved state of the `?tag=` filter (Phase 28). The slug is
/// resolved to its tag id; an unknown slug is a distinct state so the
/// handler can answer the documented EMPTY page (the Phase 26
/// favourites-anonymous precedent — a shared URL must never 400-loop the
/// public browse page) instead of erroring or silently dropping the
/// filter.
enum TagFilter {
    /// Absent/empty — no filter.
    None,
    /// A syntactically fine slug that no tag carries — empty page.
    Unknown,
    /// A known slug — restrict to its statements.
    Known(Uuid),
}

/// Resolve the `?tag=` slug to a tag id (documented decision: SLUGS only —
/// the `/tags/{slug}` route key; names are not accepted).
async fn parse_tag_filter(state: &AppState, raw: Option<&str>) -> Result<TagFilter, ApiError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(TagFilter::None);
    };
    let id = sqlx::query_scalar::<_, Uuid>("SELECT id FROM tags WHERE slug = $1")
        .bind(raw)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    Ok(match id {
        Some(id) => TagFilter::Known(id),
        None => TagFilter::Unknown,
    })
}

/// Validate the `?favourited=` filter (Phase 26). Absent, empty or
/// `false` = no filter; `true` = restrict to the caller's favourites;
/// anything else is a clear 400 (the same strictness as language/sort —
/// the browse page is the forgiving consumer: its UI only ever writes
/// `true`, and an anonymous visitor with a crafted URL gets the documented
/// empty page instead of an error).
fn parse_favourited_filter(raw: Option<&str>) -> Result<bool, ApiError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(false);
    };
    match raw.to_ascii_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(ApiError::BadRequest(
            "invalid favourited filter (expected true|false)".to_string(),
        )),
    }
}

/// GET /api/statements — public browse list of published statements.
///
/// Phase 18: closed statements are excluded — a takedown removes the
/// statement from the public surface entirely (the owner still sees it in
/// their author list, with the closed indication).
///
/// Phase 22: `?q=` (title ILIKE, escaped via [`crate::search`]), `?language=`
/// (enum-validated) and `?sort=` (newest|oldest|title whitelist) combine
/// with the tab (`category`) and pagination params. The response shape is
/// unchanged (`Page<StatementSummary>` — browse stays file-free, the Phase
/// 21 handoff) and the visibility rules are untouched: drafts, unpublished
/// and closed statements never match, whatever the filters say.
///
/// Phase 26: `?favourited=true` restricts the list to the CALLER's
/// favourites. The endpoint authenticates BEST-EFFORT for this filter only
/// (the Phase 18 `optional_from_headers` pattern): an anonymous caller with
/// the filter gets an EMPTY page (documented decision — a shared/crafted URL
/// must not error the public browse page; the UI shows a sign-in hint
/// instead), while an authenticated caller's favourites combine with every
/// other filter. `favourited=false`/absent = no filter; invalid values 400.
///
/// Phase 28: `?tag=` (a tag SLUG — the `/tags/{slug}` route key; an unknown
/// slug answers the documented EMPTY page, the favourites-anonymous
/// precedent) and `?difficulty=` (1..=5; invalid values 400 — the same
/// strictness as language/sort) combine with every other filter, and
/// `?sort=` gains the `difficulty` option (ascending, unset last). Every
/// summary carries `tags` + `difficulty` (the shared SUMMARY_COLUMNS rule).
pub async fn list_statements(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BrowseQuery>,
) -> Result<Json<Page<StatementSummary>>, ApiError> {
    let pagination = Pagination::new(query.page, query.per_page)?;
    let q = parse_q(query.q.as_deref());
    let language = parse_language_filter(query.language.as_deref())?;
    let sort = parse_sort(query.sort.as_deref())?;
    let favourited = parse_favourited_filter(query.favourited.as_deref())?;
    // Phase 28: the tag + difficulty filters. An UNKNOWN tag slug answers
    // the documented EMPTY page (the same early-return precedent as the
    // anonymous-favourites case below — a shared URL must never 400-loop
    // the public browse page; the UI's empty state offers "clear filters").
    let tag_filter = parse_tag_filter(&state, query.tag.as_deref()).await?;
    let difficulty = parse_difficulty_filter(query.difficulty.as_deref())?;

    // The favourites filter binds the caller's id (NULL = no filter). An
    // anonymous caller with the filter ON gets the empty page up front —
    // the EXISTS predicate alone would either match nothing useful or need
    // a second "filter on, no user" state; the early return keeps the SQL
    // single-shaped.
    let favourite_user = if favourited {
        match crate::auth::AuthUser::optional_from_headers(&state, &headers).await {
            Some(caller) => Some(caller.id()),
            None => {
                return Ok(Json(Page {
                    items: Vec::new(),
                    page: pagination.page,
                    per_page: pagination.per_page,
                    total: 0,
                }))
            }
        }
    } else {
        None
    };

    let tag_id = match tag_filter {
        TagFilter::None => None,
        TagFilter::Unknown => {
            return Ok(Json(Page {
                items: Vec::new(),
                page: pagination.page,
                per_page: pagination.per_page,
                total: 0,
            }))
        }
        TagFilter::Known(id) => Some(id),
    };

    // The category/q/language/favourites/tag/difficulty predicates are
    // ALWAYS present (nullable binds): an absent q compiles to
    // `ILIKE '%%'`, which matches every (non-null) title — so the
    // limit/offset placeholders stay fixed ($7/$8 — the same
    // fixed-placeholder trick the admin list uses). The favourites ($4),
    // tag ($5) and difficulty ($6) binds come BEFORE them so both the
    // items query and the COUNT query bind in placeholder order (sqlx
    // binds positionally — the count binds $1..$6 only).
    let pattern = q
        .as_deref()
        .map(crate::search::escape_ilike_pattern)
        .unwrap_or_default();

    let where_sql = " WHERE s.status = 'published' AND s.closed_at IS NULL \
                     AND ($1::statement_category IS NULL OR s.category = $1) \
                     AND s.title ILIKE '%' || $2 || '%' ESCAPE '\\' \
                     AND ($3::language IS NULL OR s.language = $3) \
                     AND ($4::uuid IS NULL OR EXISTS (SELECT 1 FROM favorites f \
                          WHERE f.statement_id = s.id AND f.user_id = $4)) \
                     AND ($5::uuid IS NULL OR EXISTS (SELECT 1 FROM statement_tags stg \
                          WHERE stg.statement_id = s.id AND stg.tag_id = $5)) \
                     AND ($6::smallint IS NULL OR s.difficulty = $6)";

    let items = sqlx::query_as::<_, SummaryRow>(&format!(
        "{}{where_sql} ORDER BY {} LIMIT $7 OFFSET $8",
        summary_select(),
        sort.order_by()
    ))
    .bind(query.category)
    .bind(&pattern)
    .bind(language)
    .bind(favourite_user)
    .bind(tag_id)
    .bind(difficulty)
    .bind(pagination.limit())
    .bind(pagination.offset())
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let total =
        sqlx::query_scalar::<_, i64>(&format!("SELECT COUNT(*) FROM statements s{where_sql}"))
            .bind(query.category)
            .bind(&pattern)
            .bind(language)
            .bind(favourite_user)
            .bind(tag_id)
            .bind(difficulty)
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?;

    Ok(Json(Page {
        items: items.iter().map(summary_dto).collect(),
        page: pagination.page,
        per_page: pagination.per_page,
        total,
    }))
}

/// GET /api/statements/{slug} — public detail, published only.
///
/// Built explicitly from the public DTO: hidden subtasks, evaluator sources
/// and reference solutions never leave the server on this path.
///
/// Phase 18 close rule: a CLOSED statement vanishes from the public surface
/// — 404 for everyone except its owner. The endpoint authenticates
/// best-effort (a missing/invalid token is simply anonymous): the owner gets
/// the detail with `closed_at`/`closed_reason` set (the closed indication on
/// their statement page); any other caller gets the same 404 as a missing
/// statement (existence is not leaked). Drafts stay hidden as before.
///
/// Phase 26: the same best-effort caller computes `is_favourited` (the
/// caller's favourite state rides the DTO — the documented fold-in;
/// anonymous callers get `false`).
pub async fn get_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<StatementDetail>, ApiError> {
    let row = sqlx::query_as::<_, StatementRow>(&format!("{DETAIL_SELECT} WHERE s.slug = $1"))
        .bind(&slug)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;

    if row.status != StatementStatus::Published {
        return Err(ApiError::NotFound("statement not found".to_string()));
    }

    // Best-effort auth, loaded ONCE and used twice: the Phase 18 closed
    // owner-check below, and the Phase 26 favourite state (`is_favourited`
    // on the DTO — the documented "fold into the detail" decision, one
    // less round-trip than a separate state endpoint). Anonymous callers
    // are simply `None` → the favourite state is false (never an error).
    let caller = crate::auth::AuthUser::optional_from_headers(&state, &headers).await;

    if row.closed_at.is_some() {
        let is_owner = caller
            .as_ref()
            .is_some_and(|caller| caller.id() == row.author_id);
        if !is_owner {
            return Err(ApiError::NotFound("statement not found".to_string()));
        }
    }

    let example_row = sqlx::query_as::<_, SubtaskRow>(&format!(
        "{SUBTASK_SELECT} AND statement_id = $1 AND is_example = true"
    ))
    .bind(row.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::Internal("statement is missing its example subtask".to_string()))?;

    let eff_io_mode = example_row.io_mode.unwrap_or(row.io_mode);

    // Phase 26: the caller's favourite state (false when anonymous — the
    // DTO field rides the contract so the statement page's heart needs no
    // second request).
    let is_favourited = match &caller {
        Some(caller) => sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM favorites WHERE user_id = $1 AND statement_id = $2)",
        )
        .bind(caller.id())
        .bind(row.id)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?,
        None => false,
    };

    let example = PublicExampleSubtask {
        io_mode: eff_io_mode,
        input_text: example_row.input_text,
        input_files: example_row.input_files.map(|j| j.0),
        expected_output: example_row.expected_output,
        expected_files: example_row.expected_files.map(|j| j.0),
        time_target_ms: example_row.time_target_ms,
        time_limit_ms: example_row.time_limit_ms,
        memory_limit_mb: example_row.memory_limit_mb,
        comparison: example_row.comparison,
        tolerance: example_row.tolerance,
    };

    Ok(Json(StatementDetail {
        id: row.id,
        slug: row.slug,
        title: row.title,
        statement_md: row.statement_md,
        language: row.language,
        io_mode: row.io_mode,
        category: row.category,
        curation_status: row.curation_status,
        status: row.status,
        author_handle: row.author_handle,
        created_at: row.created_at,
        updated_at: row.updated_at,
        example,
        closed_at: row.closed_at,
        closed_reason: row.closed_reason,
        is_favourited,
        tags: row.tags.0,
        difficulty: row.difficulty,
    }))
}

/// POST /api/statements — author a statement (any authenticated user).
/// Creates a draft; the author publishes it explicitly.
pub async fn create_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<CreateStatementRequest>,
) -> Result<(StatusCode, Json<AuthorStatement>), ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;

    let validated = validation::validate_statement(&payload, state.config.harness_memory_max_mb)?;
    let slug = resolve_slug(&state, &validated).await?;

    // Per-user hourly creation budget (Phase 10), read from
    // `rate_limit_configs` — checked after validation (invalid payloads cost
    // the caller nothing) and before any row is created.
    rate_limit::enforce(&state, caller.id(), rate_limit::KEY_STATEMENT_CREATE).await?;

    let reference_solutions =
        serde_json::to_value(&validated.reference_solutions).map_err(ApiError::internal)?;

    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, category, curation_status, status, author_id, reference_solutions, generator_source, generator_args, difficulty)
         VALUES ($1, $2, $3, $4, $5, 'user_uploaded', 'none', 'draft', $6, $7, $8, $9, $10)
         RETURNING id",
    )
    .bind(&slug)
    .bind(&validated.title)
    .bind(&validated.statement_md)
    .bind(validated.language)
    .bind(validated.io_mode)
    .bind(caller.id())
    .bind(reference_solutions)
    .bind(&validated.generator_source)
    .bind(validated.generator_args.clone())
    .bind(validated.difficulty)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        // Race with a concurrent create on the same slug: fail as a conflict,
        // not a 500.
        if let sqlx::Error::Database(db) = &e {
            if db.code().as_deref() == Some("23505") {
                return ApiError::Conflict("slug already in use".to_string());
            }
        }
        ApiError::internal(e)
    })?;

    for sub in &validated.subtasks {
        insert_subtask(&mut tx, id, sub).await?;
    }

    // Phase 28: the tag links — the validated names are resolved to ids
    // (assign-or-create: case-insensitive match, missing tags created) and
    // linked in the SAME transaction (the statement + its tags commit or
    // roll back together).
    if !validated.tag_names.is_empty() {
        let tag_ids = crate::handlers::tags::resolve_tag_ids(&mut tx, &validated.tag_names).await?;
        crate::handlers::tags::set_statement_tags(&mut tx, id, &tag_ids).await?;
    }

    // Phase 19: the CREATION BASELINE — revision 1 snapshots the initial
    // state in the same transaction, so the first edit is diffable against
    // it (and curation pinning always has a revision to pin). Lifecycle
    // fields are not part of the snapshot (Phase 18 handoff); tags/
    // difficulty are Phase 28 metadata OUTSIDE the snapshot's fixed shape
    // (the revision diff tracks the statement text/subtasks/reference
    // solutions — documented Phase 28 decision).
    let snapshot = crate::revisions::build_snapshot(&validated);
    crate::revisions::insert_revision(&mut tx, id, caller.id(), &snapshot).await?;

    tx.commit().await.map_err(ApiError::internal)?;

    let row = load_own_statement(&state, &caller, &slug).await?;
    let view = author_view(&state, &row).await?;
    Ok((StatusCode::CREATED, Json(view)))
}

async fn insert_subtask(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    statement_id: Uuid,
    sub: &validation::NormalizedSubtask,
) -> Result<(), ApiError> {
    // `is_current = TRUE` explicit (the column default is also TRUE): every
    // row this path writes is part of the statement's current set — create or
    // post-edit insert. Superseded rows are only ever produced by the
    // `is_current = FALSE` mark in update_my_statement.
    sqlx::query(
        "INSERT INTO subtasks (statement_id, position, weight, is_example, hidden, io_mode, input_text, input_files, expected_output, expected_files, time_target_ms, time_limit_ms, memory_limit_mb, comparison, tolerance, evaluator_source, evaluator_args, is_current)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, TRUE)",
    )
    .bind(statement_id)
    .bind(sub.position)
    .bind(sub.weight)
    .bind(sub.is_example)
    .bind(hidden_of(sub.is_example))
    .bind(sub.io_mode)
    .bind(&sub.input_text)
    .bind(sub.input_files.as_ref().map(|f| serde_json::to_value(f).expect("file entries serialize")))
    .bind(&sub.expected_output)
    .bind(sub.expected_files.as_ref().map(|f| serde_json::to_value(f).expect("file entries serialize")))
    .bind(sub.time_target_ms)
    .bind(sub.time_limit_ms)
    .bind(sub.memory_limit_mb)
    .bind(sub.comparison)
    .bind(sub.tolerance)
    .bind(&sub.evaluator_source)
    .bind(sub.evaluator_args.clone())
    .execute(&mut **tx)
    .await
    .map_err(ApiError::internal)?;
    Ok(())
}

/// Load a full author view of any statement by id — used by the curation
/// endpoints to serve the reviewer (curator/admin) and the owner. Returns
/// None when the statement does not exist.
pub(crate) async fn author_view_by_id(
    state: &AppState,
    statement_id: Uuid,
) -> Result<Option<AuthorStatement>, ApiError> {
    let row = sqlx::query_as::<_, StatementRow>(&format!("{DETAIL_SELECT} WHERE s.id = $1"))
        .bind(statement_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    match row {
        Some(row) => author_view(state, &row).await.map(Some),
        None => Ok(None),
    }
}

/// GET /api/author/statements — the caller's own statements (any status).
pub async fn list_my_statements(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Json<Page<StatementSummary>>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let pagination = Pagination::new(query.page, query.per_page)?;

    let items = sqlx::query_as::<_, SummaryRow>(&format!(
        "{} WHERE s.author_id = $1 ORDER BY s.created_at DESC, s.id DESC LIMIT $2 OFFSET $3",
        summary_select()
    ))
    .bind(caller.id())
    .bind(pagination.limit())
    .bind(pagination.offset())
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let total =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM statements s WHERE s.author_id = $1")
            .bind(caller.id())
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?;

    Ok(Json(Page {
        items: items.iter().map(summary_dto).collect(),
        page: pagination.page,
        per_page: pagination.per_page,
        total,
    }))
}

/// GET /api/author/statements/{slug} — the author's full view of a statement.
/// Hidden subtasks, evaluator sources and reference solutions included.
/// Non-owners get 404 (existence is not leaked).
pub async fn get_my_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<AuthorStatement>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_own_statement(&state, &caller, &slug).await?;
    author_view(&state, &row).await.map(Json)
}

/// PUT /api/author/statements/{slug} — full update (owner only).
///
/// The slug is immutable: passing a different slug is a 400.
///
/// Phase 28: `difficulty` + `tags` ride the full-replacement rule — an
/// omitted/null `difficulty` clears the rating and an omitted/empty `tags`
/// list clears the tags (the generator_source/reference_solutions stance:
/// the PUT replaces the whole resource; the authoring form always sends
/// both fields explicitly).
///
/// Phase 17 edit policy:
///   * **Supersede, never delete.** The current subtask rows are marked
///     `is_current = FALSE` and a fresh set is inserted (`is_current = TRUE`,
///     positions restarting at 0). Superseded rows survive, so
///     `subtask_results`/`judge_runs` rows referencing them keep their FKs —
///     old submissions' results stay intact WITH their positions (the old
///     `DELETE FROM subtasks` cascaded the judge history away).
///   * **Pending curation locks the statement**: editing while
///     `curation_status = 'pending'` is a 409 (the curator is reviewing the
///     version that was submitted; an edit underneath would void the review).
///   * **Demote on edit**: a `curated` + `approved` statement that gets edited
///     loses its curation attestation — it is demoted to `user_uploaded` +
///     `none` in the same transaction (badge/tab/disclaimer derive from these
///     fields and follow automatically). Any other state is kept as-is; a
///     draft (never curated+approved — curation happens on published
///     statements) is untouched curation-wise.
pub async fn update_my_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Json(payload): Json<CreateStatementRequest>,
) -> Result<Json<AuthorStatement>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_own_statement(&state, &caller, &slug).await?;

    if let Some(new_slug) = payload.slug.as_deref() {
        let new_slug = new_slug.trim().to_ascii_lowercase();
        if new_slug != row.slug {
            return Err(ApiError::BadRequest(
                "slug is immutable after creation".to_string(),
            ));
        }
    }

    // Pending curation → the statement is locked until the decision lands.
    if row.curation_status == CurationStatus::Pending {
        return Err(ApiError::Conflict(
            "curation in progress — wait for the decision or reject to edit".to_string(),
        ));
    }

    let validated = validation::validate_statement(&payload, state.config.harness_memory_max_mb)?;

    let reference_solutions =
        serde_json::to_value(&validated.reference_solutions).map_err(ApiError::internal)?;

    // Editing a curated + approved statement invalidates the curator's
    // attestation → demote to user_uploaded/none in the same transaction.
    let demote = row.category == StatementCategory::Curated
        && row.curation_status == CurationStatus::Approved;

    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;

    if demote {
        sqlx::query(
            "UPDATE statements SET title = $2, statement_md = $3, language = $4, io_mode = $5, reference_solutions = $6, generator_source = $7, generator_args = $8, difficulty = $9, category = 'user_uploaded', curation_status = 'none' WHERE id = $1",
        )
        .bind(row.id)
        .bind(&validated.title)
        .bind(&validated.statement_md)
        .bind(validated.language)
        .bind(validated.io_mode)
        .bind(reference_solutions)
        .bind(&validated.generator_source)
        .bind(validated.generator_args.clone())
        .bind(validated.difficulty)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    } else {
        sqlx::query(
            "UPDATE statements SET title = $2, statement_md = $3, language = $4, io_mode = $5, reference_solutions = $6, generator_source = $7, generator_args = $8, difficulty = $9 WHERE id = $1",
        )
        .bind(row.id)
        .bind(&validated.title)
        .bind(&validated.statement_md)
        .bind(validated.language)
        .bind(validated.io_mode)
        .bind(reference_solutions)
        .bind(&validated.generator_source)
        .bind(validated.generator_args.clone())
        .bind(validated.difficulty)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    }

    // Phase 28: the tag set is a FULL REPLACEMENT (the PUT replaces the
    // whole resource — the generator_source stance): the validated names
    // (trimmed/deduped/capped at authoring validation) are resolved to
    // ids (assign-or-create) and the links swap in the SAME transaction.
    // An empty/omitted tag list CLEARS the statement's tags.
    let tag_ids = crate::handlers::tags::resolve_tag_ids(&mut tx, &validated.tag_names).await?;
    crate::handlers::tags::set_statement_tags(&mut tx, row.id, &tag_ids).await?;

    // Supersede the current set — the rows stay (history), they just stop
    // being current. Must happen BEFORE the inserts: the partial unique
    // index only covers `is_current` rows, so the new set may reuse the
    // positions of the superseded one.
    //
    // LOCKSTEP: this supersede/insert sequence is mirrored verbatim by
    // apps/worker/tests/edit_preservation.rs (the real-judging
    // edit-preservation test simulates it in SQL). Any change to the shape
    // here MUST be mirrored there.
    sqlx::query(
        "UPDATE subtasks SET is_current = FALSE WHERE statement_id = $1 AND is_current = TRUE",
    )
    .bind(row.id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    // The new current set — positions restart at 0 in the validated order
    // (`is_current` defaults to TRUE).
    for sub in &validated.subtasks {
        insert_subtask(&mut tx, row.id, sub).await?;
    }

    // Phase 19: the revision snapshot joins the SAME transaction — the
    // revision write is atomic with the edit it records (a failed edit rolls
    // the revision back with everything else). Revision numbering is
    // per-statement: MAX(revision_no) + 1, unique-index-guarded.
    //
    // LOCKSTEP NOTE (Phase 17): the supersede/insert sequence above is
    // mirrored by apps/worker/tests/edit_preservation.rs; the revision
    // insert is additive (it touches neither table) and needs no mirror.
    let snapshot = crate::revisions::build_snapshot(&validated);
    crate::revisions::insert_revision(&mut tx, row.id, caller.id(), &snapshot).await?;

    tx.commit().await.map_err(ApiError::internal)?;

    let row = load_own_statement(&state, &caller, &slug).await?;
    author_view(&state, &row).await.map(Json)
}

/// POST /api/author/statements/{slug}/publish — draft → published (owner only).
///
/// Phase 18: this is also the REPUBLISH path after an unpublish (draft →
/// published again). A closed statement cannot be republished by its owner —
/// only a moderator can reopen it (clearing the close fields).
///
/// Phase 25: the draft → published flip ALSO awards the author the
/// first-publish reputation (+1) — atomic with the flip (same transaction),
/// deduped per statement by the migration-0012 partial unique index (a
/// republish awards nothing — "no farming"). Eligibility: user-created
/// statements (category `user_uploaded` — the authoring API's creation
/// classification); see the reputation module docs for the rule.
pub async fn publish_my_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<AuthorStatement>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_own_statement(&state, &caller, &slug).await?;

    // Closed check first: a closed statement keeps `status = 'published'`
    // (the close is carried by closed_at), so the status match below would
    // otherwise report the misleading "already published".
    if row.closed_at.is_some() {
        return Err(ApiError::Conflict(
            "statement is closed — a moderator must reopen it before it can be published"
                .to_string(),
        ));
    }

    match row.status {
        StatementStatus::Published => {
            return Err(ApiError::Conflict(
                "statement is already published".to_string(),
            ));
        }
        // Defensive: no code path writes status = 'closed' (the close
        // lifecycle is closed_at-based since Phase 18), but the enum value
        // exists in the DB and legacy rows could carry it.
        StatementStatus::Closed => {
            return Err(ApiError::Conflict(
                "closed statements cannot be published".to_string(),
            ));
        }
        StatementStatus::Draft => {
            // Phase 20 quality-lint gate — "surfaced before publish": bad
            // shapes must not publish. Error-severity findings 400 with the
            // structured findings (ApiError::LintRejected); warnings pass
            // (documented split). Runs immediately before the flip — only
            // statements that are actually about to publish are linted.
            let findings = crate::lint::lint_stored_statement(&state, row.id).await?;
            crate::lint::reject_if_blocked(&findings)?;

            // Phase 25: the flip AND the first-publish reputation award
            // (+1) are ONE transaction — the events row + the bump commit
            // with the flip or roll back with it (the reputation module's
            // atomicity contract). The award is deduped PER STATEMENT by
            // the migration-0012 partial unique index (ON CONFLICT DO
            // NOTHING + the affected-row count): a publish → unpublish →
            // republish cycle awards exactly once ("no farming"). The flip
            // itself stays idempotent (the pre-check above is the guard; a
            // concurrent double-publish re-sets the same value and the
            // deduped award fires once).
            let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;

            sqlx::query("UPDATE statements SET status = 'published' WHERE id = $1")
                .bind(row.id)
                .execute(&mut *tx)
                .await
                .map_err(ApiError::internal)?;

            crate::reputation::award_first_publish(&mut tx, row.author_id, row.id).await?;

            tx.commit().await.map_err(ApiError::internal)?;
        }
    }

    let row = load_own_statement(&state, &caller, &slug).await?;
    author_view(&state, &row).await.map(Json)
}

/// POST /api/author/statements/{slug}/unpublish — published → draft (owner
/// only). The inverse of publish; this is the author's takedown lever.
///
/// Phase 18 rules:
///   * **Curation is untouched.** Pending curation requests stay pending
///     (the curator's approve then answers a clear 409 — "statement is
///     unpublished — the author must republish it"); a curated + approved
///     statement keeps its curation fields. The Phase 17 demote rule stays
///     content-based: editing the resulting draft+curated+approved statement
///     still demotes it (the edit invalidates the attestation).
///   * 409 when the statement is already a draft (nothing to unpublish) or
///     closed (a closed statement is a moderator decision — the author
///     cannot unpublish it; only a reopen can bring it back to unpublishable).
///   * Non-owners get 404 — the same existence-hiding convention as every
///     other author endpoint (publish/delete/edit).
pub async fn unpublish_my_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<AuthorStatement>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_own_statement(&state, &caller, &slug).await?;

    if row.closed_at.is_some() {
        return Err(ApiError::Conflict(
            "statement is closed — a moderator must reopen it before it can be unpublished"
                .to_string(),
        ));
    }

    if row.status != StatementStatus::Published {
        return Err(ApiError::Conflict(
            "statement is not published — nothing to unpublish".to_string(),
        ));
    }

    // Only the lifecycle status flips — category/curation_status are
    // deliberately untouched (see the doc comment above).
    sqlx::query("UPDATE statements SET status = 'draft' WHERE id = $1")
        .bind(row.id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    let row = load_own_statement(&state, &caller, &slug).await?;
    author_view(&state, &row).await.map(Json)
}

/// DELETE /api/author/statements/{slug} — owner only.
///
/// Phase 17 delete rule: the statement must be a **draft** AND have **zero
/// submissions** — anything else is a 409 with the reason. Deleting a
/// statement cascades its submissions/judge history away, so a statement that
/// was ever submitted to keeps its record. Pending curation locks the delete
/// too (same reasoning as the edit lock — the reviewer is looking at this
/// statement right now).
pub async fn delete_my_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_own_statement(&state, &caller, &slug).await?;

    if row.status != StatementStatus::Draft {
        return Err(ApiError::Conflict(
            "only draft statements can be deleted".to_string(),
        ));
    }

    if row.curation_status == CurationStatus::Pending {
        return Err(ApiError::Conflict(
            "curation in progress — wait for the decision or reject to delete".to_string(),
        ));
    }

    let submission_count =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM submissions WHERE statement_id = $1")
            .bind(row.id)
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    if submission_count > 0 {
        return Err(ApiError::Conflict(
            "statements with submissions cannot be deleted".to_string(),
        ));
    }

    sqlx::query("DELETE FROM statements WHERE id = $1")
        .bind(row.id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    Ok(StatusCode::NO_CONTENT)
}
