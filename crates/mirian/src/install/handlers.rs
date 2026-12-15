//! API for the installation wizard.

use std::convert::Infallible;
use std::path::PathBuf;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::{get, post};
use axum::{Json, Router};
use mirian_helper::{ConfigFile, Request, Response};
use serde::Serialize;
use tokio_stream::Stream;
use tokio_stream::wrappers::ReceiverStream;

use super::download;
use super::generate;
use super::job::{self, JobView, Plan, StartError};
use super::requirements::{self, Choices, Report};
use crate::AppState;
use crate::auth::session::{self, ClientIp, CurrentUser};
use crate::control::Service;
use crate::control::config as config_files;
use crate::control::services::{self, Action};
use crate::error::ApiError;
use crate::node::Connection;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/install/defaults", get(defaults))
        .route("/install/check", get(check))
        .route("/install/release", get(release))
        .route("/install/job", get(job_view).post(start))
        .route("/install/events", get(events))
        .route("/install/dbcache", post(lower_dbcache))
}

#[derive(Debug, Serialize)]
struct Defaults {
    base_dir: PathBuf,
    /// Whether mirian-helper answers (installation needs it).
    helper: bool,
    /// Whether the panel is already connected to a node.
    connected: bool,
    min_signatures: u8,
    max_signatures: u8,
    electrs_version: &'static str,
}

/// Suggests the largest mounted disk (an external SSD, typically).
fn suggested_base_dir() -> PathBuf {
    let fallback = PathBuf::from("/srv/mirian");
    let Ok(disks) = sysinfo::Disks::new_with_refreshed_list() else {
        return fallback;
    };
    let best = disks
        .iter()
        .filter(|d| {
            let mount = d.mount_point();
            !mount.starts_with("/boot") && !mount.starts_with("/efi") && !mount.starts_with("/snap")
        })
        .max_by_key(|d| d.available_space());
    let candidate = match best {
        Some(disk) if disk.mount_point() != std::path::Path::new("/") => {
            disk.mount_point().join("mirian")
        }
        _ => fallback.clone(),
    };
    let defaults = mirian_helper::config::InstallConfig::default();
    if mirian_helper::install::check_base_dir(&candidate, &defaults).is_ok() {
        candidate
    } else {
        fallback
    }
}

async fn defaults(
    State(state): State<AppState>,
    _user: CurrentUser,
) -> Result<Json<Defaults>, ApiError> {
    let helper = matches!(
        mirian_helper::call(&state.tools.helper_socket, &Request::Ping).await,
        Ok(Response::Pong { .. })
    );
    let connected = Connection::load(&state.db).await?.is_some();
    let base_dir = tokio::task::spawn_blocking(suggested_base_dir)
        .await
        .unwrap_or_else(|_| PathBuf::from("/srv/mirian"));
    Ok(Json(Defaults {
        base_dir,
        helper,
        connected,
        min_signatures: 3,
        max_signatures: job::MAX_SIGNATURES,
        electrs_version: job::ELECTRS_VERSION,
    }))
}

async fn check(
    State(state): State<AppState>,
    _user: CurrentUser,
    Query(choices): Query<Choices>,
) -> Result<Json<Report>, ApiError> {
    let chain = state.installer.chain_size().await;
    let path_check = check_path(&state, &choices.base_dir).await;
    let report = tokio::task::spawn_blocking(move || {
        let mut probe = crate::system::SystemProbe::new();
        requirements::evaluate(&choices, &chain, path_check, &mut probe)
    })
    .await
    .map_err(|e| ApiError::Internal(anyhow::anyhow!("hardware check failed: {e}")))?;
    Ok(Json(report))
}

/// Asks the helper whether `base_dir` can hold a node. Without a helper the
/// rules of a default installation apply.
async fn check_path(state: &AppState, base_dir: &std::path::Path) -> Result<(), String> {
    let request = Request::CheckBaseDir {
        base_dir: base_dir.to_path_buf(),
    };
    match mirian_helper::call(&state.tools.helper_socket, &request).await {
        Ok(Response::Done) => Ok(()),
        Ok(Response::Error { message, .. }) => Err(message),
        _ => {
            let defaults = mirian_helper::config::InstallConfig::default();
            let base_dir = base_dir.to_path_buf();
            tokio::task::spawn_blocking(move || {
                mirian_helper::install::check_base_dir(&base_dir, &defaults).map_err(|e| e.message)
            })
            .await
            .unwrap_or_else(|_| Err("the directory could not be checked".to_owned()))
        }
    }
}

