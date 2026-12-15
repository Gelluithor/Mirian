//! Messages between the panel and the helper.
//!
//! One request per connection: the client writes a single JSON line and the
//! helper answers with a single JSON line. Long installation steps first send
//! any number of [`Response::Progress`] lines. Requests are a closed enum, so
//! the helper can only ever do what is listed here.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

/// Where the helper listens unless its configuration says otherwise.
pub const DEFAULT_SOCKET: &str = "/run/mirian-helper/helper.sock";

/// Largest request line the helper reads (config files are far smaller).
pub const MAX_REQUEST_BYTES: usize = 256 * 1024;

/// Largest response line the client reads.
const MAX_RESPONSE_BYTES: usize = 256 * 1024;

/// Configuration files the helper may replace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigFile {
    Bitcoin,
    Electrs,
}

impl ConfigFile {
    pub const ALL: [Self; 2] = [Self::Bitcoin, Self::Electrs];
}

/// Software the helper installs below its prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Software {
    Bitcoin,
    Electrs,
}

impl Software {
    /// The name of its link and the prefix of its versioned directories.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Bitcoin => "bitcoin",
            Self::Electrs => "electrs",
        }
    }
}

/// Versions of one program installed by the helper.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    /// The version the services run.
    pub current: Option<String>,
    /// Every installed version, oldest first (the helper keeps the current
    /// one and the one before it).
    pub versions: Vec<String>,
}

/// Tailscale on this machine, as far as the panel is concerned.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TailscaleState {
    pub installed: bool,
    /// Logged in and connected to the tailnet.
    pub running: bool,
    /// The machine's name in the tailnet, like `node.tailnet-1234.ts.net`.
    pub name: Option<String>,
    /// `tailscale serve` passes HTTPS on port 443 to the panel.
    pub serving: bool,
}

/// Tor onion services for the panel and electrs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorState {
    pub installed: bool,
    pub panel: bool,
    pub electrs: bool,
    /// `….onion` once Tor has created the service.
    pub panel_onion: Option<String>,
    pub electrs_onion: Option<String>,
}

/// Bitcoin network of a node being installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Network {
    Main,
    Testnet4,
    Signet,
    Regtest,
}

