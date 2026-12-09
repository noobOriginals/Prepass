//! Tags (Phase 28): the tag vocabulary + the membership helpers.
//!
//! Tags are NEW metadata ALONGSIDE the category (Phase 3) — the
//! curation/category badge system is untouched. The module owns:
//!
//!   * the bounds + normalization (pure — [`normalize_tag_names`], called
//!     from validation.rs at authoring time AND from the curation approve
//!     override),
//!   * the name→id resolution with case-insensitive dedup + creation
//!     ([`resolve_tag_ids`] — the "assign-or-create" rule),
//!   * the link replacement ([`set_statement_tags`]),
//!   * the public tag endpoints (`GET /api/tags`, `GET /api/tags/{slug}`).
//!
//! DECISIONS (documented, migration 0015):
//!   * Tag slugs are AUTO-GENERATED from the name (the statement form +
//!     the curator override assign tags BY NAME; the slug is the
//!     `/tags/{slug}` route key). Collision suffixes follow the
//!     statement-slug pattern (`base`, `base-2`, …).
//!   * Case-insensitive dedup: requested names match existing tags on
//!     `lower(name)`; the CANONICAL name (first creation's casing) is
//!     stored. The `lower(name)` unique index is the race-proof
//!     invariant. NOTE (the Phase 28 review): the DB's `lower()` folds
//!     NON-ASCII case under a UTF-8 locale (`lower('Ä') = lower('ä')`),
//!     which the API's ASCII-only name dedup does NOT — so
//!     [`resolve_tag_ids`] resolves in `lower(name)`-sorted order
//!     (deterministic lock ordering) and dedups the RESOLVED IDS
//!     (["Ä", "ä"] collapses to one tag, first casing canonical — never
//!     a UNIQUE-violation 500; the link insert carries an
//!     `ON CONFLICT DO NOTHING` backstop on top).
//!   * Tags are NEVER DELETED in this phase (no delete endpoint — an
//!     unused tag just sits; the tag pages render a zero count). A
//!     deleted statement CASCADEs its LINKS away; the tags survive.

use std::collections::HashSet;

use axum::{extract::Path, extract::State, Json};
use uuid::Uuid;

use crate::error::ApiError;
use crate::models::Tag;
use crate::state::AppState;

/// The per-statement tag cap (documented): a statement carries at most
/// this many tags — more is a 400. The bound is an API rule (the DB owns
/// the pair invariant via UNIQUE, not a trigger).
pub const MAX_TAGS_PER_STATEMENT: usize = 10;

/// The tag-name length cap (documented; mirrors the migration-0015
/// `char_length(name) BETWEEN 1 AND 50` CHECK — the API trims +
/// validates, the CHECK is the backstop).
pub const MAX_TAG_NAME_LEN: usize = 50;

/// Trim + validate + case-insensitively dedup a requested tag-name list.
/// Rules (documented):
///   * every name is trimmed; an empty name is a 400,
///   * a name over [`MAX_TAG_NAME_LEN`] characters is a 400,
///   * duplicates collapse case-insensitively — the FIRST casing wins
///     (the canonical name the API stores/returns),
///   * more than [`MAX_TAGS_PER_STATEMENT`] distinct tags is a 400.
///
/// Pure (no DB) — shared by the authoring validation (create/update) and
/// the curation approve override.
pub fn normalize_tag_names(raw: &[String]) -> Result<Vec<String>, ApiError> {
    let mut out: Vec<String> = Vec::new();
    for name in raw {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(ApiError::BadRequest(
                "tag names must not be empty".to_string(),
            ));
        }
        if trimmed.chars().count() > MAX_TAG_NAME_LEN {
            return Err(ApiError::BadRequest(format!(
                "tag names must be at most {MAX_TAG_NAME_LEN} characters"
            )));
        }
        // Case-insensitive dedup — the first casing is canonical.
        if !out.iter().any(|t| t.eq_ignore_ascii_case(trimmed)) {
            out.push(trimmed.to_string());
        }
    }
    if out.len() > MAX_TAGS_PER_STATEMENT {
        return Err(ApiError::BadRequest(format!(
            "a statement may carry at most {MAX_TAGS_PER_STATEMENT} tags"
        )));
    }
    Ok(out)
}

