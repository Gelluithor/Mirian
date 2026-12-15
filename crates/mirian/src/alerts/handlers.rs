//! API for alerts: rules, channels (with a test message) and history.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::channels::{self, ChannelConfig};
use super::rules::Rules;
use crate::AppState;
use crate::auth::session::{ClientIp, CurrentUser};
use crate::error::ApiError;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/alerts", get(overview))
        .route("/alerts/rules", put(save_rules))
        .route("/alerts/channels", post(create_channel))
        .route(
            "/alerts/channels/{id}",
            put(update_channel).delete(delete_channel),
        )
        .route("/alerts/channels/{id}/test", post(test_channel))
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct Event {
    id: i64,
    rule: String,
    severity: String,
    title: String,
    body: String,
    started_at: i64,
    resolved_at: Option<i64>,
    delivery: Option<String>,
}

async fn overview(
    State(state): State<AppState>,
    _user: CurrentUser,
) -> Result<Json<Value>, ApiError> {
    let rules = Rules::load(&state.db).await?;
    let channels: Vec<Value> = channels::list(&state.db)
        .await?
        .iter()
        .map(channels::Channel::public)
        .collect();
    let events: Vec<Event> = sqlx::query_as(
        "SELECT id, rule, severity, title, body, started_at, resolved_at, delivery \
         FROM alert_events ORDER BY resolved_at IS NOT NULL, id DESC LIMIT 50",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!({
        "rules": rules,
        "channels": channels,
        "events": events,
    })))
}

async fn save_rules(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Json(rules): Json<Rules>,
) -> Result<Json<Rules>, ApiError> {
    rules
        .validate()
        .map_err(|message| ApiError::bad_request("invalid_rules", message))?;
    rules.save(&state.db).await?;
    crate::audit::record(
        &state.db,
        Some(&user.username),
        "alerts.rules_saved",
        None,
        ip,
    )
    .await;
    Ok(Json(rules))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChannelRequest {
    name: String,
    #[serde(default = "enabled")]
    enabled: bool,
    config: ChannelConfig,
}

fn enabled() -> bool {
    true
}

fn check_channel(request: &ChannelRequest) -> Result<String, ApiError> {
    let name = request.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(ApiError::bad_request(
            "invalid_channel",
            "Give the channel a name (up to 60 characters).",
        ));
    }
    request
        .config
        .validate()
        .map_err(|message| ApiError::bad_request("invalid_channel", message))?;
    Ok(name.to_owned())
}

/// Adding or changing a channel decides where information about the node
/// goes, so it needs the password again.
async fn create_channel(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Json(request): Json<ChannelRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    user.require_recent_auth()?;
    let name = check_channel(&request)?;
    let id = channels::insert(&state.db, &name, request.enabled, &request.config).await?;
    let detail = format!("{} ({})", name, request.config.kind());
    crate::audit::record(
        &state.db,
        Some(&user.username),
        "alerts.channel_added",
        Some(&detail),
        ip,
    )
    .await;
    let channel = channels::get(&state.db, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok((StatusCode::CREATED, Json(channel.public())))
}

async fn update_channel(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Path(id): Path<i64>,
    Json(mut request): Json<ChannelRequest>,
) -> Result<Json<Value>, ApiError> {
    user.require_recent_auth()?;
    let old = channels::get(&state.db, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    request.config.keep_secrets(&old.config);
    let name = check_channel(&request)?;
    channels::update(&state.db, id, &name, request.enabled, &request.config).await?;
    crate::audit::record(
        &state.db,
        Some(&user.username),
        "alerts.channel_changed",
        Some(&name),
        ip,
    )
    .await;
    let channel = channels::get(&state.db, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(channel.public()))
}

async fn delete_channel(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let channel = channels::get(&state.db, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    channels::delete(&state.db, id).await?;
    crate::audit::record(
        &state.db,
        Some(&user.username),
        "alerts.channel_removed",
        Some(&channel.name),
        ip,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, Default)]
struct TestRequest {
    #[serde(default)]
    language: Option<String>,
}

async fn test_channel(
    State(state): State<AppState>,
    _user: CurrentUser,
    Path(id): Path<i64>,
    body: Option<Json<TestRequest>>,
) -> Result<Json<Value>, ApiError> {
    let channel = channels::get(&state.db, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let czech = body
        .and_then(|Json(b)| b.language)
        .is_some_and(|l| l == "cs");
    match channels::test(&state.db, &channels::client(), &channel, czech).await {
        Ok(()) => Ok(Json(json!({ "sent": true }))),
        Err(message) => Err(ApiError::Upstream {
            code: "channel_failed",
            message,
        }),
    }
}
