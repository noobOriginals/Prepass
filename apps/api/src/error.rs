//! Shared API error type: every handler returns `Result<_, ApiError>` and the
//! wire format is always `{"error": {"code": ..., "message": ...}}`.
//!
//! Status mapping:
//!   BadRequest → 400, Unauthorized → 401, SessionExpired → 401,
//!   Forbidden → 403, Conflict → 409, NotFound → 404,
//!   TooManyRequests → 429, PayloadTooLarge → 413,
//!   ServiceUnavailable → 503, Internal → 500.
//!
//! Internal errors never leak their detail to the client: the real cause is
//! logged server-side and a generic message is returned.

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Unauthorized(String),
    /// The token was validly signed but no longer matches the user's
    /// session state (e.g. their password changed since it was issued —
    /// `auth_version` mismatch). Distinguishable from `unauthorized` so the
    /// frontend can show a "session expired" notice instead of a generic
    /// sign-in prompt.
    #[error("{0}")]
    SessionExpired(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    NotFound(String),
    /// Rate-limited (docs/PLAN.md §1 decision 11).
    #[error("{0}")]
    TooManyRequests(String),
    /// The uploaded body exceeds the configured limit.
    #[error("{0}")]
    PayloadTooLarge(String),
    /// A dependency the endpoint needs (e.g. the judging queue) is
    /// unavailable. The client may retry later.
    #[error("{0}")]
    ServiceUnavailable(String),
    /// The stored detail is for logs only; the client sees a generic message.
    #[error("internal server error")]
    Internal(String),
}

impl ApiError {
    /// Build an Internal error from any displayable value. The detail is
    /// logged; the client only ever sees "internal server error".
    pub fn internal(err: impl std::fmt::Display) -> Self {
        tracing::error!(err = %err, "internal API error");
        ApiError::Internal(err.to_string())
    }

    fn status(&self) -> StatusCode {
        match self {
            ApiError::BadRequest(_) => StatusCode::BAD_REQUEST,
            ApiError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            ApiError::SessionExpired(_) => StatusCode::UNAUTHORIZED,
            ApiError::Forbidden(_) => StatusCode::FORBIDDEN,
            ApiError::Conflict(_) => StatusCode::CONFLICT,
            ApiError::NotFound(_) => StatusCode::NOT_FOUND,
            ApiError::TooManyRequests(_) => StatusCode::TOO_MANY_REQUESTS,
            ApiError::PayloadTooLarge(_) => StatusCode::PAYLOAD_TOO_LARGE,
            ApiError::ServiceUnavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            ApiError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    fn code(&self) -> &'static str {
        match self {
            ApiError::BadRequest(_) => "bad_request",
            ApiError::Unauthorized(_) => "unauthorized",
            ApiError::SessionExpired(_) => "session_expired",
            ApiError::Forbidden(_) => "forbidden",
            ApiError::Conflict(_) => "conflict",
            ApiError::NotFound(_) => "not_found",
            ApiError::TooManyRequests(_) => "rate_limited",
            ApiError::PayloadTooLarge(_) => "payload_too_large",
            ApiError::ServiceUnavailable(_) => "service_unavailable",
            ApiError::Internal(_) => "internal",
        }
    }

    /// Client-safe message. Internal variants hide their detail.
    fn message(&self) -> String {
        self.to_string()
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = json!({
            "error": {
                "code": self.code(),
                "message": self.message(),
            }
        });
        (self.status(), Json(body)).into_response()
    }
}
