//! API for updating Bitcoin Core and electrs and rolling an update back.
//!
//! Updates go through the same verification as an installation (the helper
//! checks the builders' signatures or builds electrs from source) and run as a
//! job of the installer, so the progress screen and the one-job-at-a-time rule
//! are shared. A program Mirian did not install is updated where it runs: the
//! helper replaces the binary of the running process (keeping the old one)
//! and restarts its service, unless it comes from a package or a container.

use mirian_helper::external::External;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use mirian_helper::protocol::{Installed, Software};
use mirian_helper::{Request, Response};
use serde::{Deserialize, Serialize};

use super::download;
use super::job::{JobView, Latest, StartError, UpdateTarget};
use crate::AppState;
use crate::auth::session::{ClientIp, CurrentUser};
use crate::control::Service;
use crate::control::services::{self, Action};
use crate::error::ApiError;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/updates", get(overview))
        .route("/updates/{software}", post(start))
        .route("/updates/{software}/rollback", post(rollback))
}

/// One program: what runs, what the helper installed and whether a newer
/// release exists.
#[derive(Debug, Serialize)]
pub struct ProgramUpdate {
    /// Version reported by the running service, like `32.1.0`.
    pub running: Option<String>,
    /// Versions installed by Mirian; `None` when it did not install this
    /// program (then it is updated by whoever installed it).
    pub managed: Option<Installed>,
    pub latest: Option<String>,
    pub update_available: bool,
    /// For a program Mirian did not install: where it runs and whether the
    /// helper may update it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external: Option<External>,
}

#[derive(Debug, Serialize)]
pub struct UpdatesView {
    pub bitcoin: ProgramUpdate,
    pub electrs: ProgramUpdate,
    pub checked_at: Option<i64>,
}

fn program(
    running: Option<String>,
    managed: Option<Installed>,
    latest: Option<String>,
) -> ProgramUpdate {
    // The helper answers even before it installed anything.
    let managed = managed.filter(|m| m.current.is_some());
    let installed = managed
        .as_ref()
        .and_then(|m| m.current.clone())
        .or_else(|| running.clone());
    let update_available = match (&latest, &installed) {
        (Some(latest), Some(installed)) => download::is_newer(latest, installed),
        _ => false,
    };
    ProgramUpdate {
        running,
        managed,
        latest,
        update_available,
        external: None,
    }
}

async fn external(state: &AppState, software: Software) -> Option<External> {
    match mirian_helper::call(
        &state.tools.helper_socket,
        &Request::ExternalInfo { software },
    )
    .await
    {
        Ok(Response::External(external)) => Some(external),
        _ => None,
    }
}

/// The installed and latest versions of both programs.
pub async fn collect(state: &AppState, refresh: bool) -> UpdatesView {
    let latest: Latest = state.installer.latest(refresh).await;
    let (bitcoin, electrs) =
        match mirian_helper::call(&state.tools.helper_socket, &Request::Versions).await {
            Ok(Response::Versions { bitcoin, electrs }) => (Some(bitcoin), Some(electrs)),
            _ => (None, None),
        };
    let snapshot = state.monitor.current();
    let running_bitcoin = snapshot.bitcoin.as_ref().and_then(|b| b.version.clone());
    let running_electrs = snapshot
        .electrs
        .as_ref()
        .and_then(|e| e.version.as_deref())
        .map(|v| v.trim_start_matches("electrs/").to_owned());
    let mut bitcoin = program(running_bitcoin, bitcoin, latest.bitcoin);
    let mut electrs = program(running_electrs, electrs, latest.electrs);
    for (program, software) in [
        (&mut bitcoin, Software::Bitcoin),
        (&mut electrs, Software::Electrs),
    ] {
        if program.managed.is_none() {
            program.external = external(state, software).await;
        }
    }
    UpdatesView {
        bitcoin,
        electrs,
        checked_at: latest.checked_at,
    }
}

#[derive(Debug, Deserialize)]
struct OverviewQuery {
    #[serde(default)]
    refresh: bool,
}

async fn overview(
    State(state): State<AppState>,
    _user: CurrentUser,
    Query(query): Query<OverviewQuery>,
) -> Json<UpdatesView> {
    Json(collect(&state, query.refresh).await)
}

fn software(slug: &str) -> Result<Software, ApiError> {
    match slug {
        "bitcoin" => Ok(Software::Bitcoin),
        "electrs" => Ok(Software::Electrs),
        _ => Err(ApiError::NotFound),
    }
}

fn service(software: Software) -> Service {
    match software {
        Software::Bitcoin => Service::Bitcoind,
        Software::Electrs => Service::Electrs,
    }
}

#[derive(Debug, Deserialize)]
struct StartRequest {
    /// Defaults to the latest release.
    version: Option<String>,
    #[serde(default = "default_signatures")]
    min_signatures: u8,
}

