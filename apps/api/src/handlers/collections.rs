//! Collections (Phase 26 — roadmap 4: problem organisation).
//!
//! A collection is a user-owned, ORDERED list of statements (the ordering
//! shape: a `position` column that ALLOWS GAPS — see migration 0013; the
//! reorder endpoint renumbers the visible set to 0..n-1). Endpoints:
//!
//!   * `GET /api/collections` — the visibility-filtered list: public
//!     collections for everyone; the CALLER'S OWN (including private ones)
//!     when authenticated; official collections always. A plain array (no
//!     pagination — documented: collections are few and the list is
//!     identity-filtered). Official first, then newest-first.
//!   * `POST /api/collections` — auth; owner = caller. Slug: user-chosen
//!     OR auto-generated from the title (documented decision — mirrors the
//!     statement authoring shape). `is_official` is honoured for
//!     CURATOR/ADMIN callers only (documented role gate); a non-staff
//!     caller setting it is a 400 (no silent downgrade).
//!   * `GET /api/collections/{slug}` — public detail, visibility-enforced.
//!     PRIVATE collections answer **404** for non-owners (documented
//!     404-vs-403 choice: existence is HIDDEN, matching the repo-wide
//!     statement-endpoint convention — a 403 would leak that the private
//!     collection exists). The owner always sees their private collection.
//!   * `PATCH /api/collections/{slug}` — title/description/visibility are
//!     OWNER-only; `is_official` is STAFF-only (curator/admin — flagging
//!     forces public; staff cannot flag a PRIVATE collection they don't
//!     own, because private collections are invisible to them). Non-owner
//!     callers: 403 on PUBLIC collections (existence is public), 404 on
//!     PRIVATE ones (existence hidden) — the same rule everywhere below.
//!   * `DELETE /api/collections/{slug}` — owner only. Items cascade away
//!     with the collection (migration 0013).
//!   * Items — `POST …/items` (owner; append or explicit position;
//!     duplicate → 409), `DELETE …/items/{statement_id}` (owner),
//!     `PUT …/items/order` (owner; the FULL visible list, renumbered).
//!
//! Official collections (the spec's "admin/creator official collections"):
//! `is_official` is settable by CURATOR + ADMIN only (decision — the
//! editorial tier; moderators are enforcement, not endorsement). Official
//! collections are PUBLIC BY DEFINITION: migration 0013's CHECK
//! (`NOT is_official OR visibility = 'public'`) is the DB invariant, and
//! the API forces visibility = 'public' whenever it sets the flag (and
//! 400s the explicit is_official + private contradiction). The listing
//! therefore never needs an "official override" — the flag and the
//! visibility can never disagree.
//!
//! Item visibility: the items list (and `item_count`) show only statements
//! that are published + OPEN (the browse rule) — a takedown must not
//! resurrect through a collection, and an unpublished draft must not leak
//! through a public one. The underlying `collection_items` rows survive
//! such statements (only statement DELETION cascades them — migration
//! 0013) and reappear in place if the statement is republished.
//!
//! Hidden-subtask rule: items surface the PUBLIC [`StatementSummary`]
//! shape only — collections reference statements, they never extend them.
//!
//! Not rate-limited this phase (documented): collection creation is
//! owner-gated and cheap; the Phase 10 limiter is available if abuse shows.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use std::collections::HashSet;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::handlers::statements::{summary_dto, SummaryRow, SUMMARY_COLUMNS};
use crate::models::{
    AddCollectionItemRequest, CollectionDetail, CollectionItem, CollectionSummary,
    CollectionVisibility, CreateCollectionRequest, ReorderCollectionItemsRequest, Role,
    UpdateCollectionRequest,
};
use crate::state::AppState;
use crate::validation;

// ---------------------------------------------------------------- bounds
// (mirrors the statement authoring bounds — validation.rs — with a tighter
// title/description budget: collections are short-form organisation, not
// statements. Documented in the phase report.)

