//! API for operating the node: services, logs, configuration files, peers and
//! exporting the panel's settings.

use std::convert::Infallible;
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use mirian_helper::ConfigFile;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio_stream::Stream;
use tokio_stream::wrappers::ReceiverStream;

use super::Service;
use super::config::{self, Context, Located, Problem, Severity, Writer};
use super::logs::{self, Source};
use super::services::{self, Action, ServiceError, ServiceStatus};
use crate::AppState;
use crate::alerts::channels::{self, ChannelConfig};
use crate::alerts::rules::Rules;
use crate::auth::session::{self, ClientIp, CurrentUser};
use crate::error::ApiError;
use crate::node::Connection;
use crate::node::conf::BitcoinConf;
use crate::node::rpc::RpcClient;

/// Older versions of a configuration file kept for restoring.
const KEPT_VERSIONS: i64 = 20;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/services", get(list_services))
        .route("/services/{service}/{action}", post(service_action))
        .route("/logs/{service}", get(follow_logs))
        .route("/config/{file}", get(read_config).put(save_config))
        .route("/config/{file}/check", post(check_config))
        .route("/config/{file}/versions", get(list_versions))
        .route("/config/{file}/versions/{id}", get(read_version))
        .route("/bitcoin/peers/{id}/disconnect", post(disconnect_peer))
        .route("/bitcoin/bans", get(list_bans).post(add_ban))
        .route("/bitcoin/bans/remove", post(remove_ban))
        .route("/settings/export", get(export_settings))
        .route("/settings/import", post(import_settings))
}

fn service_from(slug: &str) -> Result<Service, ApiError> {
    Service::from_slug(slug).ok_or(ApiError::NotFound)
}

fn service_error(err: &ServiceError) -> ApiError {
    ApiError::Upstream {
        code: err.code(),
        message: err.to_string(),
    }
}

async fn require_connection(state: &AppState) -> Result<Connection, ApiError> {
    Connection::load(&state.db)
        .await?
        .ok_or(ApiError::Conflict {
            code: "not_connected",
            message: "No node is connected yet.",
        })
}

// --- Services ---------------------------------------------------------------------------

async fn list_services(
    State(state): State<AppState>,
    _user: CurrentUser,
) -> Json<Vec<ServiceStatus>> {
    let (bitcoind, electrs) = tokio::join!(
        services::status(&state.tools, Service::Bitcoind),
        services::status(&state.tools, Service::Electrs)
    );
    Json(vec![bitcoind, electrs])
}

/// Starting needs only the session; stopping and restarting interrupt the node, so they
/// need a recent password entry.
async fn service_action(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Path((service, action)): Path<(String, String)>,
) -> Result<Json<ServiceStatus>, ApiError> {
    let service = service_from(&service)?;
    let action = match action.as_str() {
        "start" => Action::Start,
        "stop" => Action::Stop,
        "restart" => Action::Restart,
        _ => return Err(ApiError::NotFound),
    };
    if action != Action::Start {
        user.require_recent_auth()?;
    }
    let result = services::act(&state.tools, service, action).await;
    let verb = match action {
        Action::Start => "service.start",
        Action::Stop => "service.stop",
        Action::Restart => "service.restart",
    };
    let detail = match &result {
        Ok(()) => service.unit().to_owned(),
        Err(e) => format!("{} (failed: {})", service.unit(), e.code()),
    };
    crate::audit::record(&state.db, Some(&user.username), verb, Some(&detail), ip).await;
    result.map_err(|e| service_error(&e))?;
    state.monitor.reload();
    Ok(Json(services::status(&state.tools, service).await))
}

// --- Logs -------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct LogQuery {
    #[serde(default = "default_lines")]
    lines: usize,
    /// `journal`, `file` or empty for the best available.
    #[serde(default)]
    source: Option<String>,
}

fn default_lines() -> usize {
    500
}

/// Bitcoin Core's `debug.log`, honouring `debuglogfile`.
fn debug_log_path(connection: &Connection, conf: &BitcoinConf) -> PathBuf {
    let mut dir = connection.bitcoin_datadir.clone();
    if let Some(sub) = connection.network.subdir() {
        dir.push(sub);
    }
    match conf.get(connection.network, "debuglogfile") {
        Some(file) if !file.is_empty() && file != "0" => dir.join(file),
        _ => dir.join("debug.log"),
    }
}