#[derive(Debug, Serialize)]
struct Release {
    version: String,
}

async fn release(
    State(state): State<AppState>,
    _user: CurrentUser,
) -> Result<Json<Release>, ApiError> {
    let installer = &state.installer;
    let version = download::latest_bitcoin(installer.client(), installer.sources())
        .await
        .map_err(|e| ApiError::Upstream {
            code: "release_unavailable",
            message: e.to_string(),
        })?;
    Ok(Json(Release { version }))
}

async fn job_view(State(state): State<AppState>, _user: CurrentUser) -> Json<JobView> {
    Json(state.installer.view())
}

async fn start(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Json(plan): Json<Plan>,
) -> Result<(StatusCode, Json<JobView>), ApiError> {
    user.require_recent_auth()?;
    let installer = state.installer.clone();
    installer
        .start(state.clone(), plan, user.username.clone())
        .map_err(|e| match e {
            StartError::Busy => ApiError::Conflict {
                code: "install_running",
                message: "an installation is already running",
            },
            StartError::Invalid(message) => ApiError::BadRequest {
                code: "invalid_plan",
                message: message.to_owned(),
            },
        })?;
    let _ = ip;
    Ok((StatusCode::ACCEPTED, Json(installer.view())))
}

/// Streams the job view whenever it changes (at most four times a second).
async fn events(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let mut updates = state.installer.subscribe();
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    let db = state.db.clone();
    tokio::spawn(async move {
        let mut recheck = tokio::time::interval(Duration::from_secs(60));
        recheck.tick().await;
        loop {
            let view = updates.borrow_and_update().clone();
            if let Ok(event) = Event::default().event("job").json_data(&view)
                && tx.send(Ok(event)).await.is_err()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            tokio::select! {
                changed = updates.changed() => if changed.is_err() { return },
                _ = recheck.tick() => {
                    if !session::is_active(&db, user.session_id).await {
                        return;
                    }
                }
                () = tx.closed() => return,
            }
        }
    });
    Sse::new(ReceiverStream::new(rx)).keep_alive(KeepAlive::default())
}

#[derive(Debug, Serialize)]
struct Lowered {
    dbcache_mib: u64,
}

/// After the first sync: replaces the big initial database cache with the
/// normal value and restarts Bitcoin Core.
async fn lower_dbcache(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
) -> Result<Json<Lowered>, ApiError> {
    user.require_recent_auth()?;
    let connection = Connection::load(&state.db)
        .await?
        .ok_or(ApiError::Conflict {
            code: "not_connected",
            message: "no node is connected",
        })?;
    let located = config_files::locate(&state.tools, &connection, ConfigFile::Bitcoin).await;
    let path = located.path.clone().ok_or(ApiError::NotFound)?;
    let current = tokio::fs::read_to_string(&path)
        .await
        .map_err(|_| ApiError::NotFound)?;
    let memory = tokio::task::spawn_blocking(|| {
        crate::system::SystemProbe::new()
            .sample(std::path::Path::new("/"))
            .memory_total
    })
    .await
    .unwrap_or(0);
    let lowered = generate::lower_dbcache(&current, memory).ok_or(ApiError::Conflict {
        code: "dbcache_changed",
        message: "the database cache was already changed",
    })?;
    config_files::save(&state.tools, &located, ConfigFile::Bitcoin, lowered)
        .await
        .map_err(|e| ApiError::Upstream {
            code: "config_not_saved",
            message: e.to_string(),
        })?;
    let dbcache_mib = generate::steady_dbcache_mib(memory);
    let detail = format!("dbcache={dbcache_mib}");
    crate::audit::record(
        &state.db,
        Some(&user.username),
        "install.dbcache_lowered",
        Some(&detail),
        ip,
    )
    .await;
    services::act(&state.tools, Service::Bitcoind, Action::Restart)
        .await
        .map_err(|e| ApiError::Upstream {
            code: e.code(),
            message: e.to_string(),
        })?;
    state.monitor.reload();
    Ok(Json(Lowered { dbcache_mib }))
}