fn default_signatures() -> u8 {
    3
}

async fn start(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(slug): Path<String>,
    Json(request): Json<StartRequest>,
) -> Result<(StatusCode, Json<JobView>), ApiError> {
    user.require_recent_auth()?;
    let software = software(&slug)?;
    let view = collect(&state, false).await;
    let program = match software {
        Software::Bitcoin => view.bitcoin,
        Software::Electrs => view.electrs,
    };
    let (from, external) = match (program.managed, &program.external) {
        (Some(managed), _) => (managed.current, false),
        (None, Some(external)) if external.problem.is_none() => (program.running.clone(), true),
        _ => {
            return Err(ApiError::Conflict {
                code: "not_managed",
                message: "this program cannot be updated from the panel; update it the way it was installed",
            });
        }
    };
    let Some(to) = request.version.or(program.latest) else {
        return Err(ApiError::Conflict {
            code: "no_release",
            message: "the latest release could not be checked",
        });
    };
    let target = UpdateTarget {
        software,
        from,
        to,
        external,
    };
    let installer = state.installer.clone();
    installer
        .start_update(
            state.clone(),
            target,
            request.min_signatures,
            user.username.clone(),
        )
        .map_err(|e| match e {
            StartError::Busy => ApiError::Conflict {
                code: "install_running",
                message: "an installation or update is already running",
            },
            StartError::Invalid(message) => ApiError::BadRequest {
                code: "invalid_update",
                message: message.to_owned(),
            },
        })?;
    Ok((StatusCode::ACCEPTED, Json(installer.view())))
}

#[derive(Debug, Deserialize)]
struct RollbackRequest {
    version: String,
}

/// Switches back to an installed version and restarts the service.
async fn rollback(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Path(slug): Path<String>,
    Json(request): Json<RollbackRequest>,
) -> Result<StatusCode, ApiError> {
    user.require_recent_auth()?;
    let software = software(&slug)?;
    if state.installer.view().state == "running" {
        return Err(ApiError::Conflict {
            code: "install_running",
            message: "wait until the running installation or update has finished",
        });
    }
    let view = collect(&state, false).await;
    let program = match software {
        Software::Bitcoin => view.bitcoin,
        Software::Electrs => view.electrs,
    };
    // A program Mirian did not install goes back to the files kept before the
    // last update; the helper restarts its service itself.
    let restore = program.managed.is_none()
        && program
            .external
            .as_ref()
            .and_then(|e| e.previous.as_ref())
            .is_some_and(|v| *v == request.version);
    let activate = if restore {
        Request::RestoreExternal { software }
    } else {
        Request::Activate {
            software,
            version: request.version.clone(),
        }
    };
    match mirian_helper::call(&state.tools.helper_socket, &activate).await {
        Ok(Response::Done | Response::External(_)) => {}
        Ok(Response::Error { code, message }) => {
            let code = match code.as_str() {
                "not_installed" => "not_installed",
                "restart_pending" => "restart_pending",
                "write_failed" | "not_allowed" => "write_failed",
                _ => "rollback_failed",
            };
            return Err(ApiError::bad_request(code, message));
        }
        Ok(other) => {
            return Err(ApiError::Internal(anyhow::anyhow!(
                "the helper could not switch versions: {other:?}"
            )));
        }
        Err(e) => return Err(ApiError::Internal(e.into())),
    }
    let detail = format!("{} {}", software.name(), request.version);
    crate::audit::record(
        &state.db,
        Some(&user.username),
        "update.rolled_back",
        Some(&detail),
        ip,
    )
    .await;
    if !restore {
        services::act(&state.tools, service(software), Action::Restart)
            .await
            .map_err(|e| ApiError::Internal(anyhow::anyhow!(e.to_string())))?;
    }
    state.monitor.reload();
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(current: &str, versions: &[&str]) -> Installed {
        Installed {
            current: Some(current.to_owned()),
            versions: versions.iter().map(|v| (*v).to_owned()).collect(),
        }
    }

    #[test]
    fn an_update_is_available_when_the_latest_release_is_newer() {
        let latest = Some("32.2".to_owned());
        let managed = program(
            Some("32.1.0".into()),
            Some(installed("32.1", &["32.1"])),
            latest.clone(),
        );
        assert!(managed.update_available);
        assert!(managed.managed.is_some());
        // Not installed by Mirian: the running version counts.
        let external = program(Some("32.2.0".into()), None, latest.clone());
        assert!(!external.update_available);
        let external = program(Some("31.0.0".into()), Some(Installed::default()), latest);
        assert!(external.update_available);
        assert!(external.managed.is_none());
        // Nothing known, nothing to offer.
        assert!(!program(None, None, None).update_available);
    }
}