async fn follow_logs(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(service): Path<String>,
    Query(query): Query<LogQuery>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let service = service_from(&service)?;
    let lines = query.lines.clamp(1, 5000);
    let file = match service {
        Service::Bitcoind => match Connection::load(&state.db).await? {
            Some(connection) => {
                let conf = config::load_bitcoin_conf(&state.tools, &connection)
                    .await
                    .unwrap_or_default();
                Some(debug_log_path(&connection, &conf))
            }
            None => None,
        }
        // Only a log file is shown, whatever debuglogfile says.
        .filter(|p| p.extension().is_some_and(|e| e == "log"))
        .filter(|p| std::fs::File::open(p).is_ok()),
        Service::Electrs => None,
    };
    let file_available = file.is_some();
    let source = match (query.source.as_deref(), file) {
        (Some("journal"), _) | (_, None) => Source::Journal(service),
        (_, Some(path)) => Source::File(path),
    };
    let info = json!({
        "source": source.kind(),
        "path": match &source {
            Source::File(p) => Some(p.display().to_string()),
            Source::Journal(_) => None,
        },
        "file_available": file_available,
    });
    let mut log = logs::follow(&state.tools, source, lines);
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    let db = state.db.clone();
    tokio::spawn(async move {
        if let Ok(event) = Event::default().event("info").json_data(&info)
            && tx.send(Ok(event)).await.is_err()
        {
            return;
        }
        let mut recheck = tokio::time::interval(Duration::from_secs(60));
        recheck.tick().await;
        loop {
            tokio::select! {
                message = log.recv() => {
                    let event = match message {
                        Some(logs::Message::Lines(lines)) => {
                            Event::default().event("lines").json_data(&lines)
                        }
                        Some(logs::Message::End(code)) => {
                            Event::default().event("end").json_data(json!({ "code": code }))
                        }
                        None => return,
                    };
                    if let Ok(event) = event
                        && tx.send(Ok(event)).await.is_err()
                    {
                        return;
                    }
                }
                _ = recheck.tick() => {
                    if !session::is_active(&db, user.session_id).await {
                        return;
                    }
                }
                () = tx.closed() => return,
            }
        }
    });
    Ok(Sse::new(ReceiverStream::new(rx)).keep_alive(KeepAlive::default()))
}

// --- Configuration files ----------------------------------------------------------------

fn file_from(slug: &str) -> Result<ConfigFile, ApiError> {
    match slug {
        "bitcoin" => Ok(ConfigFile::Bitcoin),
        "electrs" => Ok(ConfigFile::Electrs),
        _ => Err(ApiError::NotFound),
    }
}

fn file_slug(file: ConfigFile) -> &'static str {
    match file {
        ConfigFile::Bitcoin => "bitcoin",
        ConfigFile::Electrs => "electrs",
    }
}

fn service_of(file: ConfigFile) -> Service {
    match file {
        ConfigFile::Bitcoin => Service::Bitcoind,
        ConfigFile::Electrs => Service::Electrs,
    }
}

fn hash(content: &str) -> String {
    hex::encode(Sha256::digest(content.as_bytes()))
}

fn lint(file: ConfigFile, content: &str, connection: &Connection) -> Vec<Problem> {
    let ctx = Context {
        network: connection.network,
        electrs_used: connection.electrs_addr.is_some(),
    };
    match file {
        ConfigFile::Bitcoin => config::lint_bitcoin(content, ctx),
        ConfigFile::Electrs => config::lint_electrs(content, ctx),
    }
}

/// Reads the current file; `Ok(None)` when it does not exist.
async fn read_current(
    state: &AppState,
    located: &Located,
    file: ConfigFile,
) -> Result<Option<String>, ApiError> {
    config::read(&state.tools, located, file)
        .await
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::PermissionDenied => ApiError::Forbidden {
                code: "config_unreadable",
                message: "The panel may not read this file. Add its user to the node's group.",
            },
            _ => ApiError::bad_request("config_unreadable", e.to_string()),
        })
}

#[derive(Debug, Serialize)]
struct ConfigView {
    file: &'static str,
    path: Option<String>,
    writer: Writer,
    exists: bool,
    content: String,
    hash: String,
    problems: Vec<Problem>,
    service: Service,
}