const MAX_COLLECTION_TITLE_LEN: usize = 120;
const MAX_COLLECTION_DESCRIPTION_LEN: usize = 2_000;
const MIN_COLLECTION_SLUG_LEN: usize = 3;
const MAX_COLLECTION_SLUG_LEN: usize = 64;

// ---------------------------------------------------------------- row types

#[derive(sqlx::FromRow)]
struct CollectionRow {
    id: Uuid,
    slug: String,
    title: String,
    description: String,
    visibility: CollectionVisibility,
    is_official: bool,
    owner_id: Uuid,
    owner_handle: String,
    item_count: i64,
    /// Decoded from the SELECT's `COALESCE(c.owner_id = $1::uuid, FALSE)`
    /// expression — the caller's id is ALWAYS bound ($1), NULL for
    /// anonymous callers (the flag then reads FALSE).
    is_owner: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct ItemRow {
    statement_id: Uuid,
    position: i32,
    #[sqlx(flatten)]
    summary: SummaryRow,
}

// ---------------------------------------------------------------- queries

/// The collection SELECT. `$1` (nullable) is the caller's id — it drives
/// the per-row `is_owner` flag (COALESCE: a NULL bind yields FALSE, never
/// a decode error). `item_count` counts only the items whose statements
/// are currently VISIBLE (published + open) — the same rule the items list
/// uses, so the count never disagrees with what the detail page renders.
const COLLECTION_SELECT: &str = "
    SELECT c.id, c.slug, c.title, c.description, c.visibility, c.is_official,
           c.owner_id, u.handle AS owner_handle,
           (SELECT COUNT(*)::bigint FROM collection_items ci
              JOIN statements s2 ON s2.id = ci.statement_id
             WHERE ci.collection_id = c.id
               AND s2.status = 'published' AND s2.closed_at IS NULL) AS item_count,
           COALESCE(c.owner_id = $1::uuid, FALSE) AS is_owner,
           c.created_at, c.updated_at
    FROM collections c
    JOIN users u ON u.id = c.owner_id
";

/// The items SELECT — the PUBLIC summary columns (shared with browse via
/// `SUMMARY_COLUMNS`) + the item position. Published + open only (the
/// documented item-visibility rule); deterministic order (position, id).
/// Built with `format!` because the shared column list is a runtime-const
/// (the favourites surface appends to it the same way).
fn items_select() -> String {
    format!(
        "{SUMMARY_COLUMNS}, ci.position AS position, ci.statement_id AS statement_id
    FROM collection_items ci
    JOIN statements s ON s.id = ci.statement_id
    JOIN users u ON u.id = s.author_id
    WHERE ci.collection_id = $1 AND s.status = 'published' AND s.closed_at IS NULL
    ORDER BY ci.position ASC, ci.id ASC"
    )
}

// ---------------------------------------------------------------- helpers

/// Curator + admin — the documented official-collection role gate (the
/// editorial tier; moderators are enforcement, not endorsement).
fn is_staff(caller: &AuthUser) -> bool {
    matches!(caller.0.role, Role::Curator | Role::Admin)
}

/// The non-owner mutation error: 403 on PUBLIC collections (their
/// existence is already public — a 404 would be misleading), 404 on
/// PRIVATE ones (existence hidden — the repo-wide convention; a 403 would
/// leak that the private collection exists).
fn not_owner_error(visibility: CollectionVisibility) -> ApiError {
    match visibility {
        CollectionVisibility::Public => ApiError::Forbidden(
            "only the owner of this collection can perform this action".to_string(),
        ),
        CollectionVisibility::Private => ApiError::NotFound("collection not found".to_string()),
    }
}

/// Load a collection by slug (404 when missing — the uniform load shape).
/// `caller_id` feeds the row's `is_owner` flag (NULL for anonymous).
async fn load_collection(
    state: &AppState,
    caller_id: Option<Uuid>,
    slug: &str,
) -> Result<CollectionRow, ApiError> {
    sqlx::query_as::<_, CollectionRow>(&format!("{COLLECTION_SELECT} WHERE c.slug = $2"))
        .bind(caller_id)
        .bind(slug)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::NotFound("collection not found".to_string()))
}

