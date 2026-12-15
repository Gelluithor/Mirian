//! Runs the helper daemon (normally from `mirian-helper.service`, as root).

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use mirian_helper::config::{DEFAULT_CONFIG, HelperConfig, gid_of, uid_of};
use mirian_helper::server::{Server, bind};

#[derive(Debug, Parser)]
#[command(name = "mirian-helper", version, about)]
struct Cli {
    /// The helper's configuration file (must be owned by root).
    #[arg(long, env = "MIRIAN_HELPER_CONFIG", default_value = DEFAULT_CONFIG)]
    config: PathBuf,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    tracing_subscriber::fmt()
        .with_target(false)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("MIRIAN_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: &Cli) -> anyhow::Result<()> {
    let root = rustix::process::geteuid().is_root();
    // As root, whoever can edit the configuration controls the helper, so it
    // must belong to root. Without root (development and tests) the helper can
    // do no more than its own user, and serves only that user.
    let config = HelperConfig::load(&cli.config, root)?;
    let (allowed, group_id) = if root {
        let passwd = std::fs::read_to_string("/etc/passwd")?;
        let group = std::fs::read_to_string("/etc/group")?;
        let user_id = uid_of(&passwd, &config.panel_user)
            .ok_or_else(|| anyhow::anyhow!("user {} does not exist", config.panel_user))?;
        (vec![0, user_id], gid_of(&group, &config.panel_user))
    } else {
        tracing::warn!("not running as root: serving only this user (development mode)");
        (vec![rustix::process::geteuid().as_raw()], None)
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let listener = bind(&config.socket, group_id)?;
        tracing::info!(
            socket = %config.socket.display(),
            panel_user = %config.panel_user,
            "mirian-helper is listening"
        );
        let server = Server::new(config, allowed);
        tokio::select! {
            result = server.run(listener) => result?,
            _ = tokio::signal::ctrl_c() => {}
        }
        Ok(())
    })
}
