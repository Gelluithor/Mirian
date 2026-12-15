//! Access from outside the local network: off by default, switched on in
//! Settings → Remote access after the password, and always visible in the header.
//!
//! - Tailscale (recommended): `tailscale serve` through the helper.
//! - Tor: onion services for the panel and optionally electrs, through the helper.
//! - A public domain behind Caddy: only with two-factor authentication; the panel then
//!   throttles sign-in attempts much harder. The proxy itself is set up by hand from
//!   the configuration shown here.
//!
//! Only the panel goes out; Bitcoin Core RPC stays on 127.0.0.1 and electrs leaves the
//! local network only over Tor. Nothing opens a port on the router.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::State;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use mirian_helper::protocol::{TailscaleState, TorState};
use mirian_helper::{ClientError, Request, Response};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::session::{ClientIp, CurrentUser};
use crate::error::ApiError;

const PROXY_KEY: &str = "remote.proxy";

/// What is switched on, kept in memory for the header and the login throttle.
#[derive(Debug, Default)]
pub struct Remote {
    tailscale: AtomicBool,
    tor: AtomicBool,
    proxy: AtomicBool,
    /// The panel's certificate, which a reverse proxy should trust.
    cert: Option<PathBuf>,
    /// The panel's local port.
    port: u16,
}

impl Remote {
    #[must_use]
    pub fn new(cert: Option<PathBuf>, port: u16) -> Self {
        Self {
            cert,
            port,
            ..Self::default()
        }
    }

    /// The ways in that are on, for the header.
    #[must_use]
    pub fn active(&self) -> Vec<&'static str> {
        [
            ("tailscale", &self.tailscale),
            ("tor", &self.tor),
            ("proxy", &self.proxy),
        ]
        .into_iter()
        .filter(|(_, on)| on.load(Ordering::Relaxed))
        .map(|(name, _)| name)
        .collect()
    }

    /// Public exposure: sign-in attempts are throttled much harder.
    #[must_use]
    pub fn public(&self) -> bool {
        self.proxy.load(Ordering::Relaxed)
    }
}

/// The reverse-proxy setting.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proxy {
    pub enabled: bool,
    pub domain: String,
}

impl Proxy {
    async fn load(db: &SqlitePool) -> sqlx::Result<Self> {
        let value: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
            .bind(PROXY_KEY)
            .fetch_optional(db)
            .await?;
        Ok(value
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default())
    }

    async fn save(&self, db: &SqlitePool) -> Result<(), ApiError> {
        let value = serde_json::to_string(self).map_err(anyhow::Error::from)?;
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?, ?) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )
        .bind(PROXY_KEY)
        .bind(value)
        .execute(db)
        .await?;
        Ok(())
    }
}

