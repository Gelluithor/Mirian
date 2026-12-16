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
    #[command(subcommand)]
    action: Option<Action>,
}

/// One file operation, run by the helper itself after switching to the account
/// that owns the file (never meant to be typed).
#[derive(Debug, clap::Subcommand)]
enum Action {
    /// Replaces a configuration file with the content on standard input.
    #[command(hide = true)]
    WriteConfig { path: PathBuf },
    /// Prints a configuration file.
    #[command(hide = true)]
    ReadConfig { path: PathBuf },
    /// Replaces a program with the verified one on standard input.
    #[command(hide = true)]
    ReplaceProgram { path: PathBuf },
}

/// Larger than any Bitcoin Core or electrs binary.
const MAX_PROGRAM_BYTES: u64 = 512 * 1024 * 1024;

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(action) = cli.action {
        return match file_action(action) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("{message}");
                ExitCode::FAILURE
            }
        };
    }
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
        if root {
            mirian_helper::upgrade::restart_a_stale_panel(&config).await;
        }
        let server = Server::new(config, allowed);
        tokio::select! {
            result = server.run(listener) => result?,
            _ = tokio::signal::ctrl_c() => {}
        }
        Ok(())
    })
}

fn file_action(action: Action) -> Result<(), String> {
    use mirian_helper::files::{MAX_CONFIG_BYTES, read_limited, write_atomically};
    use std::io::{Read, Write};
    match action {
        Action::WriteConfig { path } => {
            let mut content = Vec::new();
            std::io::stdin()
                .take(MAX_CONFIG_BYTES as u64 + 1)
                .read_to_end(&mut content)
                .map_err(|e| e.to_string())?;
            if content.len() > MAX_CONFIG_BYTES {
                return Err("the file is larger than 64 KiB".to_owned());
            }
            write_atomically(&path, &content).map_err(|e| e.to_string())
        }
        Action::ReplaceProgram { path } => {
            let mut content = Vec::new();
            std::io::stdin()
                .take(MAX_PROGRAM_BYTES + 1)
                .read_to_end(&mut content)
                .map_err(|e| e.to_string())?;
            if content.len() as u64 > MAX_PROGRAM_BYTES {
                return Err("the program is too large".to_owned());
            }
            write_atomically(&path, &content).map_err(|e| e.to_string())
        }
        Action::ReadConfig { path } => {
            let content = read_limited(&path)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("{} does not exist", path.display()))?;
            std::io::stdout()
                .write_all(content.as_bytes())
                .map_err(|e| e.to_string())
        }
    }
}
