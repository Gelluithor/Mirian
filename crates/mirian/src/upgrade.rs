//! Updating Mirian itself from the panel.
//!
//! The panel finds the newest release on GitHub, downloads the file that fits
//! the installation (archive, `.deb` or `.rpm`, as the helper says) with the
//! signed `SHA256SUMS`, and asks mirian-helper to verify and install it. The
//! helper then restarts both services, so the update ends with the panel
//! coming back in the new version; the browser waits for that.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use mirian_helper::protocol::{Progress, call_with_progress};
use mirian_helper::{Request, Response};
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::auth::session::{ClientIp, CurrentUser};
use crate::error::ApiError;
use crate::install::download;

/// How long a release check is trusted.
const LATEST_TTL: Duration = Duration::from_hours(6);
/// After a failed check, try again sooner.
const FAILED_TTL: Duration = Duration::from_mins(15);

pub fn router() -> Router<AppState> {
    Router::new().route("/mirian/update", get(overview).post(start))
}

/// Where an update stands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct UpdateJob {
    /// `idle`, `running`, `restarting` or `failed`.
    pub state: &'static str,
    pub version: Option<String>,
    /// `download`, `copy`, `verify` or `install` while running.
    pub stage: Option<String>,
    pub done: u64,
    pub total: u64,
    pub error: Option<String>,
}

type Cached = Option<(Instant, Option<String>, i64)>;

#[derive(Debug)]
struct Inner {
    client: reqwest::Client,
    /// Answers the `releases/latest` redirect itself instead of following it.
    probe: reqwest::Client,
    /// `https://github.com/<owner>/<repo>/releases`; `None` never checks.
    releases: Option<String>,
    downloads: PathBuf,
    latest: tokio::sync::Mutex<Cached>,
    job: Mutex<UpdateJob>,
}

/// Checks for and installs new releases of Mirian.
#[derive(Debug, Clone)]
pub struct Upgrader {
    inner: Arc<Inner>,
}

impl Upgrader {
    #[must_use]
    pub fn new(client: reqwest::Client, releases: Option<String>, downloads: PathBuf) -> Self {
        let probe = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .user_agent(concat!("mirian/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        Self {
            inner: Arc::new(Inner {
                client,
                probe,
                releases,
                downloads,
                latest: tokio::sync::Mutex::new(None),
                job: Mutex::new(UpdateJob {
                    state: "idle",
                    ..UpdateJob::default()
                }),
            }),
        }
    }

    fn job(&self) -> UpdateJob {
        self.inner.job.lock().map(|j| j.clone()).unwrap_or_default()
    }

    fn set_job(&self, f: impl FnOnce(&mut UpdateJob)) {
        if let Ok(mut job) = self.inner.job.lock() {
            f(&mut job);
        }
    }

    /// The newest release and when it was checked (cached; `refresh` checks now).
    pub async fn latest(&self, refresh: bool) -> (Option<String>, Option<i64>) {
        let Some(releases) = &self.inner.releases else {
            return (None, None);
        };
        let mut cached = self.inner.latest.lock().await;
        if let Some((at, version, checked)) = &*cached {
            let ttl = if version.is_some() {
                LATEST_TTL
            } else {
                FAILED_TTL
            };
            if !refresh && at.elapsed() < ttl {
                return (version.clone(), Some(*checked));
            }
        }
        let version = self.check(releases).await;
        let checked = crate::db::now();
        *cached = Some((Instant::now(), version.clone(), checked));
        (version, Some(checked))
    }

    /// `releases/latest` redirects to `releases/tag/v<version>`.
    async fn check(&self, releases: &str) -> Option<String> {
        let url = format!("{releases}/latest");
        let response = self.inner.probe.get(&url).send().await.ok()?;
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)?
            .to_str()
            .ok()?;
        version_from_location(location)
    }

    /// Starts updating to `version` in the background.
    fn start(&self, state: &AppState, version: String, actor: String) -> Result<(), ApiError> {
        {
            let mut job = self
                .inner
                .job
                .lock()
                .map_err(|_| anyhow::anyhow!("the update state is unavailable"))?;
            if matches!(job.state, "running" | "restarting") {
                return Err(ApiError::Conflict {
                    code: "update_running",
                    message: "an update is already running",
                });
            }
            *job = UpdateJob {
                state: "running",
                version: Some(version.clone()),
                stage: Some("download".into()),
                ..UpdateJob::default()
            };
        }
        let upgrader = self.clone();
        let state = state.clone();
        tokio::spawn(async move {
            let result = upgrader.run(&state, &version).await;
            let detail = format!("{} → {version}", env!("CARGO_PKG_VERSION"));
            match result {
                Ok(()) => {
                    crate::audit::record(
                        &state.db,
                        Some(&actor),
                        "mirian.updated",
                        Some(&detail),
                        None,
                    )
                    .await;
                    upgrader.set_job(|job| {
                        job.state = "restarting";
                        job.stage = None;
                    });
                }
                Err(message) => {
                    tracing::warn!(version, error = %message, "updating Mirian failed");
                    crate::audit::record(
                        &state.db,
                        Some(&actor),
                        "mirian.update_failed",
                        Some(&detail),
                        None,
                    )
                    .await;
                    upgrader.set_job(|job| {
                        job.state = "failed";
                        job.error = Some(message);
                    });
                }
            }
        });
        Ok(())
    }