fn summary_dto_for(row: &CollectionRow) -> CollectionSummary {
    CollectionSummary {
        id: row.id,
        slug: row.slug.clone(),
        title: row.title.clone(),
        description: row.description.clone(),
        visibility: row.visibility,
        is_official: row.is_official,
        owner_handle: row.owner_handle.clone(),
        item_count: row.item_count,
        is_owner: row.is_owner,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

async fn load_items(
    state: &AppState,
    collection_id: Uuid,
) -> Result<Vec<CollectionItem>, ApiError> {
    let rows = sqlx::query_as::<_, ItemRow>(&items_select())
        .bind(collection_id)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| CollectionItem {
            statement_id: row.statement_id,
            position: row.position,
            statement: summary_dto(&row.summary),
        })
        .collect())
}

/// Validate + normalize the title/description of a create/update payload.
fn validate_texts(title: &str, description: &str) -> Result<(String, String), ApiError> {
    let title = title.trim().to_string();
    if title.is_empty() || title.chars().count() > MAX_COLLECTION_TITLE_LEN {
        return Err(ApiError::BadRequest(format!(
            "title must be between 1 and {MAX_COLLECTION_TITLE_LEN} characters"
        )));
    }
    let description = description.trim().to_string();
    if description.chars().count() > MAX_COLLECTION_DESCRIPTION_LEN {
        return Err(ApiError::BadRequest(format!(
            "description must be at most {MAX_COLLECTION_DESCRIPTION_LEN} characters"
        )));
    }
    Ok((title, description))
}

/// Validate an explicit slug (the statement authoring rules — 3..=64
/// lowercase letters/digits/hyphens).
fn validate_slug(slug: &str) -> Result<(), ApiError> {
    if slug.len() < MIN_COLLECTION_SLUG_LEN
        || slug.len() > MAX_COLLECTION_SLUG_LEN
        || !slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(ApiError::BadRequest(format!(
            "slug must be {MIN_COLLECTION_SLUG_LEN}-{MAX_COLLECTION_SLUG_LEN} characters of lowercase letters, digits and hyphens"
        )));
    }
    Ok(())
}

/// The owner gate for mutations: 403/404 per [`not_owner_error`].
fn require_owner(row: &CollectionRow, caller: &AuthUser) -> Result<(), ApiError> {
    if caller.id() == row.owner_id {
        Ok(())
    } else {
        Err(not_owner_error(row.visibility))
    }
}

// ---------------------------------------------------------------- handlers

