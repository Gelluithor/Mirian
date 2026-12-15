//! JSON API under `/api`.

use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;

use crate::AppState;
use crate::error::ApiError;

/// API routes. State-changing requests pass the CSRF check; active sessions slide.
pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .route("/audit", get(crate::audit::list))
        .merge(crate::auth::handlers::router())
        .merge(crate::auth::totp::router())
        .merge(crate::node::handlers::router())
        .merge(crate::control::handlers::router())
        .merge(crate::install::handlers::router())
        .merge(crate::install::updates::router())
        .merge(crate::alerts::handlers::router())
        .merge(crate::remote::router())
        .merge(crate::upgrade::router())
        .fallback(not_found)
        .layer(axum::middleware::from_fn_with_state(
            state,
            crate::auth::session::refresh,
        ))
        .layer(axum::middleware::from_fn(crate::security::csrf))
}

/// Response of `GET /api/health`.
#[derive(Debug, Serialize)]
pub struct Health {
    pub status: &'static str,
    pub version: &'static str,
}

async fn health() -> Json<Health> {
    Json(Health {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
    })
}

async fn not_found() -> ApiError {
    ApiError::NotFound
}
