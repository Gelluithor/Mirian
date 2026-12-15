//! Audit log: who did what, when and from where.

use std::net::IpAddr;

use axum::Json;
use axum::extract::{Query, State};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::session::CurrentUser;
use crate::db;
use crate::error::ApiError;

/// Records an action. Never pass secrets in `detail`.
pub async fn record(
    db: &SqlitePool,
    actor: Option<&str>,
    action: &str,
    detail: Option<&str>,
    ip: Option<IpAddr>,
) {
    let result =
        sqlx::query("INSERT INTO audit_log (at, actor, action, detail, ip) VALUES (?, ?, ?, ?, ?)")
            .bind(db::now())
            .bind(actor.map(|a| truncate(a, 64)))
            .bind(action)
            .bind(detail.map(|d| truncate(d, 500)))
            .bind(ip.map(|ip| ip.to_string()))
            .execute(db)
            .await;
    if let Err(err) = result {
        tracing::error!(error = %err, action, "cannot write audit log");
    }
}

fn truncate(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

/// One audit log entry.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Entry {
    pub id: i64,
    pub at: i64,
    pub actor: Option<String>,
    pub action: String,
    pub detail: Option<String>,
    pub ip: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    before: Option<i64>,
    limit: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct ListResponse {
    entries: Vec<Entry>,
    /// Pass as `before` to get the next (older) page; absent on the last page.
    next_before: Option<i64>,
}

/// `GET /api/audit`: newest first, paged.
///
/// # Errors
/// 401 without a session; 500 on database errors.
pub async fn list(
    State(state): State<AppState>,
    _user: CurrentUser,
    Query(query): Query<ListQuery>,
) -> Result<Json<ListResponse>, ApiError> {
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let before = query.before.unwrap_or(i64::MAX);
    let entries: Vec<Entry> = sqlx::query_as(
        "SELECT id, at, actor, action, detail, ip FROM audit_log
         WHERE id < ? ORDER BY id DESC LIMIT ?",
    )
    .bind(before)
    .bind(limit)
    .fetch_all(&state.db)
    .await
    .map_err(anyhow::Error::from)?;
    let full_page = i64::try_from(entries.len()).unwrap_or(0) == limit;
    let next_before = if full_page {
        entries.last().map(|e| e.id)
    } else {
        None
    };
    Ok(Json(ListResponse {
        entries,
        next_before,
    }))
}
