//! API for the overview: live snapshots (SSE), history, node connection and detection.

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio_stream::Stream;
use tokio_stream::wrappers::ReceiverStream;

use super::detect::{self, Detection, Environment, chain_matches, loopback_for};
use super::rpc::{self, PeerInfo, RpcClient};
use super::{Connection, electrum};
use crate::AppState;
use crate::auth::session::{self, ClientIp, CurrentUser};
use crate::error::ApiError;
use crate::history::{self, History, Range};
use crate::monitor::Snapshot;

/// How often an open live stream re-checks that its session is still valid.
const SESSION_RECHECK: Duration = Duration::from_secs(60);

/// Routes under `/api`.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/overview", get(overview))
        .route("/live", get(live))
        .route("/history", get(history))
        .route("/node/connection", get(get_connection).put(put_connection))
        .route("/node/test", axum::routing::post(test_connection))
        .route("/node/detect", get(detect))
        .route("/bitcoin/peers", get(peers))
}

async fn overview(State(state): State<AppState>, _user: CurrentUser) -> Json<Snapshot> {
    Json((*state.monitor.current()).clone())
}

/// Server-sent events: one `snapshot` event now and after every poll. The stream ends when
/// the session is signed out, so the browser reconnects and is sent to the sign-in page.
async fn live(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let mut snapshots = state.monitor.subscribe();
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    let db = state.db.clone();
    tokio::spawn(async move {
        let mut recheck = tokio::time::interval(SESSION_RECHECK);
        recheck.tick().await;
        loop {
            let snapshot = snapshots.borrow_and_update().clone();
            if let Ok(event) = Event::default().event("snapshot").json_data(&*snapshot)
                && tx.send(Ok(event)).await.is_err()
            {
                return;
            }
            loop {
                tokio::select! {
                    changed = snapshots.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        break;
                    }
                    _ = recheck.tick() => {
                        if !session::is_active(&db, user.session_id).await {
                            return;
                        }
                    }
                    () = tx.closed() => return,
                }
            }
        }
    });
    Sse::new(ReceiverStream::new(rx)).keep_alive(KeepAlive::default())
}

#[derive(Debug, Deserialize)]
struct HistoryQuery {
    range: Range,
    series: String,
}

async fn history(
    State(state): State<AppState>,
    _user: CurrentUser,
    Query(query): Query<HistoryQuery>,
) -> Result<Json<History>, ApiError> {
    let mut series = Vec::new();
    for name in query
        .series
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let known = history::SERIES
            .iter()
            .find(|s| **s == name)
            .ok_or_else(|| ApiError::BadRequest {
                code: "unknown_series",
                message: format!("Unknown series: {name}"),
            })?;
        if !series.contains(known) {
            series.push(*known);
        }
    }
    let data = history::load(&state.db, query.range, &series, crate::db::now()).await?;
    Ok(Json(data))
}

#[derive(Debug, Serialize)]
struct ConnectionResponse {
    connection: Option<Connection>,
}

async fn get_connection(
    State(state): State<AppState>,
    _user: CurrentUser,
) -> Result<Json<ConnectionResponse>, ApiError> {
    Ok(Json(ConnectionResponse {
        connection: Connection::load(&state.db).await?,
    }))
}

/// Result of trying a connection.
#[derive(Debug, Default, Serialize)]
pub struct ConnectionTest {
    pub bitcoin: Probe,
    pub electrs: Option<Probe>,
}

/// Outcome of probing one service.
#[derive(Debug, Default, Serialize)]
pub struct Probe {
    pub ok: bool,
    pub state: &'static str,
    pub message: Option<String>,
    pub version: Option<String>,
    pub chain: Option<String>,
    pub height: Option<u64>,
}

