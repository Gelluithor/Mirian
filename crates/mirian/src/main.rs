//! Mirian: self-hosted web panel for a Bitcoin Core + electrs node.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use mirian::TlsMode;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "mirian", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Directory for the database, TLS certificate and setup code.
    #[arg(
        long,
        global = true,
        env = "MIRIAN_DATA_DIR",
        default_value = "/var/lib/mirian"
    )]
    data_dir: PathBuf,

    #[command(flatten)]
    serve: ServeArgs,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the web panel (default).
    Serve,
    /// Set a new password for an account (run as root on the server).
    ResetPassword {
        /// Account name; may be omitted when only one account exists.
        #[arg(long)]
        username: Option<String>,
        /// Generate a random passphrase instead of asking for one.
        #[arg(long)]
        generate: bool,
        /// Also turn off two-factor authentication (lost authenticator and backup codes).
        #[arg(long)]
        disable_totp: bool,
    },
}

#[derive(Debug, clap::Args)]
struct ServeArgs {
    /// Address and port to listen on.
    #[arg(
        long,
        global = true,
        env = "MIRIAN_LISTEN",
        default_value = "0.0.0.0:8443"
    )]
    listen: SocketAddr,

    /// HTTPS: `auto` serves HTTPS unless listening on loopback only.
    #[arg(long, global = true, env = "MIRIAN_TLS", value_enum, default_value_t = TlsMode::Auto)]
    tls: TlsMode,

    /// Socket of mirian-helper, which writes the node's configuration files.
    #[arg(
        long,
        global = true,
        env = "MIRIAN_HELPER_SOCKET",
        default_value = mirian_helper::protocol::DEFAULT_SOCKET
    )]
    helper_socket: PathBuf,

    /// systemctl program (tests use a stand-in).
    #[arg(
        long,
        global = true,
        env = "MIRIAN_SYSTEMCTL",
        default_value = "systemctl",
        hide = true
    )]
    systemctl: PathBuf,

    /// journalctl program (tests use a stand-in).
    #[arg(
        long,
        global = true,
        env = "MIRIAN_JOURNALCTL",
        default_value = "journalctl",
        hide = true
    )]
    journalctl: PathBuf,

    /// Bitcoin Core release server (tests use a local one).
    #[arg(
        long,
        global = true,
        env = "MIRIAN_BITCOIN_DIST",
        default_value = "https://bitcoincore.org",
        hide = true
    )]
    bitcoin_dist: String,

    /// Rust release server (tests use a local one).
    #[arg(
        long,
        global = true,
        env = "MIRIAN_RUST_DIST",
        default_value = "https://static.rust-lang.org",
        hide = true
    )]
    rust_dist: String,

    /// Chart with the current blockchain size, used for disk estimates;
    /// `none` uses the built-in figure and contacts no one.
    #[arg(
        long,
        global = true,
        env = "MIRIAN_CHAIN_SIZE_URL",
        default_value = "https://api.blockchain.info/charts/blocks-size?timespan=2weeks&format=json&sampled=true"
    )]
    chain_size_url: String,

    /// crates.io, asked for the latest electrs release; `none` never checks.
    #[arg(
        long,
        global = true,
        env = "MIRIAN_CRATES_URL",
        default_value = "https://crates.io",
        hide = true
    )]
    crates_url: String,

    /// Mirian's releases, for updates of the panel itself; `none` never checks.
    #[arg(
        long,
        global = true,
        env = "MIRIAN_RELEASES_URL",
        default_value = mirian::install::download::MIRIAN_RELEASES,
        hide = true
    )]
    releases_url: String,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    init_tracing();

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            tracing::error!(error = %err, "failed to start async runtime");
            return ExitCode::FAILURE;
        }
    };

    let result = runtime.block_on(async {
        match cli.command {
            Some(Command::Serve) | None => {
                mirian::serve(mirian::Config {
                    data_dir: cli.data_dir,
                    listen: cli.serve.listen,
                    tls: cli.serve.tls,
                    tools: mirian::control::Tools {
                        systemctl: cli.serve.systemctl,
                        journalctl: cli.serve.journalctl,
                        helper_socket: cli.serve.helper_socket,
                    },
                    sources: mirian::install::download::Sources {
                        bitcoin: cli.serve.bitcoin_dist.trim_end_matches('/').to_owned(),
                        rust: cli.serve.rust_dist.trim_end_matches('/').to_owned(),
                        chain_size: Some(cli.serve.chain_size_url)
                            .filter(|url| url != "none" && !url.is_empty()),
                        crates: Some(cli.serve.crates_url.trim_end_matches('/').to_owned())
                            .filter(|url| url != "none" && !url.is_empty()),
                        mirian: Some(cli.serve.releases_url.trim_end_matches('/').to_owned())
                            .filter(|url| url != "none" && !url.is_empty()),
                    },
                })
                .await
            }
            Some(Command::ResetPassword {
                username,
                generate,
                disable_totp,
            }) => {
                mirian::cli::reset_password(
                    &cli.data_dir,
                    username.as_deref(),
                    generate,
                    disable_totp,
                )
                .await
            }
        }
    });

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!("{err:#}");
            ExitCode::FAILURE
        }
    }
}

fn init_tracing() {
    let filter = EnvFilter::try_from_env("MIRIAN_LOG")
        .unwrap_or_else(|_| EnvFilter::new("mirian=info,tower_http=info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_writer(std::io::stderr)
        .init();
}