async fn read_config(
    State(state): State<AppState>,
    _user: CurrentUser,
    Path(file): Path<String>,
) -> Result<Json<ConfigView>, ApiError> {
    let file = file_from(&file)?;
    let connection = require_connection(&state).await?;
    let located = config::locate(&state.tools, &connection, file).await;
    let current = read_current(&state, &located, file).await?;
    let content = current.clone().unwrap_or_default();
    Ok(Json(ConfigView {
        file: file_slug(file),
        path: located.path.as_ref().map(|p| p.display().to_string()),
        writer: located.writer,
        exists: current.is_some(),
        problems: lint(file, &content, &connection),
        hash: hash(&content),
        content,
        service: service_of(file),
    }))
}

#[derive(Debug, Deserialize)]
struct CheckRequest {
    content: String,
}

#[derive(Debug, Serialize)]
struct CheckResponse {
    problems: Vec<Problem>,
    diff: Vec<Vec<config::DiffLine>>,
}

async fn check_config(
    State(state): State<AppState>,
    _user: CurrentUser,
    Path(file): Path<String>,
    Json(request): Json<CheckRequest>,
) -> Result<Json<CheckResponse>, ApiError> {
    let file = file_from(&file)?;
    let connection = require_connection(&state).await?;
    let located = config::locate(&state.tools, &connection, file).await;
    let current = read_current(&state, &located, file)
        .await?
        .unwrap_or_default();
    Ok(Json(CheckResponse {
        problems: lint(file, &request.content, &connection),
        diff: config::diff(&current, &request.content),
    }))
}

#[derive(Debug, Deserialize)]
struct SaveRequest {
    content: String,
    /// Hash of the content the user started from; refuses to overwrite other changes.
    base_hash: String,
    #[serde(default)]
    restart: bool,
}

#[derive(Debug, Serialize)]
struct SaveResponse {
    saved: bool,
    hash: String,
    restarted: Option<bool>,
    restart_error: Option<String>,
}

async fn save_config(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Path(file): Path<String>,
    Json(request): Json<SaveRequest>,
) -> Result<Response, ApiError> {
    let file = file_from(&file)?;
    user.require_recent_auth()?;
    let connection = require_connection(&state).await?;
    let problems = lint(file, &request.content, &connection);
    if problems.iter().any(|p| p.severity == Severity::Error) {
        let body = json!({
            "error": {
                "code": "config_invalid",
                "message": "The file has errors; fix them before saving.",
            },
            "problems": problems,
        });
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, Json(body)).into_response());
    }
    let located = config::locate(&state.tools, &connection, file).await;
    let path = located
        .path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let current = read_current(&state, &located, file).await?;
    if hash(current.as_deref().unwrap_or_default()) != request.base_hash {
        return Err(ApiError::Conflict {
            code: "config_changed",
            message: "The file was changed meanwhile. Reload it and apply your edits again.",
        });
    }
    config::save(&state.tools, &located, file, request.content.clone())
        .await
        .map_err(|e| match e {
            config::SaveError::ReadOnly => ApiError::Forbidden {
                code: "config_read_only",
                message: "This file cannot be saved from the panel; set up mirian-helper.",
            },
            config::SaveError::Refused(message) => ApiError::bad_request("config_refused", message),
            config::SaveError::Helper(message) => ApiError::Upstream {
                code: "helper_failed",
                message,
            },
        })?;
    if let Some(previous) = current {
        store_version(&state, file, &path, &previous, &user.username).await?;
    }
    crate::audit::record(
        &state.db,
        Some(&user.username),
        "config.saved",
        Some(&path),
        ip,
    )
    .await;

    let mut response = SaveResponse {
        saved: true,
        hash: hash(&request.content),
        restarted: None,
        restart_error: None,
    };
    if request.restart {
        let service = service_of(file);
        let result = services::act(&state.tools, service, Action::Restart).await;
        let detail = match &result {
            Ok(()) => service.unit().to_owned(),
            Err(e) => format!("{} (failed: {})", service.unit(), e.code()),
        };
        crate::audit::record(
            &state.db,
            Some(&user.username),
            "service.restart",
            Some(&detail),
            ip,
        )
        .await;
        response.restarted = Some(result.is_ok());
        response.restart_error = result.err().map(|e| e.to_string());
    }
    state.monitor.reload();
    Ok(Json(response).into_response())
}