async fn probe(connection: &Connection) -> Result<ConnectionTest, ApiError> {
    let client = RpcClient::new(connection.rpc_addr(), connection.cookie_path())?;
    let bitcoin = match client.blockchain_info().await {
        Ok(info) if chain_matches(&info.chain, connection.network) => {
            let version = client
                .network_info()
                .await
                .ok()
                .map(|n| rpc::version_string(n.version));
            Probe {
                ok: true,
                state: "ok",
                version,
                chain: Some(info.chain),
                height: Some(info.blocks),
                ..Probe::default()
            }
        }
        Ok(info) => Probe {
            state: "wrong_network",
            message: Some(format!("Bitcoin Core runs on {}", info.chain)),
            chain: Some(info.chain),
            ..Probe::default()
        },
        Err(err) => Probe {
            state: err.code(),
            message: Some(err.to_string()),
            ..Probe::default()
        },
    };
    let electrs = match connection.electrs_addr {
        Some(addr) => Some(match electrum::query(loopback_for(addr)).await {
            Ok(status) => Probe {
                ok: true,
                state: "ok",
                version: Some(status.server_version),
                height: Some(status.height),
                ..Probe::default()
            },
            Err(err) => Probe {
                state: err.code(),
                message: Some(err.to_string()),
                ..Probe::default()
            },
        }),
        None => None,
    };
    Ok(ConnectionTest { bitcoin, electrs })
}

fn validated(connection: Connection) -> Result<Connection, ApiError> {
    connection
        .validate()
        .map_err(|(code, message)| ApiError::BadRequest {
            code,
            message: message.to_owned(),
        })?;
    Ok(connection)
}

async fn test_connection(
    _user: CurrentUser,
    Json(connection): Json<Connection>,
) -> Result<Json<ConnectionTest>, ApiError> {
    let connection = validated(connection)?;
    Ok(Json(probe(&connection).await?))
}

/// Saves the connection after a successful test. Needs a recent password entry because it
/// decides which files and local ports the panel reads.
async fn put_connection(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Json(connection): Json<Connection>,
) -> Result<Json<ConnectionTest>, ApiError> {
    user.require_recent_auth()?;
    let connection = validated(connection)?;
    let result = probe(&connection).await?;
    if !result.bitcoin.ok {
        return Err(ApiError::Upstream {
            code: result.bitcoin.state,
            message: result
                .bitcoin
                .message
                .unwrap_or_else(|| "Bitcoin Core did not answer.".into()),
        });
    }
    connection.save(&state.db).await?;
    state.monitor.reload();
    let detail = format!(
        "{} {}",
        connection.network.conf_name(),
        connection.bitcoin_datadir.display()
    );
    crate::audit::record(
        &state.db,
        Some(&user.username),
        "node.connection_changed",
        Some(&detail),
        ip,
    )
    .await;
    Ok(Json(result))
}

/// Detection never takes longer than this (slow mounts, busy ports).
const DETECT_TIMEOUT: Duration = Duration::from_secs(20);

async fn detect(_user: CurrentUser) -> Result<Json<Detection>, ApiError> {
    let run = async {
        let env = tokio::task::spawn_blocking(Environment::system)
            .await
            .map_err(|e| ApiError::Internal(e.into()))?;
        Ok(detect::detect(&env).await)
    };
    match tokio::time::timeout(DETECT_TIMEOUT, run).await {
        Ok(result) => result.map(Json),
        Err(_) => Err(ApiError::Upstream {
            code: "detect_timeout",
            message: "Searching for the node took too long.".into(),
        }),
    }
}

async fn peers(
    State(state): State<AppState>,
    _user: CurrentUser,
) -> Result<Json<Vec<PeerInfo>>, ApiError> {
    let connection = Connection::load(&state.db)
        .await?
        .ok_or(ApiError::Conflict {
            code: "not_connected",
            message: "No node is connected yet.",
        })?;
    let client = RpcClient::new(connection.rpc_addr(), connection.cookie_path())?;
    let mut list = client.peer_info().await.map_err(|err| ApiError::Upstream {
        code: err.code(),
        message: err.to_string(),
    })?;
    list.sort_by_key(|p| (p.inbound, p.id));
    Ok(Json(list))
}