/// GET /api/collections — the visibility-filtered list (no auth required;
/// authenticated callers additionally see their OWN collections, including
/// private ones). Official first, then newest-first (the repo's list
/// convention).
pub async fn list_collections(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<CollectionSummary>>, ApiError> {
    let caller = AuthUser::optional_from_headers(&state, &headers).await;
    let caller_id = caller.as_ref().map(|c| c.id());

    let rows = sqlx::query_as::<_, CollectionRow>(&format!(
        "{COLLECTION_SELECT} WHERE c.visibility = 'public' OR c.is_official OR c.owner_id = $1::uuid \
         ORDER BY c.is_official DESC, c.created_at DESC, c.id DESC"
    ))
    .bind(caller_id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    Ok(Json(rows.iter().map(summary_dto_for).collect()))
}

/// POST /api/collections — create a collection (auth; owner = caller).
/// Slug: user-chosen or auto-generated from the title. `is_official` is
/// honoured for curator/admin callers only (400 otherwise); official
/// collections are forced public (the explicit contradiction is a 400).
pub async fn create_collection(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<CreateCollectionRequest>,
) -> Result<(StatusCode, Json<CollectionDetail>), ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;

    let description = payload.description.unwrap_or_default();
    let (title, description) = validate_texts(&payload.title, &description)?;

    let visibility = payload.visibility.unwrap_or(CollectionVisibility::Public);
    let is_official = payload.is_official.unwrap_or(false);
    if is_official {
        if !is_staff(&caller) {
            return Err(ApiError::BadRequest(
                "only curators and admins can create official collections".to_string(),
            ));
        }
        if visibility == CollectionVisibility::Private {
            return Err(ApiError::BadRequest(
                "an official collection must be public".to_string(),
            ));
        }
    }
    // Official ⇒ public (the migration-0013 CHECK is the backstop).
    let visibility = if is_official {
        CollectionVisibility::Public
    } else {
        visibility
    };

    // Slug: explicit (validated + uniqueness-checked → 409) or generated
    // from the title (the statement authoring shape — suffixed until free).
    // The slug namespace is collections-only (statement slugs live in
    // their own table/URL namespace — no cross-table collision possible).
    let slug = match &payload.slug {
        Some(raw) => {
            let slug = raw.trim().to_ascii_lowercase();
            validate_slug(&slug)?;
            let taken: Option<(String,)> =
                sqlx::query_as("SELECT slug FROM collections WHERE slug = $1")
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
                // Phase-26 review fix: the collision suffix can push the
                // candidate past the slug cap (the explicit path enforces
                // 3..=64) — truncate to the cap BEFORE the uniqueness
                // check, so an auto-slug never violates the rule. The check
                // runs on exactly what gets inserted; a candidate that
                // truncates onto an existing slug just continues the loop
                // (the n > 500 guard below is the exhaustion backstop —
                // reachable only when the title's slug base fills the cap,
                // the same class of pathological case the statement path
                // guards).
                let checked: String = candidate.chars().take(MAX_COLLECTION_SLUG_LEN).collect();
                let taken: Option<(String,)> =
                    sqlx::query_as("SELECT slug FROM collections WHERE slug = $1")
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
        "INSERT INTO collections (owner_id, title, slug, description, visibility, is_official)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(caller.id())
    .bind(&title)
    .bind(&slug)
    .bind(&description)
    .bind(visibility)
    .bind(is_official)
    .execute(&state.pool)
    .await
    .map_err(|e| {
        // Race with a concurrent create on the same slug: a conflict, not a 500.
        if let sqlx::Error::Database(db) = &e {
            if db.code().as_deref() == Some("23505") {
                return ApiError::Conflict("slug already in use".to_string());
            }
        }
        ApiError::internal(e)
    })?;

    let row = load_collection(&state, Some(caller.id()), &slug).await?;
    Ok((
        StatusCode::CREATED,
        Json(CollectionDetail {
            summary: summary_dto_for(&row),
            items: Vec::new(),
        }),
    ))
}

/// GET /api/collections/{slug} — the collection detail (best-effort auth).
/// Private collections 404 for non-owners (the documented 404-vs-403
/// choice — existence hidden); the owner sees their private collection.
pub async fn get_collection(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<CollectionDetail>, ApiError> {
    let caller = AuthUser::optional_from_headers(&state, &headers).await;
    let caller_id = caller.as_ref().map(|c| c.id());
    let row = load_collection(&state, caller_id, &slug).await?;

    if row.visibility == CollectionVisibility::Private && !row.is_owner {
        return Err(ApiError::NotFound("collection not found".to_string()));
    }

    let items = load_items(&state, row.id).await?;
    Ok(Json(CollectionDetail {
        summary: summary_dto_for(&row),
        items,
    }))
}

/// PATCH /api/collections/{slug} — owner-only title/description/visibility;
/// staff-only (curator/admin) `is_official` (flagging forces public; staff
/// cannot flag a PRIVATE collection they don't own — private ones are
/// invisible to them). Non-owner callers: 403 on public, 404 on private.
pub async fn update_collection(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Json(payload): Json<UpdateCollectionRequest>,
) -> Result<Json<CollectionDetail>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_collection(&state, Some(caller.id()), &slug).await?;

    let is_owner = row.is_owner;
    let is_staff = is_staff(&caller);
    let touches_details =
        payload.title.is_some() || payload.description.is_some() || payload.visibility.is_some();
    let touches_official = payload.is_official.is_some();

    // Authz ORDER (leak-safe): a stranger never learns a private
    // collection's existence through a field-level 400 — the visibility
    // check runs FIRST.
    if !is_owner && !is_staff {
        return Err(not_owner_error(row.visibility));
    }
    if touches_official && !is_staff {
        return Err(ApiError::BadRequest(
            "only curators and admins can set the official flag".to_string(),
        ));
    }
    if touches_official && !is_owner && row.visibility == CollectionVisibility::Private {
        // Private collections are invisible to staff (the owner-only
        // visibility rule) — staff cannot flag what they cannot see.
        return Err(not_owner_error(row.visibility));
    }
    if touches_details && !is_owner {
        return Err(not_owner_error(row.visibility));
    }
    if !touches_details && !touches_official {
        return Err(ApiError::BadRequest("nothing to update".to_string()));
    }
    if payload.is_official == Some(true)
        && payload.visibility == Some(CollectionVisibility::Private)
    {
        return Err(ApiError::BadRequest(
            "an official collection must be public".to_string(),
        ));
    }

    // Compute the post-update values (absent fields keep their current
    // value; the official flag forces public visibility).
    let (title, description) = match (&payload.title, &payload.description) {
        (Some(t), Some(d)) => validate_texts(t, d)?,
        (Some(t), None) => {
            let (title, _) = validate_texts(t, &row.description)?;
            (title, row.description.clone())
        }
        (None, Some(d)) => {
            let (_, description) = validate_texts(&row.title, d)?;
            (row.title.clone(), description)
        }
        (None, None) => (row.title.clone(), row.description.clone()),
    };
    let is_official = payload.is_official.unwrap_or(row.is_official);
    let visibility = if is_official {
        CollectionVisibility::Public
    } else {
        payload.visibility.unwrap_or(row.visibility)
    };

    sqlx::query(
        "UPDATE collections SET title = $2, description = $3, visibility = $4, is_official = $5 \
         WHERE id = $1",
    )
    .bind(row.id)
    .bind(&title)
    .bind(&description)
    .bind(visibility)
    .bind(is_official)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let row = load_collection(&state, Some(caller.id()), &row.slug).await?;
    let items = load_items(&state, row.id).await?;
    Ok(Json(CollectionDetail {
        summary: summary_dto_for(&row),
        items,
    }))
}

/// DELETE /api/collections/{slug} — owner only (403 public / 404 private
/// for non-owners). Items cascade away with the collection (0013).
pub async fn delete_collection(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_collection(&state, Some(caller.id()), &slug).await?;
    require_owner(&row, &caller)?;

    sqlx::query("DELETE FROM collections WHERE id = $1")
        .bind(row.id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    Ok(StatusCode::NO_CONTENT)
}

/// POST /api/collections/{slug}/items — add a statement (owner only).
/// `position` is optional: absent appends (max + 1), present inserts at
/// that position (gaps allowed — the documented ordering shape; >= 0).
/// The statement must exist and be published + open (404 otherwise — an
/// invisible item would never render). Duplicate → 409 (the ON CONFLICT
/// is the invariant; the race backstop answers the same 409).
pub async fn add_collection_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Json(payload): Json<AddCollectionItemRequest>,
) -> Result<(StatusCode, Json<CollectionDetail>), ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_collection(&state, Some(caller.id()), &slug).await?;
    require_owner(&row, &caller)?;

    let position = match payload.position {
        Some(p) if p >= 0 => p,
        Some(_) => return Err(ApiError::BadRequest("position must be >= 0".to_string())),
        None => sqlx::query_scalar::<_, i32>(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM collection_items WHERE collection_id = $1",
        )
        .bind(row.id)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?,
    };

    // The statement must be publicly visible to belong in a collection
    // (the items list filters it out otherwise — never create invisible
    // items).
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
        "INSERT INTO collection_items (collection_id, statement_id, position)
         VALUES ($1, $2, $3)
         ON CONFLICT (collection_id, statement_id) DO NOTHING",
    )
    .bind(row.id)
    .bind(payload.statement_id)
    .bind(position)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    if inserted.rows_affected() == 0 {
        return Err(ApiError::Conflict(
            "statement is already in this collection".to_string(),
        ));
    }

    let row = load_collection(&state, Some(caller.id()), &row.slug).await?;
    let items = load_items(&state, row.id).await?;
    Ok((
        StatusCode::CREATED,
        Json(CollectionDetail {
            summary: summary_dto_for(&row),
            items,
        }),
    ))
}

/// DELETE /api/collections/{slug}/items/{statement_id} — remove an item
/// (owner only). Missing item → 404 (uniform load shape).
pub async fn remove_collection_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((slug, statement_id)): Path<(String, Uuid)>,
) -> Result<StatusCode, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_collection(&state, Some(caller.id()), &slug).await?;
    require_owner(&row, &caller)?;

    let deleted =
        sqlx::query("DELETE FROM collection_items WHERE collection_id = $1 AND statement_id = $2")
            .bind(row.id)
            .bind(statement_id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;

    if deleted.rows_affected() == 0 {
        return Err(ApiError::NotFound("item not found".to_string()));
    }

    Ok(StatusCode::NO_CONTENT)
}