async fn store_version(
    state: &AppState,
    file: ConfigFile,
    path: &str,
    content: &str,
    actor: &str,
) -> Result<(), ApiError> {
    let slug = file_slug(file);
    sqlx::query(
        "INSERT INTO config_versions (file, path, content, saved_at, actor) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(slug)
    .bind(path)
    .bind(content)
    .bind(crate::db::now())
    .bind(actor)
    .execute(&state.db)
    .await?;
    sqlx::query(
        "DELETE FROM config_versions WHERE file = ? AND id NOT IN \
         (SELECT id FROM config_versions WHERE file = ? ORDER BY id DESC LIMIT ?)",
    )
    .bind(slug)
    .bind(slug)
    .bind(KEPT_VERSIONS)
    .execute(&state.db)
    .await?;
    Ok(())
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct VersionInfo {
    id: i64,
    saved_at: i64,
    actor: Option<String>,
    path: String,
}

async fn list_versions(
    State(state): State<AppState>,
    _user: CurrentUser,
    Path(file): Path<String>,
) -> Result<Json<Vec<VersionInfo>>, ApiError> {
    let file = file_from(&file)?;
    let versions = sqlx::query_as(
        "SELECT id, saved_at, actor, path FROM config_versions WHERE file = ? ORDER BY id DESC",
    )
    .bind(file_slug(file))
    .fetch_all(&state.db)
    .await?;
    Ok(Json(versions))
}

async fn read_version(
    State(state): State<AppState>,
    _user: CurrentUser,
    Path((file, id)): Path<(String, i64)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let file = file_from(&file)?;
    let content: Option<String> =
        sqlx::query_scalar("SELECT content FROM config_versions WHERE file = ? AND id = ?")
            .bind(file_slug(file))
            .bind(id)
            .fetch_optional(&state.db)
            .await?;
    let content = content.ok_or(ApiError::NotFound)?;
    Ok(Json(json!({ "content": content })))
}

// --- Peers ------------------------------------------------------------------------------

async fn rpc(state: &AppState) -> Result<RpcClient, ApiError> {
    let connection = require_connection(state).await?;
    Ok(RpcClient::new(
        connection.rpc_addr(),
        connection.cookie_path(),
    )?)
}

fn upstream(err: &crate::node::rpc::RpcError) -> ApiError {
    ApiError::Upstream {
        code: err.code(),
        message: err.to_string(),
    }
}

async fn disconnect_peer(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let client = rpc(&state).await?;
    client
        .call::<serde_json::Value>("disconnectnode", json!(["", id]))
        .await
        .map_err(|e| upstream(&e))?;
    crate::audit::record(
        &state.db,
        Some(&user.username),
        "peer.disconnect",
        Some(&format!("peer {id}")),
        ip,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Serialize, Deserialize)]
#[allow(clippy::struct_field_names, reason = "the names of `listbanned`")]
struct Ban {
    address: String,
    ban_created: Option<i64>,
    banned_until: Option<i64>,
}

async fn list_bans(
    State(state): State<AppState>,
    _user: CurrentUser,
) -> Result<Json<Vec<Ban>>, ApiError> {
    let client = rpc(&state).await?;
    let bans: Vec<Ban> = client
        .call("listbanned", json!([]))
        .await
        .map_err(|e| upstream(&e))?;
    Ok(Json(bans))
}

#[derive(Debug, Deserialize)]
struct BanRequest {
    address: String,
    /// Ban length; 1 hour to 1 year.
    #[serde(default = "default_ban_hours")]
    hours: u64,
}

fn default_ban_hours() -> u64 {
    24
}

/// Accepts an IP address or subnet such as `203.0.113.5` or `2001:db8::/32`; a port
/// (as `getpeerinfo` shows addresses) is dropped.
fn ban_target(address: &str) -> Option<String> {
    let address = address.trim();
    let (host, prefix) = match address.split_once('/') {
        Some((h, p)) => (h, Some(p.parse::<u8>().ok()?)),
        None => (address, None),
    };
    let ip = host
        .parse::<IpAddr>()
        .ok()
        .or_else(|| host.parse::<std::net::SocketAddr>().ok().map(|s| s.ip()))?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    match prefix {
        Some(p) if p > max => None,
        Some(p) => Some(format!("{ip}/{p}")),
        None => Some(ip.to_string()),
    }
}

async fn add_ban(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Json(request): Json<BanRequest>,
) -> Result<StatusCode, ApiError> {
    user.require_recent_auth()?;
    let target = ban_target(&request.address).ok_or_else(|| {
        ApiError::bad_request("address_invalid", "Enter an IP address or a subnet.")
    })?;
    let seconds = request.hours.clamp(1, 24 * 365) * 3600;
    let client = rpc(&state).await?;
    client
        .call::<serde_json::Value>("setban", json!([target, "add", seconds]))
        .await
        .map_err(|e| upstream(&e))?;
    crate::audit::record(
        &state.db,
        Some(&user.username),
        "peer.ban",
        Some(&target),
        ip,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct UnbanRequest {
    address: String,
}

async fn remove_ban(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Json(request): Json<UnbanRequest>,
) -> Result<StatusCode, ApiError> {
    let target = ban_target(&request.address).ok_or_else(|| {
        ApiError::bad_request("address_invalid", "Enter an IP address or a subnet.")
    })?;
    let client = rpc(&state).await?;
    client
        .call::<serde_json::Value>("setban", json!([target, "remove"]))
        .await
        .map_err(|e| upstream(&e))?;
    crate::audit::record(
        &state.db,
        Some(&user.username),
        "peer.unban",
        Some(&target),
        ip,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

// --- Settings export and import ---------------------------------------------------------

const EXPORT_FORMAT: &str = "mirian-settings";

/// Settings that are exported. Accounts, sessions, the audit log and metric history are
/// never part of an export.
const EXPORTED_KEYS: &[&str] = &["node.connection", crate::alerts::rules::SETTINGS_KEY];

/// The key under which alert channels are exported, without their secrets.
const CHANNELS_KEY: &str = "alerts.channels";

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportedChannel {
    name: String,
    enabled: bool,
    config: ChannelConfig,
}

async fn export_settings(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
) -> Result<Response, ApiError> {
    let mut settings = serde_json::Map::new();
    for key in EXPORTED_KEYS {
        let value: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(&state.db)
            .await?;
        if let Some(value) = value.and_then(|v| serde_json::from_str(&v).ok()) {
            settings.insert((*key).to_owned(), value);
        }
    }
    let exported: Vec<ExportedChannel> = channels::list(&state.db)
        .await?
        .into_iter()
        .map(|c| ExportedChannel {
            name: c.name,
            enabled: c.enabled,
            config: c.config.without_secrets(),
        })
        .collect();
    if !exported.is_empty() {
        settings.insert(
            CHANNELS_KEY.to_owned(),
            serde_json::to_value(exported).map_err(|e| ApiError::Internal(e.into()))?,
        );
    }
    let body = json!({
        "format": EXPORT_FORMAT,
        "version": 1,
        "exported_at": crate::db::now(),
        "panel_version": env!("CARGO_PKG_VERSION"),
        "settings": settings,
    });
    crate::audit::record(
        &state.db,
        Some(&user.username),
        "settings.exported",
        None,
        ip,
    )
    .await;
    let text = serde_json::to_string_pretty(&body).map_err(|e| ApiError::Internal(e.into()))?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/json"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"mirian-settings.json\"",
            ),
        ],
        text,
    )
        .into_response())
}

#[derive(Debug, Deserialize)]
struct ImportRequest {
    format: String,
    version: u32,
    settings: serde_json::Map<String, serde_json::Value>,
}

async fn import_settings(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Json(request): Json<ImportRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require_recent_auth()?;
    if request.format != EXPORT_FORMAT || request.version != 1 {
        return Err(ApiError::bad_request(
            "import_format",
            "This is not a Mirian settings file.",
        ));
    }
    // Check everything before changing anything.
    let mut connection = None;
    let mut rules = None;
    let mut imported_channels: Option<Vec<ExportedChannel>> = None;
    for (key, value) in &request.settings {
        match key.as_str() {
            "node.connection" => {
                let parsed: Connection = serde_json::from_value(value.clone()).map_err(|_| {
                    ApiError::bad_request(
                        "import_invalid",
                        "The node connection in the file is invalid.",
                    )
                })?;
                parsed
                    .validate()
                    .map_err(|(code, message)| ApiError::bad_request(code, message))?;
                connection = Some(parsed);
            }
            crate::alerts::rules::SETTINGS_KEY => {
                let parsed: Rules = serde_json::from_value(value.clone()).map_err(|_| {
                    ApiError::bad_request(
                        "import_invalid",
                        "The alert rules in the file are invalid.",
                    )
                })?;
                parsed
                    .validate()
                    .map_err(|message| ApiError::bad_request("import_invalid", message))?;
                rules = Some(parsed);
            }
            CHANNELS_KEY => imported_channels = Some(parse_channels(value)?),
            _ => {
                return Err(ApiError::bad_request(
                    "import_unknown",
                    format!("Unknown setting in the file: {key}"),
                ));
            }
        }
    }
    let mut imported = Vec::new();
    if let Some(connection) = connection {
        connection.save(&state.db).await?;
        imported.push("node.connection");
    }
    if let Some(rules) = rules {
        rules.save(&state.db).await?;
        imported.push(crate::alerts::rules::SETTINGS_KEY);
    }
    if let Some(new) = imported_channels {
        replace_channels(&state.db, new).await?;
        imported.push(CHANNELS_KEY);
    }
    state.monitor.reload();
    crate::audit::record(
        &state.db,
        Some(&user.username),
        "settings.imported",
        Some(&imported.join(", ")),
        ip,
    )
    .await;
    Ok(Json(json!({ "imported": imported })))
}

fn parse_channels(value: &serde_json::Value) -> Result<Vec<ExportedChannel>, ApiError> {
    let parsed: Vec<ExportedChannel> = serde_json::from_value(value.clone()).map_err(|_| {
        ApiError::bad_request(
            "import_invalid",
            "The alert channels in the file are invalid.",
        )
    })?;
    for channel in &parsed {
        if channel.name.trim().is_empty() {
            return Err(ApiError::bad_request(
                "import_invalid",
                "An alert channel in the file has no name.",
            ));
        }
        channel
            .config
            .validate()
            .map_err(|message| ApiError::bad_request("import_invalid", message))?;
    }
    Ok(parsed)
}

/// Replaces the alert channels. The file carries no secrets: those of a channel with the
/// same name and kind are kept.
async fn replace_channels(
    db: &sqlx::SqlitePool,
    new: Vec<ExportedChannel>,
) -> Result<(), ApiError> {
    let old = channels::list(db).await?;
    sqlx::query("DELETE FROM alert_channels")
        .execute(db)
        .await?;
    for mut channel in new {
        if let Some(previous) = old
            .iter()
            .find(|o| o.name == channel.name && o.config.kind() == channel.config.kind())
        {
            channel.config.keep_secrets(&previous.config);
        }
        channels::insert(db, &channel.name, channel.enabled, &channel.config).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ban_targets_are_ip_addresses_or_subnets() {
        assert_eq!(ban_target("203.0.113.5").as_deref(), Some("203.0.113.5"));
        assert_eq!(
            ban_target("203.0.113.5:8333").as_deref(),
            Some("203.0.113.5")
        );
        assert_eq!(
            ban_target("[2001:db8::1]:8333").as_deref(),
            Some("2001:db8::1")
        );
        assert_eq!(ban_target("10.0.0.0/8").as_deref(), Some("10.0.0.0/8"));
        assert_eq!(ban_target("10.0.0.0/33"), None);
        assert_eq!(ban_target("abc.onion:8333"), None);
        assert_eq!(ban_target("1.2.3.4; rm"), None);
    }

    #[test]
    fn debug_log_follows_debuglogfile() {
        let dir = tempfile::tempdir().unwrap();
        let mut connection = Connection {
            network: crate::node::Network::Regtest,
            bitcoin_datadir: dir.path().to_owned(),
            rpc_port: None,
            cookie_file: None,
            electrs_addr: None,
            electrs_monitoring_addr: None,
            bitcoin_conf: None,
            electrs_conf: None,
        };
        let conf = |text: &str| BitcoinConf::parse(text);
        assert_eq!(
            debug_log_path(&connection, &conf("")),
            dir.path().join("regtest/debug.log")
        );
        assert_eq!(
            debug_log_path(
                &connection,
                &conf("regtest=1\n[regtest]\ndebuglogfile=/var/log/bitcoin.log\n")
            ),
            PathBuf::from("/var/log/bitcoin.log")
        );
        connection.network = crate::node::Network::Main;
        assert_eq!(
            debug_log_path(&connection, &conf("debuglogfile=core.log\n")),
            dir.path().join("core.log")
        );
    }
}
