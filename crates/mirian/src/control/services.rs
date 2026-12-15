//! Service status and start, stop, restart through `systemctl`.

use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use tokio::process::Command;

use super::{Service, Tools};

/// What the user can do with a service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Start,
    Stop,
    Restart,
}

impl Action {
    fn verb(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ServiceStatus {
    pub service: Service,
    pub unit: &'static str,
    /// `active`, `inactive`, `failed`, `activating`, `deactivating`, `missing` (no such
    /// unit) or `unknown` (systemd is not available).
    pub state: String,
    pub sub_state: Option<String>,
    /// Unix time (seconds) when the service last became active.
    pub since: Option<i64>,
    pub main_pid: Option<u32>,
    /// `enabled`, `disabled`, ... (starts at boot or not).
    pub unit_file_state: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("systemd is not available on this system")]
    Unavailable,
    #[error("the panel is not allowed to manage {0} (is the polkit rule installed?)")]
    NotPermitted(&'static str),
    #[error("{0} does not exist")]
    Missing(&'static str),
    #[error("systemctl did not finish in time")]
    Timeout,
    #[error("{0}")]
    Failed(String),
}

impl ServiceError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unavailable => "systemd_unavailable",
            Self::NotPermitted(_) => "not_permitted",
            Self::Missing(_) => "unit_missing",
            Self::Timeout => "timeout",
            Self::Failed(_) => "service_failed",
        }
    }
}

const PROPERTIES: &str =
    "LoadState,ActiveState,SubState,ActiveEnterTimestamp,MainPID,UnitFileState";

/// Reads the status of a service; never fails, problems become the state.
pub async fn status(tools: &Tools, service: Service) -> ServiceStatus {
    let output = run(
        tools,
        &[
            "show",
            "--timestamp=unix",
            &format!("--property={PROPERTIES}"),
            service.unit(),
        ],
        Duration::from_secs(5),
    )
    .await;
    match output {
        Ok(text) => parse_show(service, &text),
        Err(_) => ServiceStatus {
            service,
            unit: service.unit(),
            state: "unknown".into(),
            sub_state: None,
            since: None,
            main_pid: None,
            unit_file_state: None,
        },
    }
}

/// Starts, stops or restarts a service and waits for systemd to finish the job.
///
/// # Errors
/// Reports missing permissions, a missing unit or a failed job.
pub async fn act(tools: &Tools, service: Service, action: Action) -> Result<(), ServiceError> {
    run(
        tools,
        &["--no-ask-password", action.verb(), service.unit()],
        // bitcoind may need minutes to flush its caches when it stops.
        Duration::from_secs(600),
    )
    .await
    .map(drop)
    .map_err(|e| match e {
        RunError::Unavailable => ServiceError::Unavailable,
        RunError::Timeout => ServiceError::Timeout,
        RunError::Failed(stderr) => classify(service, &stderr),
    })
}

fn classify(service: Service, stderr: &str) -> ServiceError {
    let lower = stderr.to_lowercase();
    if lower.contains("access denied")
        || lower.contains("interactive authentication required")
        || lower.contains("not authorized")
    {
        ServiceError::NotPermitted(service.unit())
    } else if lower.contains("not found") || lower.contains("not loaded") {
        ServiceError::Missing(service.unit())
    } else {
        let message = stderr.trim();
        ServiceError::Failed(if message.is_empty() {
            format!("{} failed", service.unit())
        } else {
            message.chars().take(500).collect()
        })
    }
}

pub(crate) fn parse_show(service: Service, text: &str) -> ServiceStatus {
    let get = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let state = if get("LoadState") == Some("not-found") {
        "missing".to_owned()
    } else {
        get("ActiveState").unwrap_or("unknown").to_owned()
    };
    ServiceStatus {
        service,
        unit: service.unit(),
        sub_state: get("SubState").map(str::to_owned),
        since: get("ActiveEnterTimestamp")
            .and_then(|v| v.strip_prefix('@'))
            .and_then(|v| v.parse().ok())
            .filter(|t| *t > 0),
        main_pid: get("MainPID")
            .and_then(|v| v.parse().ok())
            .filter(|p| *p > 0),
        unit_file_state: get("UnitFileState").map(str::to_owned),
        state,
    }
}

enum RunError {
    Unavailable,
    Timeout,
    Failed(String),
}

async fn run(tools: &Tools, args: &[&str], timeout: Duration) -> Result<String, RunError> {
    let child = Command::new(&tools.systemctl)
        .args(args)
        .env("SYSTEMD_PAGER", "")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| RunError::Unavailable)?;
    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| RunError::Timeout)?
        .map_err(|_| RunError::Unavailable)?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(RunError::Failed(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_systemctl_show() {
        let text = "LoadState=loaded\nActiveState=active\nSubState=running\n\
                    ActiveEnterTimestamp=@1797290000\nMainPID=1234\nUnitFileState=enabled\n";
        let status = parse_show(Service::Bitcoind, text);
        assert_eq!(status.state, "active");
        assert_eq!(status.sub_state.as_deref(), Some("running"));
        assert_eq!(status.since, Some(1_797_290_000));
        assert_eq!(status.main_pid, Some(1234));
        assert_eq!(status.unit_file_state.as_deref(), Some("enabled"));
    }

    #[test]
    fn missing_units_and_stopped_services() {
        let missing = parse_show(
            Service::Electrs,
            "LoadState=not-found\nActiveState=inactive\nMainPID=0\nActiveEnterTimestamp=\n",
        );
        assert_eq!(missing.state, "missing");
        assert_eq!(missing.main_pid, None);
        assert_eq!(missing.since, None);
    }

    #[test]
    fn classifies_errors() {
        let denied = classify(
            Service::Bitcoind,
            "Failed to stop bitcoind.service: Access denied\n",
        );
        assert_eq!(denied.code(), "not_permitted");
        let missing = classify(
            Service::Electrs,
            "Failed to start electrs.service: Unit electrs.service not found.\n",
        );
        assert_eq!(missing.code(), "unit_missing");
        assert_eq!(classify(Service::Electrs, "boom").code(), "service_failed");
    }

    #[tokio::test]
    async fn missing_systemctl_is_unavailable() {
        let tools = Tools {
            systemctl: "/nonexistent/systemctl".into(),
            ..Tools::default()
        };
        assert_eq!(status(&tools, Service::Bitcoind).await.state, "unknown");
        assert!(matches!(
            act(&tools, Service::Bitcoind, Action::Restart).await,
            Err(ServiceError::Unavailable)
        ));
    }
}
