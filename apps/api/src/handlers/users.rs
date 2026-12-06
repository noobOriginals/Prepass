//! User administration handlers (admin-only).

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    Json,
};
use serde::Deserialize;

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::models::{Role, User};
use crate::pagination::{Page, Pagination};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct ListUsersQuery {
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub per_page: Option<i64>,
    #[serde(default)]
    pub role: Option<String>,
}

/// GET /api/users — list users with pagination + optional role filter.
///
/// Admin only. Never returns password hashes.
pub async fn list_users(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListUsersQuery>,
) -> Result<Json<Page<User>>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    caller.require_role(&[Role::Admin])?;

    let pagination = Pagination::new(query.page, query.per_page)?;
    let (total, items) = match query.role.as_deref() {
        Some(role) => {
            let role = role
                .parse::<Role>()
                .map_err(|_| ApiError::BadRequest("invalid role filter".to_string()))?;
            let items = sqlx::query_as::<_, User>(
                "SELECT id, email, handle, role, created_at FROM users WHERE role = $1
                 ORDER BY created_at DESC, id DESC
                 LIMIT $2 OFFSET $3",
            )
            .bind(role)
            .bind(pagination.limit())
            .bind(pagination.offset())
            .fetch_all(&state.pool)
            .await
            .map_err(ApiError::internal)?;

            let total = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM users WHERE role = $1")
                .bind(role)
                .fetch_one(&state.pool)
                .await
                .map_err(ApiError::internal)?;

            (total, items)
        }
        None => {
            let items = sqlx::query_as::<_, User>(
                "SELECT id, email, handle, role, created_at FROM users
                 ORDER BY created_at DESC, id DESC
                 LIMIT $1 OFFSET $2",
            )
            .bind(pagination.limit())
            .bind(pagination.offset())
            .fetch_all(&state.pool)
            .await
            .map_err(ApiError::internal)?;

            let total = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM users")
                .fetch_one(&state.pool)
                .await
                .map_err(ApiError::internal)?;

            (total, items)
        }
    };

    Ok(Json(Page {
        items,
        page: pagination.page,
        per_page: pagination.per_page,
        total,
    }))
}