/// PUT /api/collections/{slug}/items/order — reorder (owner only). The
/// body carries the FULL ordered list of the collection's currently
/// VISIBLE statement ids (the items list the UI renders); the set must
/// match exactly (400 otherwise — a partial list would silently drop the
/// rest) and the handler renumbers it to 0..n-1 in one transaction. Items
/// whose statements are hidden (unpublished/closed) keep their positions
/// untouched (gaps allowed — they reappear in place on republish).
pub async fn reorder_collection_items(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Json(payload): Json<ReorderCollectionItemsRequest>,
) -> Result<Json<CollectionDetail>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_collection(&state, Some(caller.id()), &slug).await?;
    require_owner(&row, &caller)?;

    // The current VISIBLE items (the exact set the UI can send).
    let current: Vec<Uuid> = sqlx::query_scalar(
        "SELECT ci.statement_id FROM collection_items ci
         JOIN statements s ON s.id = ci.statement_id
         WHERE ci.collection_id = $1 AND s.status = 'published' AND s.closed_at IS NULL
         ORDER BY ci.position ASC, ci.id ASC",
    )
    .bind(row.id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    if payload.statement_ids.len() != current.len() {
        return Err(ApiError::BadRequest(
            "statement_ids must list exactly the collection's current statements".to_string(),
        ));
    }
    let requested: HashSet<Uuid> = payload.statement_ids.iter().copied().collect();
    if requested.len() != payload.statement_ids.len() {
        return Err(ApiError::BadRequest(
            "statement_ids contains duplicates".to_string(),
        ));
    }
    let current_set: HashSet<Uuid> = current.iter().copied().collect();
    if requested != current_set {
        return Err(ApiError::BadRequest(
            "statement_ids must list exactly the collection's current statements".to_string(),
        ));
    }

    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    for (index, statement_id) in payload.statement_ids.iter().enumerate() {
        sqlx::query(
            "UPDATE collection_items SET position = $2 WHERE collection_id = $1 AND statement_id = $3",
        )
        .bind(row.id)
        .bind(index as i32)
        .bind(statement_id)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    }
    tx.commit().await.map_err(ApiError::internal)?;

    let row = load_collection(&state, Some(caller.id()), &row.slug).await?;
    let items = load_items(&state, row.id).await?;
    Ok(Json(CollectionDetail {
        summary: summary_dto_for(&row),
        items,
    }))
}