/// Resolve tag NAMES to tag ids, creating the missing ones (the
/// assign-or-create rule). Case-insensitive match on `lower(name)` — an
/// existing tag wins over creating a case-variant; a genuinely new name
/// is created with an auto-generated slug (collision suffixes follow the
/// statement-slug pattern).
///
/// TWO DOCUMENTED GUARANTEES (the Phase 28 review fixes):
///   * **Deterministic lock ordering** — the names resolve in
///     `lower(name)`-SORTED order (a STABLE sort), so two concurrent
///     transactions carrying overlapping NEW tag names acquire their
///     speculative-insert locks in the SAME order — a lock cycle (the
///     deadlock Postgres would otherwise detect and abort one transaction
///     of) is impossible by construction. Names that fold equal under
///     `lower()` keep their input order (stable), so the FIRST casing of
///     a folded pair stays canonical.
///   * **Id-level dedup** — the DB's collation can fold NON-ASCII case
///     (`lower('Ä') = lower('ä')` under the deployment's en_US.utf8), so
///     two names that [`normalize_tag_names`]'s ASCII-only dedup keeps
///     distinct can resolve to the SAME tag id. The returned ids are
///     deduped (first occurrence wins — the collapse semantics), so the
///     caller's link set is collision-free BY CONSTRUCTION: a plain
///     insert into UNIQUE (statement_id, tag_id) would 500, and the
///     Phase 26 favourites stance is that the constraint is the
///     invariant, never a 500. (The link insert carries an
///     `ON CONFLICT DO NOTHING` backstop on top — see
///     [`set_statement_tags`].)
///
/// The insert race is handled, never 500s: `ON CONFLICT DO NOTHING`
/// covers every unique constraint (exact name, `lower(name)`, slug) — a
/// lost race re-resolves (the winner's row is found by `lower(name)`, or
/// the slug loop retries). Runs inside the CALLER's transaction (the
/// authoring create/update + the curation override both commit atomically
/// with the rest of their work).
pub async fn resolve_tag_ids(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    names: &[String],
) -> Result<Vec<Uuid>, ApiError> {
    // Deterministic lock ordering (documented above): a STABLE sort by the
    // lowercased name — names that fold equal under lower() keep their
    // input order, so the first casing of a folded pair stays canonical.
    let mut order: Vec<usize> = (0..names.len()).collect();
    order.sort_by(|&a, &b| names[a].to_lowercase().cmp(&names[b].to_lowercase()));

    let mut resolved = Vec::with_capacity(names.len());
    for i in order {
        resolved.push(resolve_tag_id(tx, &names[i]).await?);
    }

    // Id-level dedup (documented above): first occurrence wins — the
    // Unicode case-variant collapse (["Ä", "ä"] → one tag).
    let mut seen = HashSet::new();
    let mut ids = Vec::with_capacity(resolved.len());
    for id in resolved {
        if seen.insert(id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

async fn resolve_tag_id(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    name: &str,
) -> Result<Uuid, ApiError> {
    // 1. Case-insensitive match — the canonical name wins.
    if let Some(id) = find_tag_id(tx, name).await? {
        return Ok(id);
    }

    // 2. Create — slug collision suffix loop; ON CONFLICT DO NOTHING is
    //    the race backstop (a concurrent create of the same name, exact
    //    or case-variant, wins and step 1's re-check finds it; a slug
    //    collision just advances the suffix).
    let base = crate::validation::generate_slug(name);
    let mut candidate = base.clone();
    let mut n = 2;
    loop {
        let inserted = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tags (name, slug) VALUES ($1, $2) ON CONFLICT DO NOTHING RETURNING id",
        )
        .bind(name)
        .bind(&candidate)
        .fetch_optional(&mut **tx)
        .await
        .map_err(ApiError::internal)?;
        if let Some(id) = inserted {
            return Ok(id);
        }
        if let Some(id) = find_tag_id(tx, name).await? {
            return Ok(id);
        }
        candidate = format!("{base}-{n}");
        n += 1;
        if n > 500 {
            // Pathological case — mirrors the statement-slug resolve loop.
            return Err(ApiError::Internal(
                "tag slug generation exhausted".to_string(),
            ));
        }
    }
}

async fn find_tag_id(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    name: &str,
) -> Result<Option<Uuid>, ApiError> {
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM tags WHERE lower(name) = lower($1)")
        .bind(name)
        .fetch_optional(&mut **tx)
        .await
        .map_err(ApiError::internal)
}

/// Replace a statement's tag links with exactly `tag_ids` (delete +
/// insert, in the caller's transaction). The authoring PUT is a full
/// replacement (the form always sends the full set) and the curator's
/// approve override is an explicit replacement — both ride this.
pub async fn set_statement_tags(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    statement_id: Uuid,
    tag_ids: &[Uuid],
) -> Result<(), ApiError> {
    sqlx::query("DELETE FROM statement_tags WHERE statement_id = $1")
        .bind(statement_id)
        .execute(&mut **tx)
        .await
        .map_err(ApiError::internal)?;
    for tag_id in tag_ids {
        // ON CONFLICT DO NOTHING: the belt-and-braces backstop of the
        // id-level dedup in [`resolve_tag_ids`] — even a caller passing a
        // duplicated id set cannot hit UNIQUE (statement_id, tag_id) (the
        // Phase 26 favourites stance: the constraint is the invariant,
        // never a 500).
        sqlx::query(
            "INSERT INTO statement_tags (statement_id, tag_id) VALUES ($1, $2) \
             ON CONFLICT (statement_id, tag_id) DO NOTHING",
        )
        .bind(statement_id)
        .bind(tag_id)
        .execute(&mut **tx)
        .await
        .map_err(ApiError::internal)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- endpoints

/// Row shape of the tag SELECT below (name + slug + the statement count).
#[derive(sqlx::FromRow)]
struct TagRow {
    name: String,
    slug: String,
    statement_count: i64,
}

/// The tag SELECT (shared by the list + the single-tag endpoint). The
/// count follows the BROWSE VISIBILITY RULE (published + open —
/// documented): drafts/closed never surface anywhere public, so the count
/// always matches what the `/tags/{slug}` page and the `?tag=` browse
/// filter list.
const TAG_SELECT: &str = "
    SELECT t.name, t.slug,
           (SELECT COUNT(*)::bigint FROM statement_tags st
              JOIN statements s ON s.id = st.statement_id
             WHERE st.tag_id = t.id AND s.status = 'published' AND s.closed_at IS NULL) AS statement_count
    FROM tags t
";

/// GET /api/tags — the tag vocabulary (PUBLIC — no auth; the authoring
/// UI's tag picker + the browse tag filter + the tag-page surfaces all
/// read it). Ordered by name.
pub async fn list_tags(State(state): State<AppState>) -> Result<Json<Vec<Tag>>, ApiError> {
    let rows =
        sqlx::query_as::<_, TagRow>(&format!("{TAG_SELECT} ORDER BY t.name ASC, t.slug ASC"))
            .fetch_all(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    Ok(Json(
        rows.into_iter()
            .map(|r| Tag {
                name: r.name,
                slug: r.slug,
                statement_count: r.statement_count,
            })
            .collect(),
    ))
}

/// GET /api/tags/{slug} — a single tag (PUBLIC). Unknown slug → 404
/// (the `/tags/{slug}` page renders its not-found state from it).
pub async fn get_tag(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<Tag>, ApiError> {
    let row = sqlx::query_as::<_, TagRow>(&format!("{TAG_SELECT} WHERE t.slug = $1"))
        .bind(&slug)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::NotFound("tag not found".to_string()))?;
    Ok(Json(Tag {
        name: row.name,
        slug: row.slug,
        statement_count: row.statement_count,
    }))
}
