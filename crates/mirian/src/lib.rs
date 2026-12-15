//! Mirian library: HTTP server, API and embedded frontend.

pub mod alerts;
pub mod api;
pub mod assets;
pub mod audit;
pub mod auth;
pub mod cli;
pub mod control;
pub mod db;
pub mod error;
pub mod history;
pub mod install;
pub mod monitor;
pub mod node;
pub mod random;
pub mod remote;
pub mod security;
pub mod system;
pub mod tls;
pub mod upgrade;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use axum::Router;
use axum::http::StatusCode;
use sqlx::SqlitePool;
use tower_http::compression::CompressionLayer;
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;

use crate::auth::rate_limit::RateLimiter;
use crate::auth::setup::SetupState;
use crate::monitor::Monitor;

/// Database file name inside the data directory.
pub const DB_FILE: &str = "mirian.sqlite";

/// When to serve HTTPS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum TlsMode {
    /// HTTPS unless listening only on loopback (e.g. behind a reverse proxy or Tailscale).
    Auto,
    /// Always HTTPS with the self-signed certificate.
    On,
    /// Plain HTTP (only behind a TLS-terminating proxy).
    Off,
}

/// Server configuration.
#[derive(Debug, Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    pub listen: SocketAddr,
    pub tls: TlsMode,
    pub tools: control::Tools,
    /// Where the installation wizard downloads releases from.
    pub sources: install::download::Sources,
}

/// Shared application state.
#[derive(Debug, Clone)]
pub struct AppState {
    pub security: Arc<security::SecurityHeaders>,
    pub db: SqlitePool,
    pub setup: Arc<SetupState>,
    pub limiter: Arc<RateLimiter>,
    pub tls_fingerprint: Option<Arc<str>>,
    pub monitor: Monitor,
    pub tools: control::Tools,
    pub installer: install::Installer,
    /// Remote access that is switched on (for the header and login throttling).
    pub remote: Arc<remote::Remote>,
    /// Updates of Mirian itself.
    pub upgrader: upgrade::Upgrader,
}

impl AppState {
    /// Builds the state; security headers are derived from the embedded frontend.
    pub fn new(
        db: SqlitePool,
        setup: SetupState,
        tls_fingerprint: Option<String>,
        monitor: Monitor,
        tools: control::Tools,
        installer: install::Installer,
    ) -> Self {
        let index = assets::index_html();
        let scripts = assets::scripts();
        let scripts: Vec<&str> = scripts.iter().map(String::as_str).collect();
        Self {
            security: Arc::new(security::SecurityHeaders::new(index.as_deref(), &scripts)),
            db,
            setup: Arc::new(setup),
            limiter: Arc::new(RateLimiter::default()),
            tls_fingerprint: tls_fingerprint.map(Arc::from),
            monitor,
            tools,
            upgrader: upgrade::Upgrader::new(
                installer.client().clone(),
                installer.sources().mirian.clone(),
                installer.downloads().to_owned(),
            ),
            installer,
            remote: Arc::new(remote::Remote::default()),
        }
    }

    /// Sets the panel's certificate and port, which the reverse-proxy snippet points at.
    #[must_use]
    pub fn with_remote(mut self, remote: remote::Remote) -> Self {
        self.remote = Arc::new(remote);
        self
    }
}

/// Builds the full HTTP router.
pub fn router(state: AppState) -> Router {
    Router::new()
        .nest("/api", api::router(state.clone()))
        .fallback(assets::serve)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            security::apply_headers,
        ))
        .layer(CompressionLayer::new())
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(30),
        ))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Creates the data directory with mode 0700.
///
/// # Errors
/// Fails on file system errors.
pub fn prepare_data_dir(dir: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("cannot create data directory {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("cannot set permissions on {}", dir.display()))?;
    }
    Ok(())
}

/// Starts the server and runs until SIGINT or SIGTERM.
///
/// # Errors
/// Returns an error when the data directory, database or address cannot be used.
pub async fn serve(config: Config) -> anyhow::Result<()> {
    if !assets::frontend_present() {
        tracing::warn!(
            "frontend is not embedded in this build; run `npm run build` in web/ and rebuild"
        );
    }
    prepare_data_dir(&config.data_dir)?;
    let db = db::open(&config.data_dir.join(DB_FILE)).await?;

    let use_tls = match config.tls {
        TlsMode::On => true,
        TlsMode::Off => false,
        TlsMode::Auto => !config.listen.ip().is_loopback(),
    };
    let material = if use_tls {
        let names = tls::default_names(config.listen.ip());
        Some(tls::load_or_create(&config.data_dir.join("tls"), &names)?)
    } else {
        if !config.listen.ip().is_loopback() {
            tracing::warn!(
                "serving plain HTTP on a network address: browsers only keep the session \
                 cookie over HTTPS, so put a TLS-terminating proxy in front"
            );
        }
        None
    };

    let setup = auth::setup::init(&db, &config.data_dir).await?;
    let monitor = Monitor::spawn(db.clone(), config.data_dir.clone(), config.tools.clone());
    let state = AppState::new(
        db.clone(),
        setup,
        material.as_ref().map(|m| m.fingerprint.clone()),
        monitor,
        config.tools.clone(),
        install::Installer::new(config.sources.clone(), config.data_dir.join("downloads")),
    )
    .with_remote(remote::Remote::new(
        material
            .as_ref()
            .map(|_| config.data_dir.join("tls").join("cert.pem")),
        config.listen.port(),
    ));
    remote::init(&state).await;
    alerts::engine::spawn(state.clone());
    tokio::spawn(purge_sessions_periodically(db));

    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    let handle = axum_server::Handle::new();
    tokio::spawn(shutdown_on_signal(handle.clone()));
    let listen = config.listen;
    let version = env!("CARGO_PKG_VERSION");

    if let Some(material) = material {
        // Ignore the error if a provider was installed already (e.g. in tests).
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let tls_config = axum_server::tls_rustls::RustlsConfig::from_pem(
            material.cert_pem.into_bytes(),
            material.key_pem.into_bytes(),
        )
        .await
        .context("invalid TLS certificate or key")?;
        tracing::info!(
            version,
            fingerprint = %material.fingerprint,
            "Mirian listening on https://{listen}"
        );
        axum_server::bind_rustls(listen, tls_config)
            .handle(handle)
            .serve(app)
            .await
            .with_context(|| format!("cannot serve on {listen}"))
    } else {
        tracing::info!(version, "Mirian listening on http://{listen}");
        axum_server::bind(listen)
            .handle(handle)
            .serve(app)
            .await
            .with_context(|| format!("cannot serve on {listen}"))
    }
}

async fn purge_sessions_periodically(db: SqlitePool) {
    let mut interval = tokio::time::interval(Duration::from_secs(3600));
    loop {
        interval.tick().await;
        match auth::session::purge_expired(&db).await {
            Ok(0) => {}
            Ok(n) => tracing::debug!(sessions = n, "removed expired sessions"),
            Err(err) => tracing::warn!(error = %err, "cannot remove expired sessions"),
        }
    }
}

async fn shutdown_on_signal(handle: axum_server::Handle<SocketAddr>) {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %err, "cannot listen for Ctrl+C");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(err) => {
                tracing::error!(error = %err, "cannot listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("shutting down");
    handle.graceful_shutdown(Some(Duration::from_secs(10)));
}
