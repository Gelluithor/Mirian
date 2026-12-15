//! Remote access through Tailscale and Tor (run as root for the panel).
//!
//! Only the panel's port and electrs' Electrum port from the helper's own
//! configuration are ever exposed; a request merely switches them on or off.
//! Nothing here opens a port on the router.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use crate::config::{HelperConfig, RemoteConfig};
use crate::files::write_atomically;
use crate::install::InstallError;
use crate::protocol::{Response, TailscaleState, TorState};

/// Our onion services live in this drop-in, included from `torrc`.
const TOR_DROP_IN: &str = "torrc.d/mirian.conf";
const PANEL_SERVICE: &str = "mirian-panel";
const ELECTRS_SERVICE: &str = "mirian-electrs";

fn error(code: &'static str, message: impl Into<String>) -> InstallError {
    InstallError {
        code,
        message: message.into(),
    }
}

/// Runs a command and returns its standard output.
async fn output(program: &Path, args: &[&str], what: &str) -> Result<String, InstallError> {
    let run = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(30), run)
        .await
        .map_err(|_| error("command_failed", format!("{what}: no answer in 30 seconds")))?
        .map_err(|e| error("command_failed", format!("{what}: {e}")))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let lines: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
        let tail = lines
            .get(lines.len().saturating_sub(3)..)
            .unwrap_or_default()
            .join(" / ");
        Err(error("command_failed", format!("{what} failed: {tail}")))
    }
}

// ---------------------------------------------------------------- Tailscale

async fn tailscale_state(config: &RemoteConfig) -> TailscaleState {
    if !config.tailscale.exists() {
        return TailscaleState::default();
    }
    let mut state = TailscaleState {
        installed: true,
        ..TailscaleState::default()
    };
    if let Ok(status) = output(&config.tailscale, &["status", "--json"], "tailscale status").await
        && let Ok(json) = serde_json::from_str::<serde_json::Value>(&status)
    {
        state.running = json["BackendState"] == "Running";
        state.name = json["Self"]["DNSName"]
            .as_str()
            .map(|n| n.trim_end_matches('.').to_owned())
            .filter(|n| !n.is_empty());
    }
    if let Ok(serve) = output(
        &config.tailscale,
        &["serve", "status", "--json"],
        "tailscale serve status",
    )
    .await
    {
        state.serving = serve.contains(&format!("127.0.0.1:{}", config.panel_port));
    }
    state
}

async fn tailscale(config: &RemoteConfig, enable: bool) -> Result<(), InstallError> {
    if !config.tailscale.exists() {
        return Err(error(
            "not_installed",
            "Tailscale is not installed on this server",
        ));
    }
    if enable {
        if !tailscale_state(config).await.running {
            return Err(error(
                "tailscale_offline",
                "Tailscale is not connected; run `sudo tailscale up` first",
            ));
        }
        let target = format!("https+insecure://127.0.0.1:{}", config.panel_port);
        output(
            &config.tailscale,
            &["serve", "--bg", "--https=443", &target],
            "tailscale serve",
        )
        .await?;
    } else {
        output(
            &config.tailscale,
            &["serve", "--https=443", "off"],
            "tailscale serve off",
        )
        .await?;
    }
    Ok(())
}

// ---------------------------------------------------------------- Tor

fn onion(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join("hostname"))
        .ok()
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| h.len() > 6 && h.rsplit_once('.').is_some_and(|(_, tld)| tld == "onion"))
}

fn drop_in(config: &RemoteConfig) -> PathBuf {
    config.tor_config_dir.join(TOR_DROP_IN)
}

fn tor_state(config: &RemoteConfig) -> TorState {
    let installed = config.tor_config_dir.join("torrc").exists();
    let current = std::fs::read_to_string(drop_in(config)).unwrap_or_default();
    let panel = current.contains(PANEL_SERVICE);
    let electrs = current.contains(ELECTRS_SERVICE);
    TorState {
        installed,
        panel,
        electrs,
        panel_onion: panel
            .then(|| onion(&config.tor_data_dir.join(PANEL_SERVICE)))
            .flatten(),
        electrs_onion: electrs
            .then(|| onion(&config.tor_data_dir.join(ELECTRS_SERVICE)))
            .flatten(),
    }
}

/// The drop-in for the chosen services.
fn tor_config(config: &RemoteConfig, panel: bool, electrs: bool) -> String {
    let mut text = String::from(
        "# Written by mirian-helper; changed from the panel (Settings → Remote access).\n",
    );
    let data = config.tor_data_dir.display();
    if panel {
        let _ = write!(
            text,
            "HiddenServiceDir {data}/{PANEL_SERVICE}\nHiddenServicePort 443 127.0.0.1:{}\n",
            config.panel_port
        );
    }
    if electrs {
        let _ = write!(
            text,
            "HiddenServiceDir {data}/{ELECTRS_SERVICE}\nHiddenServicePort 50001 127.0.0.1:{}\n",
            config.electrs_port
        );
    }
    text
}