/// A host name for the proxy: letters, digits, dots and dashes, with a dot.
fn valid_domain(domain: &str) -> bool {
    domain.len() <= 253
        && domain.contains('.')
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// A Caddyfile site block that forwards to the panel. With HTTPS it trusts only the
/// panel's own certificate; a panel without TLS listens on loopback only.
#[must_use]
pub fn caddyfile(domain: &str, port: u16, cert: Option<&Path>) -> String {
    match cert {
        Some(cert) => format!(
            "{domain} {{\n    reverse_proxy https://127.0.0.1:{port} {{\n        transport http {{\n            \
             tls_trust_pool file {}\n            tls_server_name localhost\n        }}\n    }}\n}}\n",
            cert.display()
        ),
        None => format!("{domain} {{\n    reverse_proxy 127.0.0.1:{port}\n}}\n"),
    }
}

// ---------------------------------------------------------------- state

#[derive(Debug, Serialize)]
struct View {
    /// The helper answers (Tailscale and Tor need it).
    helper: bool,
    tailscale: Option<TailscaleState>,
    tor: Option<TorState>,
    proxy: ProxyView,
    totp: bool,
    active: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
struct ProxyView {
    enabled: bool,
    domain: String,
    caddyfile: Option<String>,
}

async fn helper_status(state: &AppState) -> Option<(TailscaleState, TorState)> {
    match mirian_helper::call(&state.tools.helper_socket, &Request::RemoteStatus).await {
        Ok(Response::Remote { tailscale, tor }) => Some((tailscale, tor)),
        _ => None,
    }
}

fn remember(state: &AppState, tailscale: &TailscaleState, tor: &TorState) {
    state
        .remote
        .tailscale
        .store(tailscale.serving, Ordering::Relaxed);
    state
        .remote
        .tor
        .store(tor.panel || tor.electrs, Ordering::Relaxed);
}

fn set_proxy_flag(state: &AppState, on: bool) {
    state.remote.proxy.store(on, Ordering::Relaxed);
    state.limiter.set_strict(on);
}

/// Reads the current state at startup, for the header.
pub async fn init(state: &AppState) {
    if let Ok(proxy) = Proxy::load(&state.db).await {
        set_proxy_flag(state, proxy.enabled);
    }
    if let Some((tailscale, tor)) = helper_status(state).await {
        remember(state, &tailscale, &tor);
    }
}

async fn view(state: &AppState, user: &CurrentUser) -> Result<View, ApiError> {
    let helper = helper_status(state).await;
    if let Some((tailscale, tor)) = &helper {
        remember(state, tailscale, tor);
    }
    let proxy = Proxy::load(&state.db).await?;
    let caddyfile = (!proxy.domain.is_empty()).then(|| {
        caddyfile(
            &proxy.domain,
            state.remote.port,
            state.remote.cert.as_deref(),
        )
    });
    let (tailscale, tor) = helper.map_or((None, None), |(t, o)| (Some(t), Some(o)));
    Ok(View {
        helper: tailscale.is_some(),
        tailscale,
        tor,
        proxy: ProxyView {
            enabled: proxy.enabled,
            domain: proxy.domain,
            caddyfile,
        },
        totp: crate::auth::totp::enabled(&state.db, user.user_id).await?,
        active: state.remote.active(),
    })
}

// ---------------------------------------------------------------- handlers

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/remote", get(overview))
        .route("/remote/tailscale", post(set_tailscale))
        .route("/remote/tor", post(set_tor))
        .route("/remote/proxy", put(set_proxy))
        .route("/remote/off", post(all_off))
}

async fn overview(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<View>, ApiError> {
    Ok(Json(view(&state, &user).await?))
}

/// Maps a helper answer to an error the user can act on.
fn helper_error(answer: Result<Response, ClientError>) -> ApiError {
    match answer {
        Ok(Response::Error { code, message }) => {
            let code = match code.as_str() {
                "not_installed" => "remote_not_installed",
                "tailscale_offline" => "tailscale_offline",
                "tor_timeout" => "tor_timeout",
                _ => "remote_failed",
            };
            ApiError::BadRequest { code, message }
        }
        Ok(_) => ApiError::Internal(anyhow::anyhow!("unexpected answer from the helper")),
        Err(ClientError::Unavailable(_)) => ApiError::Conflict {
            code: "helper_unavailable",
            message: "mirian-helper is not running.",
        },
        Err(_) => ApiError::Conflict {
            code: "helper_unavailable",
            message: "mirian-helper did not answer.",
        },
    }
}

async fn ask_helper(state: &AppState, request: &Request) -> Result<(), ApiError> {
    match mirian_helper::call(&state.tools.helper_socket, request).await {
        Ok(Response::Remote { tailscale, tor }) => {
            remember(state, &tailscale, &tor);
            Ok(())
        }
        other => Err(helper_error(other)),
    }
}

async fn audit(state: &AppState, user: &CurrentUser, ip: Option<IpAddr>, on: bool, detail: &str) {
    let action = if on {
        "remote.enabled"
    } else {
        "remote.disabled"
    };
    crate::audit::record(&state.db, Some(&user.username), action, Some(detail), ip).await;
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Switch {
    enable: bool,
}

/// Switching a way in on needs the password again; switching it off never does.
async fn set_tailscale(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Json(body): Json<Switch>,
) -> Result<Json<View>, ApiError> {
    if body.enable {
        user.require_recent_auth()?;
    }
    ask_helper(
        &state,
        &Request::Tailscale {
            enable: body.enable,
        },
    )
    .await?;
    audit(&state, &user, ip, body.enable, "Tailscale").await;
    Ok(Json(view(&state, &user).await?))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TorSwitch {
    panel: bool,
    electrs: bool,
}

async fn set_tor(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Json(body): Json<TorSwitch>,
) -> Result<Json<View>, ApiError> {
    let current = helper_status(&state)
        .await
        .map(|(_, tor)| tor)
        .unwrap_or_default();
    if (body.panel && !current.panel) || (body.electrs && !current.electrs) {
        user.require_recent_auth()?;
    }
    ask_helper(
        &state,
        &Request::Tor {
            panel: body.panel,
            electrs: body.electrs,
        },
    )
    .await?;
    let onoff = |on: bool| if on { "on" } else { "off" };
    let detail = format!(
        "Tor: panel {}, electrs {}",
        onoff(body.panel),
        onoff(body.electrs)
    );
    audit(&state, &user, ip, body.panel || body.electrs, &detail).await;
    Ok(Json(view(&state, &user).await?))
}

/// The public domain needs two-factor authentication first.
async fn set_proxy(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Json(mut body): Json<Proxy>,
) -> Result<Json<View>, ApiError> {
    body.domain = body
        .domain
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if !body.domain.is_empty() && !valid_domain(&body.domain) {
        return Err(ApiError::bad_request(
            "invalid_domain",
            "Enter a domain name such as node.example.org.",
        ));
    }
    let was = Proxy::load(&state.db).await?;
    if body.enabled {
        if body.domain.is_empty() {
            return Err(ApiError::bad_request(
                "invalid_domain",
                "Enter the domain the proxy serves.",
            ));
        }
        if !crate::auth::totp::enabled(&state.db, user.user_id).await? {
            return Err(ApiError::Conflict {
                code: "totp_required",
                message: "Turn on two-factor authentication first.",
            });
        }
        if !was.enabled || was.domain != body.domain {
            user.require_recent_auth()?;
        }
    }
    body.save(&state.db).await?;
    set_proxy_flag(&state, body.enabled);
    if body.enabled != was.enabled {
        let detail = format!("reverse proxy {}", body.domain);
        audit(&state, &user, ip, body.enabled, &detail).await;
    }
    Ok(Json(view(&state, &user).await?))
}

/// The header's button: everything off at once, no password needed.
async fn all_off(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
) -> Result<Json<View>, ApiError> {
    // The proxy first: it needs no helper and is the most exposed.
    let mut proxy = Proxy::load(&state.db).await?;
    if proxy.enabled {
        proxy.enabled = false;
        proxy.save(&state.db).await?;
    }
    set_proxy_flag(&state, false);

    let mut failed = None;
    if let Some((tailscale, tor)) = helper_status(&state).await {
        if tailscale.serving
            && let Err(e) = ask_helper(&state, &Request::Tailscale { enable: false }).await
        {
            failed = Some(e);
        }
        if (tor.panel || tor.electrs)
            && let Err(e) = ask_helper(
                &state,
                &Request::Tor {
                    panel: false,
                    electrs: false,
                },
            )
            .await
        {
            failed = Some(e);
        }
    }
    audit(&state, &user, ip, false, "everything").await;
    if let Some(e) = failed {
        return Err(e);
    }
    Ok(Json(view(&state, &user).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domains() {
        assert!(valid_domain("node.example.org"));
        assert!(valid_domain("xn--nd-fka.example"));
        assert!(!valid_domain("localhost"));
        assert!(!valid_domain("-bad.example.org"));
        assert!(!valid_domain("a..b"));
        assert!(!valid_domain("node.example.org/path"));
        assert!(!valid_domain("node example.org"));
        assert!(!valid_domain("node.example.org\n}"));
    }

    #[test]
    fn caddyfile_trusts_only_the_panel_certificate() {
        let text = caddyfile(
            "node.example.org",
            8443,
            Some(Path::new("/var/lib/mirian/tls/cert.pem")),
        );
        assert_eq!(
            text,
            "node.example.org {\n    reverse_proxy https://127.0.0.1:8443 {\n        transport http {\n            tls_trust_pool file /var/lib/mirian/tls/cert.pem\n            tls_server_name localhost\n        }\n    }\n}\n"
        );
    }

    #[test]
    fn caddyfile_without_tls_uses_plain_http() {
        assert_eq!(
            caddyfile("node.example.org", 8443, None),
            "node.example.org {\n    reverse_proxy 127.0.0.1:8443\n}\n"
        );
    }

    #[test]
    fn active_lists_what_is_on() {
        let remote = Remote::new(None, 8443);
        assert_eq!(remote.active().len(), 0);
        assert!(!remote.public());
        remote.tor.store(true, Ordering::Relaxed);
        remote.proxy.store(true, Ordering::Relaxed);
        assert_eq!(remote.active(), ["tor", "proxy"]);
        assert!(remote.public());
    }
}