    async fn run(&self, state: &AppState, version: &str) -> Result<(), String> {
        let socket = &state.tools.helper_socket;
        let releases = self
            .inner
            .releases
            .as_deref()
            .ok_or("release checks are switched off")?;
        let artifact = match mirian_helper::call(
            socket,
            &Request::MirianArtifact {
                version: version.to_owned(),
            },
        )
        .await
        {
            Ok(Response::Artifact { name, .. }) => name,
            Ok(Response::Error { message, .. }) => return Err(message),
            Ok(_) => return Err("unexpected answer from mirian-helper".into()),
            Err(e) => return Err(e.to_string()),
        };

        let dir = mirian_helper::upgrade::download_dir(&self.inner.downloads, version);
        let _ = tokio::fs::remove_dir_all(&dir).await;
        let base = format!("{releases}/download/v{version}");
        for name in ["SHA256SUMS", "SHA256SUMS.asc", artifact.as_str()] {
            let url = format!("{base}/{name}");
            download::fetch(&self.inner.client, &url, &dir.join(name), |received| {
                self.set_job(|job| {
                    job.stage = Some("download".into());
                    job.done = received;
                    job.total = 0;
                });
            })
            .await
            .map_err(|e| e.to_string())?;
        }

        let request = Request::UpgradeMirian {
            version: version.to_owned(),
        };
        let answer =
            call_with_progress(socket, &request, Duration::from_secs(600), |p: Progress| {
                self.set_job(|job| {
                    job.stage = Some(p.stage);
                    job.done = p.done;
                    job.total = p.total;
                });
            })
            .await;
        let _ = tokio::fs::remove_dir_all(&dir).await;
        match answer {
            Ok(Response::Done) => Ok(()),
            Ok(Response::Error { message, .. }) => Err(message),
            Ok(_) => Err("unexpected answer from mirian-helper".into()),
            // A package restarts the helper while it installs, which ends the
            // connection: the browser then waits for the new version.
            Err(e) if self.job().stage.as_deref() == Some("install") => {
                tracing::info!(error = %e, "the helper restarted during the update");
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        }
    }
}

/// `…/releases/tag/v1.2.3` → `1.2.3`.
fn version_from_location(location: &str) -> Option<String> {
    let tag = location.trim_end_matches('/').rsplit('/').next()?;
    let version = tag.strip_prefix('v')?;
    let parts: Vec<&str> = version.split('.').collect();
    (parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 4 && p.bytes().all(|b| b.is_ascii_digit())))
    .then(|| version.to_owned())
}

#[derive(Debug, Serialize)]
struct UpdateView {
    current: &'static str,
    latest: Option<String>,
    update_available: bool,
    checked_at: Option<i64>,
    /// How Mirian was installed (`archive`, `deb`, `rpm`); `None` without the helper.
    install: Option<String>,
    job: UpdateJob,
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
) -> Json<UpdateView> {
    let current = env!("CARGO_PKG_VERSION");
    let (latest, checked_at) = state.upgrader.latest(query.refresh).await;
    let install = match mirian_helper::call(
        &state.tools.helper_socket,
        &Request::MirianArtifact {
            version: current.to_owned(),
        },
    )
    .await
    {
        Ok(Response::Artifact { install, .. }) => Some(install),
        _ => None,
    };
    Json(UpdateView {
        current,
        update_available: latest
            .as_deref()
            .is_some_and(|l| download::is_newer(l, current)),
        latest,
        checked_at,
        install,
        job: state.upgrader.job(),
    })
}

#[derive(Debug, Deserialize)]
struct StartRequest {
    version: String,
}

async fn start(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Json(request): Json<StartRequest>,
) -> Result<(StatusCode, Json<UpdateJob>), ApiError> {
    user.require_recent_auth()?;
    let current = env!("CARGO_PKG_VERSION");
    let (latest, _) = state.upgrader.latest(false).await;
    // Only the release the panel found, so a request cannot pick an arbitrary
    // (if signed) version.
    if latest.as_deref() != Some(request.version.as_str())
        || !download::is_newer(&request.version, current)
    {
        return Err(ApiError::Conflict {
            code: "no_update",
            message: "this version is not the newest release",
        });
    }
    crate::audit::record(
        &state.db,
        Some(&user.username),
        "mirian.update_started",
        Some(&request.version),
        ip,
    )
    .await;
    state
        .upgrader
        .start(&state, request.version, user.username.clone())?;
    Ok((StatusCode::ACCEPTED, Json(state.upgrader.job())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_version_from_the_release_redirect() {
        assert_eq!(
            version_from_location("https://github.com/o/r/releases/tag/v1.2.3"),
            Some("1.2.3".into())
        );
        assert_eq!(
            version_from_location("/o/r/releases/tag/v0.10.0/"),
            Some("0.10.0".into())
        );
        assert_eq!(
            version_from_location("https://github.com/o/r/releases"),
            None
        );
        assert_eq!(
            version_from_location("https://x/releases/tag/v1.2.3-rc1"),
            None
        );
        assert_eq!(version_from_location("https://x/releases/tag/1.2.3"), None);
    }
}