/// Makes `torrc` include our drop-in directory (once).
fn ensure_include(config: &RemoteConfig) -> Result<(), InstallError> {
    let torrc = config.tor_config_dir.join("torrc");
    let current = std::fs::read_to_string(&torrc).map_err(|e| {
        error(
            "command_failed",
            format!("reading {}: {e}", torrc.display()),
        )
    })?;
    let line = format!(
        "%include {}/torrc.d/*.conf",
        config.tor_config_dir.display()
    );
    if current.lines().any(|l| l.trim() == line) {
        return Ok(());
    }
    let mut next = current;
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    let _ = write!(next, "\n# Added by mirian-helper.\n{line}\n");
    write_atomically(&torrc, next.as_bytes()).map_err(|e| {
        error(
            "command_failed",
            format!("writing {}: {e}", torrc.display()),
        )
    })
}

async fn tor(helper: &HelperConfig, panel: bool, electrs: bool) -> Result<(), InstallError> {
    let config = &helper.remote;
    if !config.tor_config_dir.join("torrc").exists() {
        return Err(error(
            "not_installed",
            "Tor is not installed on this server (package `tor`)",
        ));
    }
    let path = drop_in(config);
    if panel || electrs {
        ensure_include(config)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| error("command_failed", format!("{}: {e}", dir.display())))?;
        }
        write_atomically(&path, tor_config(config, panel, electrs).as_bytes())
            .map_err(|e| error("command_failed", format!("writing {}: {e}", path.display())))?;
    } else if path.exists() {
        std::fs::remove_file(&path).map_err(|e| {
            error(
                "command_failed",
                format!("removing {}: {e}", path.display()),
            )
        })?;
    }
    output(
        &helper.install.commands.systemctl,
        &["reload-or-restart", &config.tor_service],
        "reloading Tor",
    )
    .await?;
    // Tor writes the hostname of a new service within seconds.
    let ready = |state: &TorState| {
        (!panel || state.panel_onion.is_some()) && (!electrs || state.electrs_onion.is_some())
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(config.tor_wait_secs);
    while !ready(&tor_state(config)) {
        if tokio::time::Instant::now() >= deadline {
            return Err(error(
                "tor_timeout",
                "Tor did not create the onion address in time; see `journalctl -u tor`",
            ));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(())
}

// ---------------------------------------------------------------- requests

/// The current state of both.
pub async fn status(config: &HelperConfig) -> Response {
    Response::Remote {
        tailscale: tailscale_state(&config.remote).await,
        tor: tor_state(&config.remote),
    }
}

/// Switches `tailscale serve` and answers with the new state.
pub async fn set_tailscale(config: &HelperConfig, enable: bool) -> Response {
    match tailscale(&config.remote, enable).await {
        Ok(()) => status(config).await,
        Err(e) => e.into_response(),
    }
}

/// Sets the onion services and answers with the new state.
pub async fn set_tor(config: &HelperConfig, panel: bool, electrs: bool) -> Response {
    match tor(config, panel, electrs).await {
        Ok(()) => status(config).await,
        Err(e) => e.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tor_config_exposes_only_the_configured_ports() {
        let config = RemoteConfig {
            tor_data_dir: PathBuf::from("/var/lib/tor"),
            panel_port: 8443,
            electrs_port: 50001,
            ..RemoteConfig::default()
        };
        let both = tor_config(&config, true, true);
        assert!(both.contains("HiddenServiceDir /var/lib/tor/mirian-panel\n"));
        assert!(both.contains("HiddenServicePort 443 127.0.0.1:8443\n"));
        assert!(both.contains("HiddenServiceDir /var/lib/tor/mirian-electrs\n"));
        assert!(both.contains("HiddenServicePort 50001 127.0.0.1:50001\n"));
        assert!(!tor_config(&config, true, false).contains("electrs"));
    }

    #[test]
    fn include_is_added_once() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("torrc"), "SocksPort 9050").unwrap();
        let config = RemoteConfig {
            tor_config_dir: dir.path().to_owned(),
            ..RemoteConfig::default()
        };
        ensure_include(&config).unwrap();
        ensure_include(&config).unwrap();
        let torrc = std::fs::read_to_string(dir.path().join("torrc")).unwrap();
        assert!(torrc.starts_with("SocksPort 9050\n"));
        assert_eq!(torrc.matches("%include").count(), 1);
    }
}
