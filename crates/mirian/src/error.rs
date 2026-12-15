//! API error type with user-readable JSON responses.
//!
//! Every error carries a stable machine-readable `code` that the frontend maps to a
//! localized message, plus an English fallback `message`.

use std::time::Duration;

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;

/// Errors returned by API handlers.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("not found")]
    NotFound,
    #[error("{message}")]
    BadRequest { code: &'static str, message: String },
    #[error("authentication required")]
    Unauthorized,
    #[error("invalid username or password")]
    InvalidCredentials,
    #[error("recent password confirmation required")]
    ReauthRequired,
    #[error("{message}")]
    Forbidden {
        code: &'static str,
        message: &'static str,
    },
    #[error("{message}")]
    Conflict {
        code: &'static str,
        message: &'static str,
    },
    /// Bitcoin Core or electrs did not answer as expected (502).
    #[error("{message}")]
    Upstream { code: &'static str, message: String },
    #[error("too many attempts")]
    TooManyAttempts { retry_after: Duration },
    #[error("internal error")]
    Internal(#[from] anyhow::Error),
}

impl ApiError {
    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self::BadRequest {
            code,
            message: message.into(),
        }
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(err: sqlx::Error) -> Self {
        Self::Internal(err.into())
    }
}

#[derive(Debug, Serialize)]
struct ErrorBody<'a> {
    error: ErrorDetail<'a>,
}

#[derive(Debug, Serialize)]
struct ErrorDetail<'a> {
    code: &'a str,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_after: Option<u64>,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut retry_after = None;
        let (status, code, message): (StatusCode, &str, String) = match &self {
            Self::NotFound => (StatusCode::NOT_FOUND, "not_found", "Not found".into()),
            Self::BadRequest { code, message } => (StatusCode::BAD_REQUEST, code, message.clone()),
            Self::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "Please sign in.".into(),
            ),
            Self::InvalidCredentials => (
                StatusCode::UNAUTHORIZED,
                "invalid_credentials",
                "Invalid username or password.".into(),
            ),
            Self::ReauthRequired => (
                StatusCode::FORBIDDEN,
                "reauth_required",
                "Please confirm your password to continue.".into(),
            ),
            Self::Forbidden { code, message } => (StatusCode::FORBIDDEN, code, (*message).into()),
            Self::Conflict { code, message } => (StatusCode::CONFLICT, code, (*message).into()),
            Self::Upstream { code, message } => (StatusCode::BAD_GATEWAY, code, message.clone()),
            Self::TooManyAttempts { retry_after: wait } => {
                let secs = wait.as_secs().max(1);
                retry_after = Some(secs);
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    "too_many_attempts",
                    format!("Too many attempts. Try again in {secs} s."),
                )
            }
            Self::Internal(err) => {
                tracing::error!("internal error: {err:#}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "Something went wrong on the server. Details are in the server log.".into(),
                )
            }
        };
        let body = ErrorBody {
            error: ErrorDetail {
                code,
                message: &message,
                retry_after,
            },
        };
        let mut response = (status, Json(body)).into_response();
        if let Some(secs) = retry_after
            && let Ok(value) = HeaderValue::from_str(&secs.to_string())
        {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        response
    }
}