/// Progress of a long operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    /// Machine-readable step, such as `copy`, `verify`, `packages` or `compile`.
    pub stage: String,
    pub done: u64,
    /// Zero when the total is not known.
    pub total: u64,
    /// The latest output line, for the curious.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Checks that the helper is running and answers with its version.
    Ping,
    /// Asks which configuration files the helper manages.
    Paths,
    /// Replaces a configuration file with new content: the one in the helper's
    /// configuration, or `path` when it is the file of a running process (see
    /// [`crate::discover`]).
    WriteConfig {
        file: ConfigFile,
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<PathBuf>,
    },
    /// Reads a configuration file the panel may not read itself (same rules as
    /// `WriteConfig`).
    ReadConfig {
        file: ConfigFile,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<PathBuf>,
    },
    /// Verifies a Bitcoin Core release the panel downloaded and installs its
    /// `bitcoind` and `bitcoin-cli`.
    InstallBitcoin { version: String, min_signatures: u8 },
    /// Creates the service accounts and directories and writes the systemd
    /// units for a node stored below `base_dir`.
    PrepareNode { base_dir: PathBuf, electrs: bool },
    /// Verifies and unpacks a Rust toolchain the panel downloaded.
    InstallToolchain { version: String },
    /// Builds electrs from source with the installed toolchain.
    BuildElectrs { version: String, toolchain: String },
    /// Enables and starts the installed services.
    EnableServices { electrs: bool },
    /// Asks whether `base_dir` may hold a node, by this helper's rules
    /// (answers `Done` or an `invalid_path` error).
    CheckBaseDir { base_dir: PathBuf },
    /// Lists the installed versions of Bitcoin Core and electrs.
    Versions,
    /// Makes an installed version the one the services run (to roll back an
    /// update). The panel restarts the service afterwards.
    Activate { software: Software, version: String },
    /// Names the release file the panel must download to update Mirian to
    /// `version` (it depends on how Mirian was installed).
    MirianArtifact { version: String },
    /// Verifies Mirian `version` from the panel's downloads, installs it and
    /// restarts both services.
    UpgradeMirian { version: String },
    /// Describes the running `software` when Mirian did not install it: its
    /// binary, its services and whether the panel may update it.
    ExternalInfo { software: Software },
    /// Verifies `version` (signatures for Bitcoin Core, a build from source
    /// for electrs), keeps the current binaries, replaces them and restarts
    /// the services that run them. `from` is the version running now.
    UpdateExternal {
        software: Software,
        version: String,
        min_signatures: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        toolchain: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
    },
    /// Puts back the binaries kept by the last `UpdateExternal` and restarts.
    RestoreExternal { software: Software },
    /// Reports Tailscale and the Tor onion services.
    RemoteStatus,
    /// Serves the panel in the tailnet with `tailscale serve`, or stops it.
    Tailscale { enable: bool },
    /// Sets up (or removes) onion services for the panel and electrs. The
    /// ports come from the helper's configuration, never from the request.
    Tor { panel: bool, electrs: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Response {
    Pong {
        version: String,
    },
    Paths {
        bitcoin_conf: Option<PathBuf>,
        electrs_conf: Option<PathBuf>,
        /// Configuration files of the running Bitcoin Core and electrs.
        #[serde(default)]
        running: Vec<crate::discover::Found>,
    },
    Config {
        path: PathBuf,
        /// `None` when the file does not exist.
        content: Option<String>,
    },
    Written {
        path: PathBuf,
    },
    Progress(Progress),
    Installed {
        path: PathBuf,
        version: String,
        #[serde(default)]
        signers: Vec<crate::verify::Signer>,
    },
    Prepared {
        bitcoin_dir: PathBuf,
        electrs_dir: Option<PathBuf>,
        cookie_file: PathBuf,
    },
    Versions {
        bitcoin: Installed,
        electrs: Installed,
    },
    Remote {
        tailscale: TailscaleState,
        tor: TorState,
    },
    External(crate::external::External),
    Artifact {
        name: String,
        /// `archive`, `deb` or `rpm`.
        install: String,
    },
    Done,
    Error {
        code: String,
        message: String,
    },
}

impl Response {
    pub fn error(code: &str, message: impl Into<String>) -> Self {
        Self::Error {
            code: code.to_owned(),
            message: message.into(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("the helper is not running ({0})")]
    Unavailable(std::io::Error),
    #[error("the helper connection failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("the helper sent an invalid answer")]
    Invalid,
    #[error("the helper did not answer in time")]
    Timeout,
}

/// Sends one request to the helper and waits for its answer.
pub async fn call(socket: &Path, request: &Request) -> Result<Response, ClientError> {
    let exchange = async {
        let mut stream = UnixStream::connect(socket)
            .await
            .map_err(ClientError::Unavailable)?;
        let mut line = serde_json::to_vec(request).map_err(|_| ClientError::Invalid)?;
        line.push(b'\n');
        stream.write_all(&line).await?;
        stream.flush().await?;
        let mut reader = BufReader::new(stream);
        let answer = read_line(&mut reader, MAX_RESPONSE_BYTES)
            .await?
            .ok_or(ClientError::Invalid)?;
        serde_json::from_slice(&answer).map_err(|_| ClientError::Invalid)
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), exchange)
        .await
        .map_err(|_| ClientError::Timeout)?
}

/// Sends a long-running request, passing progress lines to `on_progress`
/// until the final answer. Fails if the helper stays silent for `idle`.
pub async fn call_with_progress(
    socket: &Path,
    request: &Request,
    idle: std::time::Duration,
    mut on_progress: impl FnMut(Progress),
) -> Result<Response, ClientError> {
    let mut stream = UnixStream::connect(socket)
        .await
        .map_err(ClientError::Unavailable)?;
    let mut line = serde_json::to_vec(request).map_err(|_| ClientError::Invalid)?;
    line.push(b'\n');
    stream.write_all(&line).await?;
    stream.flush().await?;
    let mut reader = BufReader::new(stream);
    loop {
        let answer = tokio::time::timeout(idle, read_line(&mut reader, MAX_RESPONSE_BYTES))
            .await
            .map_err(|_| ClientError::Timeout)??
            .ok_or(ClientError::Invalid)?;
        match serde_json::from_slice(&answer).map_err(|_| ClientError::Invalid)? {
            Response::Progress(progress) => on_progress(progress),
            other => return Ok(other),
        }
    }
}

/// Reads one `\n`-terminated line of at most `limit` bytes. Returns `None` when
/// the line is too long or the peer closed the connection without one.
pub async fn read_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    limit: usize,
) -> std::io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(None);
        }
        if let Some(end) = available.iter().position(|b| *b == b'\n') {
            line.extend_from_slice(&available[..end]);
            reader.consume(end + 1);
            return Ok((line.len() <= limit).then_some(line));
        }
        let taken = available.len();
        line.extend_from_slice(available);
        reader.consume(taken);
        if line.len() > limit {
            return Ok(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_use_a_tagged_format() {
        let request = Request::WriteConfig {
            file: ConfigFile::Bitcoin,
            content: "server=1\n".into(),
            path: None,
        };
        let json = serde_json::to_string(&request).unwrap();
        assert_eq!(
            json,
            r#"{"op":"write_config","file":"bitcoin","content":"server=1\n"}"#
        );
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), request);
    }

    #[test]
    fn unknown_operations_are_rejected() {
        assert!(serde_json::from_str::<Request>(r#"{"op":"run","cmd":"sh"}"#).is_err());
        assert!(
            serde_json::from_str::<Request>(
                r#"{"op":"write_config","file":"shadow","content":""}"#
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn long_lines_are_refused() {
        let data = [b'a'; 100];
        let mut reader = BufReader::new(&data[..]);
        assert_eq!(read_line(&mut reader, 10).await.unwrap(), None);
        let mut reader = BufReader::new(&b"ok\nrest"[..]);
        assert_eq!(
            read_line(&mut reader, 10).await.unwrap(),
            Some(b"ok".to_vec())
        );
    }
}
