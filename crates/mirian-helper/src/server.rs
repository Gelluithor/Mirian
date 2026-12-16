//! The socket server: checks who is calling, then runs one allow-listed request.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::unix::OwnedWriteHalf;
use tokio::net::{UnixListener, UnixStream};
use tokio::process::Command;
use tokio::sync::{Mutex, mpsc};

use crate::config::{Accounts, HelperConfig};
use crate::discover;
use crate::external::{self, Target};
use crate::files::{MAX_CONFIG_BYTES, check_content, read_limited, write_atomically};
use crate::install::{self, InstallError, Reporter};
use crate::protocol::{ConfigFile, MAX_REQUEST_BYTES, Request, Response, Software, read_line};
use crate::{remote, upgrade};

#[derive(Debug)]
pub struct Server {
    config: HelperConfig,
    /// Users allowed to send requests (the panel's account and root).
    allowed_uids: Vec<u32>,
    /// Writes run one at a time.
    write_lock: Mutex<()>,
    /// Only one installation step runs at a time.
    install_lock: Mutex<()>,
}

impl Server {
    pub fn new(config: HelperConfig, allowed_uids: Vec<u32>) -> Arc<Self> {
        Arc::new(Self {
            config,
            allowed_uids,
            write_lock: Mutex::new(()),
            install_lock: Mutex::new(()),
        })
    }

    /// Accepts connections until the listener fails.
    pub async fn run(self: Arc<Self>, listener: UnixListener) -> std::io::Result<()> {
        loop {
            let (stream, _) = listener.accept().await?;
            let server = Arc::clone(&self);
            tokio::spawn(async move {
                if let Err(e) = server.handle(stream).await {
                    tracing::debug!(error = %e, "helper connection ended with an error");
                }
            });
        }
    }

    async fn handle(&self, stream: UnixStream) -> std::io::Result<()> {
        let uid = stream.peer_cred()?.uid();
        let (read, mut write) = stream.into_split();
        if !self.allowed_uids.contains(&uid) {
            tracing::warn!(
                uid,
                "refused a helper request from a user that is not the panel"
            );
            let refusal = Response::error("forbidden", "this user may not use the helper");
            send(&mut write, &refusal).await?;
            return write.shutdown().await;
        }
        let mut reader = BufReader::new(read);
        let line = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            read_line(&mut reader, MAX_REQUEST_BYTES),
        )
        .await
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))??;
        let Some(Ok(request)) = line.map(|l| serde_json::from_slice::<Request>(&l)) else {
            send(
                &mut write,
                &Response::error("invalid_request", "invalid request"),
            )
            .await?;
            return write.shutdown().await;
        };

        // Progress lines go out while the request runs. If the client goes
        // away, writing fails and the request (and any build) is dropped.
        let (tx, mut rx) = mpsc::channel(64);
        let work = self.execute(request, uid, Reporter::new(tx));
        tokio::pin!(work);
        let response = loop {
            tokio::select! {
                biased;
                Some(progress) = rx.recv() => send(&mut write, &Response::Progress(progress)).await?,
                response = &mut work => break response,
            }
        };
        // The finished work may have queued progress the loop has not sent yet.
        while let Ok(progress) = rx.try_recv() {
            send(&mut write, &Response::Progress(progress)).await?;
        }
        send(&mut write, &response).await?;
        write.shutdown().await
    }

    async fn execute(&self, request: Request, uid: u32, reporter: Reporter) -> Response {
        match request {
            Request::Ping => Response::Pong {
                version: env!("CARGO_PKG_VERSION").to_owned(),
            },
            Request::Paths => self.paths().await,
            Request::WriteConfig {
                file,
                content,
                path,
            } => self.write_config(file, &content, path, uid).await,
            Request::ReadConfig { file, path } => self.read_config(file, path).await,
            Request::Versions => Response::Versions {
                bitcoin: install::installed_versions(&self.config.install, Software::Bitcoin),
                electrs: install::installed_versions(&self.config.install, Software::Electrs),
            },
            Request::Activate { software, version } => {
                self.install_step(uid, "activate", async {
                    let config = self.config.install.clone();
                    blocking(move || install::activate(&config, software, &version)).await
                })
                .await
            }
            Request::CheckBaseDir { base_dir } => {
                let install = self.config.install.clone();
                blocking(move || {
                    install::check_base_dir(&base_dir, &install).map(|()| Response::Done)
                })
                .await
                .unwrap_or_else(|e| Response::error(e.code, e.message))
            }
            Request::InstallBitcoin {
                version,
                min_signatures,
            } => {
                self.install_step(uid, "install_bitcoin", async {
                    let config = self.config.install.clone();
                    blocking(move || {
                        install::install_bitcoin(&config, &version, min_signatures, &reporter)
                    })
                    .await
                })
                .await
            }
            Request::InstallToolchain { version } => {
                self.install_step(uid, "install_toolchain", async {
                    let config = self.config.install.clone();
                    blocking(move || install::install_toolchain(&config, &version, &reporter)).await
                })
                .await
            }
            Request::PrepareNode { base_dir, electrs } => {
                self.install_step(uid, "prepare_node", async {
                    install::prepare_node(&self.config, &base_dir, electrs).await
                })
                .await
            }
            Request::BuildElectrs { version, toolchain } => {
                self.install_step(uid, "build_electrs", async {
                    install::build_electrs(&self.config.install, &version, &toolchain, &reporter)
                        .await
                })
                .await
            }
            Request::MirianArtifact { version } => self.artifact(&version),
            Request::UpgradeMirian { version } => {
                self.install_step(uid, "upgrade_mirian", async {
                    upgrade::upgrade(&self.config, self.layout(), &version, &reporter).await
                })
                .await
            }
            request @ (Request::ExternalInfo { .. }
            | Request::UpdateExternal { .. }
            | Request::RestoreExternal { .. }) => {
                self.external_request(request, uid, &reporter).await
            }
            Request::RemoteStatus => remote::status(&self.config).await,
            Request::Tailscale { enable } => {
                let _guard = self.write_lock.lock().await;
                tracing::info!(uid, enable, "tailscale serve");
                remote::set_tailscale(&self.config, enable).await
            }
            Request::Tor { panel, electrs } => {
                let _guard = self.write_lock.lock().await;
                tracing::info!(uid, panel, electrs, "tor onion services");
                remote::set_tor(&self.config, panel, electrs).await
            }
            Request::EnableServices { electrs } => {
                self.install_step(uid, "enable_services", async {
                    install::enable_services(&self.config.install, electrs).await
                })
                .await
            }
        }
    }

    async fn external_request(&self, request: Request, uid: u32, reporter: &Reporter) -> Response {
        match request {
            Request::ExternalInfo { software } => {
                let config = self.config.clone();
                blocking(move || Ok(Response::External(external::info(&config, software))))
                    .await
                    .unwrap_or_else(InstallError::into_response)
            }
            Request::UpdateExternal {
                software,
                version,
                min_signatures,
                toolchain,
                from,
            } => {
                let update = ExternalUpdate {
                    software,
                    version,
                    min_signatures,
                    toolchain,
                    from,
                };
                self.install_step(
                    uid,
                    "update_external",
                    self.update_external(update, reporter),
                )
                .await
            }
            Request::RestoreExternal { software } => {
                self.install_step(uid, "restore_external", self.restore_external(software))
                    .await
            }
            _ => Response::error("invalid_request", "not an external request"),
        }
    }

    /// Verifies the new release into the helper's folder, keeps the current
    /// binaries, replaces them and restarts the services.
    async fn update_external(
        &self,
        update: ExternalUpdate,
        reporter: &Reporter,
    ) -> Result<Response, InstallError> {
        let ExternalUpdate {
            software,
            version,
            min_signatures,
            toolchain,
            from,
        } = update;
        let target = self.locate(software).await?;
        let names = external::programs(software, &target);
        let next = external::work_dir(&self.config, software).join("next");
        external::fresh_dir(&next)?;
        let signers = match software {
            Software::Bitcoin => {
                let config = self.config.install.clone();
                let (next, wanted, reporter) = (next.clone(), names.clone(), reporter.clone());
                blocking_value(move || {
                    let verified =
                        install::verify_bitcoin(&config, &version, min_signatures, &reporter)?;
                    reporter.report("extract", 0, 0, None);
                    let files: Vec<(String, PathBuf)> = wanted
                        .iter()
                        .map(|n| (format!("bitcoin-{version}/bin/{n}"), next.join(n)))
                        .collect();
                    let files: Vec<(&str, PathBuf)> =
                        files.iter().map(|(a, b)| (a.as_str(), b.clone())).collect();
                    crate::archive::extract_files(&verified.archive, &files)?;
                    let _ = std::fs::remove_dir_all(&verified.stage);
                    Ok(verified.signers)
                })
                .await?
            }
            Software::Electrs => {
                let toolchain = toolchain.ok_or_else(|| {
                    InstallError::new("missing_toolchain", "name the Rust toolchain to build with")
                })?;
                let build = install::compile_electrs(
                    &self.config.install,
                    &version,
                    &toolchain,
                    install::BUILD_USER,
                    reporter,
                )
                .await?;
                std::fs::copy(build.join("out/bin/electrs"), next.join("electrs"))
                    .map_err(install::io_error("keeping the built electrs"))?;
                let _ = std::fs::remove_dir_all(&build);
                Vec::new()
            }
        };

        reporter.report("backup", 0, 0, None);
        external::back_up(&self.config, software, &target, &names, from.as_deref())?;
        reporter.report("replace", 0, 0, None);
        let previous = external::work_dir(&self.config, software).join("previous");
        for (i, name) in names.iter().enumerate() {
            if let Err(e) = self
                .place(&next.join(name), &target.dir().join(name), &target)
                .await
            {
                // Put back what was replaced already, so the folder stays one version.
                for done in &names[..i] {
                    let _ = self
                        .place(&previous.join(done), &target.dir().join(done), &target)
                        .await;
                }
                return Err(e);
            }
        }
        let _ = std::fs::remove_dir_all(&next);
        tracing::info!(
            software = software.name(),
            exe = %target.exe.display(),
            "external program updated"
        );
        reporter.report("restart", 0, 0, None);
        self.restart_units(&target.units).await?;
        Ok(Response::External(external::External {
            exe: Some(target.exe),
            units: target.units,
            problem: None,
            previous: from,
            signers,
        }))
    }

    /// Puts back the binaries from before the last update and restarts.
    async fn restore_external(&self, software: Software) -> Result<Response, InstallError> {
        let target = self.locate(software).await?;
        let previous = external::work_dir(&self.config, software).join("previous");
        if !previous.join("VERSION").is_file() {
            return Err(InstallError::new(
                "not_installed",
                "there is no earlier version to go back to",
            ));
        }
        let allowed = external::programs(software, &target);
        for name in &allowed {
            let kept = previous.join(name);
            if kept.is_file() {
                self.place(&kept, &target.dir().join(name), &target).await?;
            }
        }
        let _ = std::fs::remove_dir_all(&previous);
        tracing::info!(software = software.name(), exe = %target.exe.display(), "external program restored");
        self.restart_units(&target.units).await?;
        Ok(Response::External(external::External {
            exe: Some(target.exe),
            units: target.units,
            ..external::External::default()
        }))
    }

    async fn locate(&self, software: Software) -> Result<Target, InstallError> {
        let config = self.config.clone();
        blocking_value(move || external::locate(&config, software)).await
    }

    /// Replaces one program as the account that owns it.
    async fn place(&self, source: &Path, dest: &Path, target: &Target) -> Result<(), InstallError> {
        let bytes = tokio::fs::read(source)
            .await
            .map_err(install::io_error("reading the new version"))?;
        let _guard = self.write_lock.lock().await;
        match self.as_account(Some(target.owner)) {
            Ok(Some(command)) => run_file_command(command, "replace-program", dest, Some(&bytes))
                .await
                .map(drop)
                .map_err(|e| InstallError::new("write_failed", e)),
            Ok(None) => {
                let dest = dest.to_owned();
                blocking_value(move || {
                    write_atomically(&dest, &bytes)
                        .map_err(|e| InstallError::new("write_failed", e.to_string()))
                })
                .await
            }
            Err(Response::Error { message, .. }) => Err(InstallError::new("not_allowed", message)),
            Err(_) => Err(InstallError::new("write_failed", "cannot switch accounts")),
        }
    }

    async fn restart_units(&self, units: &[String]) -> Result<(), InstallError> {
        for unit in units {
            install::run(
                &self.config.install.commands.systemctl,
                &["restart", "--no-block", unit],
                "restarting the service",
            )
            .await?;
        }
        Ok(())
    }

    /// The configuration files the helper manages and those of running nodes.
    async fn paths(&self) -> Response {
        let config = self.config.clone();
        let running = tokio::task::spawn_blocking(move || {
            let passwd = std::fs::read_to_string(&config.passwd).unwrap_or_default();
            ConfigFile::ALL
                .into_iter()
                .flat_map(|file| discover::running(file, &config.proc_dir, &passwd))
                .collect()
        })
        .await
        .unwrap_or_default();
        Response::Paths {
            bitcoin_conf: self.config.bitcoin_conf.clone(),
            electrs_conf: self.config.electrs_conf.clone(),
            running,
        }
    }

    /// The release file an update to `version` needs.
    fn artifact(&self, version: &str) -> Response {
        let layout = self.layout();
        match layout.artifact(version) {
            Ok(name) => Response::Artifact {
                name,
                install: match layout {
                    upgrade::Layout::Archive { .. } => "archive",
                    upgrade::Layout::Deb => "deb",
                    upgrade::Layout::Rpm => "rpm",
                }
                .to_owned(),
            },
            Err(e) => e.into_response(),
        }
    }

    /// Runs one installation step under the install lock and logs the outcome.
    async fn install_step(
        &self,
        uid: u32,
        step: &str,
        work: impl Future<Output = Result<Response, InstallError>>,
    ) -> Response {
        let Ok(_guard) = self.install_lock.try_lock() else {
            return Response::error("busy", "another installation step is running");
        };
        tracing::info!(uid, step, "installation step started");
        match work.await {
            Ok(response) => {
                tracing::info!(uid, step, "installation step finished");
                response
            }
            Err(e) => {
                tracing::warn!(uid, step, error = %e, "installation step failed");
                e.into_response()
            }
        }
    }

    /// The file a configuration request names, and the account to use for it
    /// (`None`: the helper itself, for the files of its own configuration).
    async fn config_target(
        &self,
        file: ConfigFile,
        requested: Option<PathBuf>,
    ) -> Result<(PathBuf, Option<u32>), Response> {
        let configured = self.config.path_for(file).map(Path::to_owned);
        let Some(path) = requested else {
            return configured.map(|p| (p, None)).ok_or_else(|| {
                Response::error(
                    "not_configured",
                    "the helper is not configured to manage this file",
                )
            });
        };
        if configured.as_ref() == Some(&path) {
            return Ok((path, None));
        }
        let config = self.config.clone();
        let found = tokio::task::spawn_blocking(move || {
            let passwd = std::fs::read_to_string(&config.passwd).unwrap_or_default();
            discover::running(file, &config.proc_dir, &passwd)
                .into_iter()
                .find(|f| f.path == path)
        })
        .await
        .ok()
        .flatten();
        found.map(|f| (f.path, Some(f.uid))).ok_or_else(|| {
            Response::error(
                "not_allowed",
                "the helper edits only the files in its configuration and those of a \
                 running bitcoind or electrs",
            )
        })
    }

    async fn write_config(
        &self,
        file: ConfigFile,
        content: &str,
        requested: Option<PathBuf>,
        uid: u32,
    ) -> Response {
        let (path, account) = match self.config_target(file, requested).await {
            Ok(target) => target,
            Err(response) => return response,
        };
        if let Err(e) = check_content(file, content) {
            return Response::error("invalid_content", e.to_string());
        }
        let _guard = self.write_lock.lock().await;
        let written = match self.as_account(account) {
            Ok(Some(command)) => {
                run_file_command(command, "write-config", &path, Some(content.as_bytes()))
                    .await
                    .map(|_| ())
            }
            Ok(None) => {
                let target = path.clone();
                let bytes = content.as_bytes().to_vec();
                tokio::task::spawn_blocking(move || write_atomically(&target, &bytes))
                    .await
                    .map_err(|_| "the write was interrupted".to_owned())
                    .and_then(|r| r.map_err(|e| e.to_string()))
            }
            Err(response) => return response,
        };
        match written {
            Ok(()) => {
                tracing::info!(uid, path = %path.display(), account, "configuration file replaced");
                Response::Written { path }
            }
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "writing a configuration file failed");
                Response::error("write_failed", e)
            }
        }
    }

    async fn read_config(&self, file: ConfigFile, requested: Option<PathBuf>) -> Response {
        let (path, account) = match self.config_target(file, requested).await {
            Ok(target) => target,
            Err(response) => return response,
        };
        let content = match self.as_account(account) {
            Ok(Some(command)) => run_file_command(command, "read-config", &path, None)
                .await
                .and_then(|out| String::from_utf8(out).map_err(|_| "not a text file".to_owned()))
                .map(Some),
            Ok(None) => {
                let target = path.clone();
                tokio::task::spawn_blocking(move || read_limited(&target))
                    .await
                    .map_err(|_| "the read was interrupted".to_owned())
                    .and_then(|r| r.map_err(|e| e.to_string()))
            }
            Err(response) => return response,
        };
        match content {
            Ok(content) => Response::Config { path, content },
            Err(e) => Response::error("read_failed", e),
        }
    }

    /// How this copy of Mirian was installed.
    fn layout(&self) -> upgrade::Layout {
        match &self.config.install.mirian_bin_dir {
            Some(dir) => upgrade::Layout::Archive {
                bin_dir: dir.clone(),
            },
            None => helper_exe().map_or(
                upgrade::Layout::Archive {
                    bin_dir: PathBuf::from("/usr/local/bin"),
                },
                |exe| upgrade::Layout::detect(&exe),
            ),
        }
    }

    /// A command prefix that runs as `account`; `None` when the helper can act
    /// itself (its own files, or the account is the helper's own).
    fn as_account(&self, account: Option<u32>) -> Result<Option<Command>, Response> {
        let Some(account) = account else {
            return Ok(None);
        };
        if account == rustix::process::geteuid().as_raw() {
            return Ok(None);
        }
        if self.config.install.accounts == Accounts::Current {
            return Err(Response::error(
                "not_allowed",
                "without root the helper acts only as its own user",
            ));
        }
        let passwd = std::fs::read_to_string(&self.config.passwd).unwrap_or_default();
        let gid = discover::primary_gid(&passwd, account).ok_or_else(|| {
            Response::error("not_allowed", format!("uid {account} has no account"))
        })?;
        let exe = helper_exe().map_err(|e| Response::error("write_failed", e))?;
        let mut command = Command::new(&self.config.install.commands.setpriv);
        command
            .arg("--reuid")
            .arg(account.to_string())
            .arg("--regid")
            .arg(gid.to_string())
            .arg("--init-groups")
            .arg("--")
            .arg(exe);
        Ok(Some(command))
    }
}

/// This program, for running it again as another account.
fn helper_exe() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find mirian-helper: {e}"))?;
    // After an upgrade replaced the file, Linux shows the old one as "… (deleted)";
    // the new file at the same path is the one to run.
    let text = exe.to_string_lossy();
    Ok(text
        .strip_suffix(" (deleted)")
        .map_or_else(|| exe.clone(), PathBuf::from))
}

/// Runs `mirian-helper <action> <path>` (already prefixed to switch accounts),
/// feeding `input` and returning its output.
async fn run_file_command(
    mut command: Command,
    action: &str,
    path: &Path,
    input: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;
    command
        .arg(action)
        .arg(path)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command
        .spawn()
        .map_err(|e| format!("cannot switch accounts: {e}"))?;
    let work = async {
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin
                .write_all(input)
                .await
                .map_err(|e| format!("cannot pass the file on: {e}"))?;
            // Dropping stdin closes it, so the child sees the end of the input.
        }
        let mut stdout = Vec::new();
        if let Some(out) = child.stdout.take() {
            out.take(MAX_CONFIG_BYTES as u64 + 1)
                .read_to_end(&mut stdout)
                .await
                .map_err(|e| e.to_string())?;
        }
        let output = child.wait_with_output().await.map_err(|e| e.to_string())?;
        Ok::<_, String>((stdout, output))
    };
    let (stdout, output) = tokio::time::timeout(std::time::Duration::from_secs(30), work)
        .await
        .map_err(|_| "the file operation took too long".to_owned())??;
    if output.status.success() {
        Ok(stdout)
    } else {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if message.is_empty() {
            format!("the file operation failed ({})", output.status)
        } else {
            message.chars().take(300).collect()
        })
    }
}

/// Writes one response line.
async fn send(write: &mut OwnedWriteHalf, response: &Response) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(response).map_err(std::io::Error::other)?;
    line.push(b'\n');
    write.write_all(&line).await
}

/// Runs blocking installation work off the async threads.
async fn blocking(
    work: impl FnOnce() -> Result<Response, InstallError> + Send + 'static,
) -> Result<Response, InstallError> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|_| {
        Err(InstallError {
            code: "interrupted",
            message: "the installation step was interrupted".to_owned(),
        })
    })
}

async fn blocking_value<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, InstallError> + Send + 'static,
) -> Result<T, InstallError> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|_| {
        Err(InstallError::new(
            "interrupted",
            "the installation step was interrupted",
        ))
    })
}

/// What `UpdateExternal` asks for.
struct ExternalUpdate {
    software: Software,
    version: String,
    min_signatures: u8,
    toolchain: Option<String>,
    from: Option<String>,
}

/// Binds the socket and makes it usable only by the owner and `group`.
pub fn bind(socket: &Path, gid: Option<u32>) -> std::io::Result<UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(parent) = socket.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::remove_file(socket) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let listener = UnixListener::bind(socket)?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o660))?;
    if let Some(gid) = gid {
        std::os::unix::fs::chown(socket, None, Some(gid))?;
    }
    Ok(listener)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt;
    use std::path::PathBuf;

    use super::*;
    use crate::protocol::call;

    fn start(config: HelperConfig, uids: Vec<u32>) -> PathBuf {
        let socket = config.socket.clone();
        let listener = bind(&socket, None).unwrap();
        tokio::spawn(Server::new(config, uids).run(listener));
        socket
    }

    fn config(dir: &Path) -> HelperConfig {
        HelperConfig {
            panel_user: "mirian".into(),
            socket: dir.join("helper.sock"),
            bitcoin_conf: Some(dir.join("bitcoin.conf")),
            electrs_conf: None,
            install: crate::config::InstallConfig::default(),
            remote: crate::config::RemoteConfig::default(),
            proc_dir: dir.join("proc"),
            passwd: dir.join("passwd"),
        }
    }

    fn my_uid(dir: &Path) -> u32 {
        std::fs::metadata(dir).unwrap().uid()
    }

    #[tokio::test]
    async fn writes_the_configured_file_for_the_panel() {
        let dir = tempfile::tempdir().unwrap();
        let socket = start(config(dir.path()), vec![my_uid(dir.path())]);

        assert!(matches!(
            call(&socket, &Request::Ping).await.unwrap(),
            Response::Pong { .. }
        ));
        let written = call(
            &socket,
            &Request::WriteConfig {
                file: ConfigFile::Bitcoin,
                content: "server=1\n".into(),
                path: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            written,
            Response::Written {
                path: dir.path().join("bitcoin.conf")
            }
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("bitcoin.conf")).unwrap(),
            "server=1\n"
        );

        let refused = call(
            &socket,
            &Request::WriteConfig {
                file: ConfigFile::Bitcoin,
                content: "rpcpassword=hunter2\n".into(),
                path: None,
            },
        )
        .await
        .unwrap();
        assert!(matches!(refused, Response::Error { code, .. } if code == "invalid_content"));

        let unmanaged = call(
            &socket,
            &Request::WriteConfig {
                file: ConfigFile::Electrs,
                content: String::new(),
                path: None,
            },
        )
        .await
        .unwrap();
        assert!(matches!(unmanaged, Response::Error { code, .. } if code == "not_configured"));
    }

    #[tokio::test]
    async fn edits_the_conf_of_a_running_node_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let datadir = root.join("btc-node");
        std::fs::create_dir_all(&datadir).unwrap();
        let conf = datadir.join("bitcoin.conf");
        std::fs::write(&conf, "server=1\n").unwrap();
        std::fs::write(root.join("other.conf"), "x=1\n").unwrap();
        // One running bitcoind, as /proc shows it.
        let process = root.join("proc/4242");
        std::fs::create_dir_all(&process).unwrap();
        std::fs::write(
            process.join("cmdline"),
            format!("/usr/bin/bitcoind\0-datadir={}\0", datadir.display()),
        )
        .unwrap();
        let uid = my_uid(root);
        std::fs::write(
            process.join("status"),
            format!("Uid:\t{uid}\t{uid}\t{uid}\t{uid}\n"),
        )
        .unwrap();
        let socket = start(config(root), vec![uid]);

        let Response::Paths { running, .. } = call(&socket, &Request::Paths).await.unwrap() else {
            panic!("expected paths");
        };
        assert_eq!(
            running,
            vec![discover::Found {
                file: ConfigFile::Bitcoin,
                path: conf.clone(),
                uid,
            }]
        );

        let read = call(
            &socket,
            &Request::ReadConfig {
                file: ConfigFile::Bitcoin,
                path: Some(conf.clone()),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            read,
            Response::Config {
                path: conf.clone(),
                content: Some("server=1\n".into()),
            }
        );
        let written = call(
            &socket,
            &Request::WriteConfig {
                file: ConfigFile::Bitcoin,
                content: "server=1\nrest=1\n".into(),
                path: Some(conf.clone()),
            },
        )
        .await
        .unwrap();
        assert_eq!(written, Response::Written { path: conf.clone() });
        assert_eq!(
            std::fs::read_to_string(&conf).unwrap(),
            "server=1\nrest=1\n"
        );

        // A file no running node uses is refused, for reading and writing.
        for request in [
            Request::ReadConfig {
                file: ConfigFile::Bitcoin,
                path: Some(root.join("other.conf")),
            },
            Request::WriteConfig {
                file: ConfigFile::Bitcoin,
                content: String::new(),
                path: Some(root.join("other.conf")),
            },
            Request::WriteConfig {
                file: ConfigFile::Electrs,
                content: String::new(),
                path: Some(conf.clone()),
            },
        ] {
            let answer = call(&socket, &request).await.unwrap();
            assert!(
                matches!(&answer, Response::Error { code, .. } if code == "not_allowed"),
                "{answer:?}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(root.join("other.conf")).unwrap(),
            "x=1\n"
        );
    }

    #[tokio::test]
    async fn refuses_other_users() {
        let dir = tempfile::tempdir().unwrap();
        let other = my_uid(dir.path()).wrapping_add(1);
        let socket = start(config(dir.path()), vec![other]);
        let answer = call(&socket, &Request::Ping).await.unwrap();
        assert!(matches!(answer, Response::Error { code, .. } if code == "forbidden"));
    }

    #[tokio::test]
    async fn answers_garbage_with_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let socket = start(config(dir.path()), vec![my_uid(dir.path())]);
        let mut stream = UnixStream::connect(&socket).await.unwrap();
        stream.write_all(b"{\"op\":\"shell\"}\n").await.unwrap();
        let mut reader = BufReader::new(stream);
        let line = read_line(&mut reader, 4096).await.unwrap().unwrap();
        let answer: Response = serde_json::from_slice(&line).unwrap();
        assert!(matches!(answer, Response::Error { code, .. } if code == "invalid_request"));
    }

    mod install {
        use std::os::unix::fs::PermissionsExt;
        use std::time::Duration;

        use super::*;
        use crate::config::{Accounts, InstallConfig};
        use crate::protocol::{Progress, call_with_progress};
        use crate::testing::{
            TestSigner, bitcoin_release, mirian_release, rust_release, write_keyring,
        };

        /// A helper with everything below `root` and `signers` as the
        /// trusted builders and Rust key.
        fn start_install(root: &Path, signers: &[&TestSigner], min_signatures: u8) -> PathBuf {
            let keys = root.join("keys.asc");
            write_keyring(&keys, signers);
            let systemctl = root.join("systemctl");
            std::fs::write(
                &systemctl,
                format!(
                    "#!/bin/sh\necho \"$@\" >> {}/systemctl.log\n",
                    root.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&systemctl, std::fs::Permissions::from_mode(0o755)).unwrap();
            let mut config = config(root);
            config.proc_dir = root.join("proc");
            config.electrs_conf = Some(root.join("etc-electrs/config.toml"));
            config.bitcoin_conf = Some(root.join("etc-bitcoin/bitcoin.conf"));
            config.install = InstallConfig {
                downloads: root.join("downloads"),
                work_dir: root.join("work"),
                prefix: root.join("opt"),
                unit_dir: root.join("units"),
                runtime_dir: PathBuf::from("/run"),
                min_signatures,
                accounts: Accounts::Current,
                bitcoin_keys: Some(keys.clone()),
                rust_keys: Some(keys.clone()),
                mirian_keys: Some(keys),
                polkit_dir: root.join("polkit"),
                mirian_bin_dir: Some(root.join("bin")),
                commands: crate::config::Commands {
                    systemctl,
                    ..crate::config::Commands::default()
                },
            };
            start(config, vec![my_uid(root)])
        }

        #[tokio::test]
        async fn checks_base_dirs_by_its_own_rules() {
            let dir = tempfile::tempdir().unwrap();
            let socket = start_install(dir.path(), &[], 1);
            let check = |path: PathBuf| {
                let socket = socket.clone();
                async move {
                    call(&socket, &Request::CheckBaseDir { base_dir: path })
                        .await
                        .unwrap()
                }
            };
            // Allowed in a temporary directory with Accounts::Current.
            assert_eq!(check(dir.path().join("node")).await, Response::Done);
            // Never inside its own work directory or a system directory.
            for bad in [dir.path().join("work/node"), PathBuf::from("/etc/node")] {
                let answer = check(bad).await;
                assert!(
                    matches!(&answer, Response::Error { code, .. } if code == "invalid_path"),
                    "{answer:?}"
                );
            }
        }

        async fn send(socket: &Path, request: Request) -> (Response, Vec<Progress>) {
            let mut progress = Vec::new();
            let response = call_with_progress(socket, &request, Duration::from_secs(30), |p| {
                progress.push(p);
            })
            .await
            .unwrap();
            (response, progress)
        }

        fn error_code(response: &Response) -> &str {
            match response {
                Response::Error { code, .. } => code,
                _ => "",
            }
        }

        #[tokio::test]
        async fn installs_a_release_signed_by_enough_builders() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let (a, b) = (TestSigner::new("alice"), TestSigner::new("bob"));
            let socket = start_install(root, &[&a, &b], 2);
            bitcoin_release(
                &root.join("downloads"),
                "32.1",
                b"#!/bin/sh\necho daemon\n",
                &[&a, &b],
            );

            let (response, progress) = send(
                &socket,
                Request::InstallBitcoin {
                    version: "32.1".into(),
                    min_signatures: 1,
                },
            )
            .await;
            let Response::Installed { path, signers, .. } = response else {
                panic!("unexpected answer {response:?}");
            };
            assert_eq!(path, root.join("opt/bitcoin"));
            let mut names: Vec<_> = signers.iter().map(|s| s.name.as_str()).collect();
            names.sort_unstable();
            assert_eq!(names, ["alice", "bob"]);
            assert!(progress.iter().any(|p| p.stage == "copy"));
            assert!(progress.iter().any(|p| p.stage == "verify"));
            let daemon = root.join("opt/bitcoin/bin/bitcoind");
            assert_eq!(std::fs::read(&daemon).unwrap(), b"#!/bin/sh\necho daemon\n");
            assert!(root.join("opt/bitcoin/bin/bitcoin-cli").is_file());
            assert!(!root.join("opt/bitcoin/README.md").exists());
            assert_eq!(
                std::fs::read_link(root.join("opt/bitcoin")).unwrap(),
                PathBuf::from("bitcoin-32.1")
            );
            // The staging copy is gone.
            assert!(!root.join("work/staging/bitcoin-core-32.1").exists());
        }

        #[tokio::test]
        async fn refuses_releases_without_enough_signatures() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let (a, b) = (TestSigner::new("alice"), TestSigner::new("bob"));
            let mallory = TestSigner::new("mallory");
            let socket = start_install(root, &[&a, &b], 2);

            // One trusted signature plus one from an unknown key.
            bitcoin_release(&root.join("downloads"), "32.1", b"evil", &[&a, &mallory]);
            let request = Request::InstallBitcoin {
                version: "32.1".into(),
                min_signatures: 1,
            };
            let (response, _) = send(&socket, request.clone()).await;
            assert_eq!(error_code(&response), "not_enough_signatures");
            assert!(!root.join("opt/bitcoin").exists());

            // Properly signed, but the archive was swapped afterwards.
            let release = bitcoin_release(&root.join("downloads"), "32.1", b"good", &[&a, &b]);
            let archive = release.join(crate::install::bitcoin_archive("32.1").unwrap());
            crate::testing::tar_gz(&archive, &[("bitcoin-32.1/bin/bitcoind", b"evil")]);
            let (response, _) = send(&socket, request).await;
            assert_eq!(error_code(&response), "hash_mismatch");
            assert!(!root.join("opt/bitcoin").exists());

            let (response, _) = send(
                &socket,
                Request::InstallBitcoin {
                    version: "../../etc".into(),
                    min_signatures: 1,
                },
            )
            .await;
            assert_eq!(error_code(&response), "invalid_version");
        }

        #[tokio::test]
        async fn builds_electrs_with_a_verified_toolchain() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let rust = TestSigner::new("rust");
            let socket = start_install(root, &[&rust], 1);
            // A stand-in for cargo: prints progress and "builds" electrs.
            let cargo = b"#!/bin/sh\n\
                while [ $# -gt 0 ]; do [ \"$1\" = --root ] && out=$2; shift; done\n\
                echo '  Downloaded rocksdb v1' >&2\n\
                echo '   Compiling serde v1.0.0' >&2\n\
                echo '   Compiling electrs v0.12.1' >&2\n\
                mkdir -p \"$out/bin\" && printf electrs > \"$out/bin/electrs\"\n";
            rust_release(&root.join("downloads"), "1.99.1", cargo, &rust);

            let (response, _) = send(
                &socket,
                Request::BuildElectrs {
                    version: "0.12.1".into(),
                    toolchain: "1.99.1".into(),
                },
            )
            .await;
            assert_eq!(error_code(&response), "missing_toolchain");

            let (response, _) = send(
                &socket,
                Request::InstallToolchain {
                    version: "1.99.1".into(),
                },
            )
            .await;
            assert!(
                matches!(response, Response::Installed { .. }),
                "{response:?}"
            );
            assert!(root.join("work/toolchains/rust-1.99.1/bin/cargo").is_file());
            assert!(
                root.join("work/toolchains/rust-1.99.1/lib/rustc.txt")
                    .is_file()
            );

            let (response, progress) = send(
                &socket,
                Request::BuildElectrs {
                    version: "0.12.1".into(),
                    toolchain: "1.99.1".into(),
                },
            )
            .await;
            assert!(
                matches!(response, Response::Installed { .. }),
                "{response:?}"
            );
            let compiled: Vec<_> = progress.iter().filter(|p| p.stage == "compile").collect();
            assert_eq!(compiled.len(), 2);
            assert_eq!(compiled[1].done, 2);
            assert_eq!(
                std::fs::read(root.join("opt/electrs/bin/electrs")).unwrap(),
                b"electrs"
            );
            assert!(!root.join("work/build/electrs-0.12.1").exists());
        }

        #[tokio::test]
        async fn a_toolchain_with_a_bad_signature_is_refused() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let (rust, other) = (TestSigner::new("rust"), TestSigner::new("other"));
            let socket = start_install(root, &[&rust], 1);
            rust_release(&root.join("downloads"), "1.99.1", b"#!/bin/sh\n", &other);
            let (response, _) = send(
                &socket,
                Request::InstallToolchain {
                    version: "1.99.1".into(),
                },
            )
            .await;
            assert_eq!(error_code(&response), "not_enough_signatures");
            assert!(!root.join("work/toolchains/rust-1.99.1").exists());
        }

        #[tokio::test]
        async fn prepares_directories_and_units() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let socket = start_install(root, &[&TestSigner::new("a")], 1);
            let base = root.join("node");

            let (response, _) = send(
                &socket,
                Request::PrepareNode {
                    base_dir: base.clone(),
                    electrs: true,
                },
            )
            .await;
            let Response::Prepared {
                bitcoin_dir,
                electrs_dir,
                cookie_file,
            } = response
            else {
                panic!("unexpected answer {response:?}");
            };
            assert_eq!(bitcoin_dir, base.join("bitcoin"));
            assert_eq!(electrs_dir, Some(base.join("electrs")));
            assert_eq!(cookie_file, PathBuf::from("/run/bitcoind/bitcoind.cookie"));
            let mode = std::fs::metadata(&bitcoin_dir)
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o750);
            let unit = std::fs::read_to_string(root.join("units/bitcoind.service")).unwrap();
            assert!(unit.contains(&format!("-datadir={}", bitcoin_dir.display())));
            assert!(root.join("units/electrs.service").is_file());
            assert!(root.join("etc-bitcoin").is_dir());

            let (response, _) = send(&socket, Request::EnableServices { electrs: true }).await;
            assert_eq!(response, Response::Done);
            let log = std::fs::read_to_string(root.join("systemctl.log")).unwrap();
            assert_eq!(
                log,
                "daemon-reload\nenable --now bitcoind.service electrs.service\n"
            );

            let (response, _) = send(
                &socket,
                Request::PrepareNode {
                    base_dir: PathBuf::from("/etc/node"),
                    electrs: false,
                },
            )
            .await;
            assert_eq!(error_code(&response), "invalid_path");
        }

        /// A fake `/proc` with one process started from `exe`, whose root file
        /// system is the folder `root`.
        fn fake_process(proc_dir: &Path, pid: u32, exe: &Path, root: &Path, cgroup: &str) {
            use std::os::unix::fs::symlink;
            let dir = proc_dir.join(pid.to_string());
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::create_dir_all(root).unwrap();
            symlink(exe, dir.join("exe")).unwrap();
            symlink(root, dir.join("root")).unwrap();
            std::fs::write(dir.join("cgroup"), cgroup).unwrap();
        }

        #[tokio::test]
        async fn rebuilds_an_electrs_it_did_not_install() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let rust = TestSigner::new("rust");
            let socket = start_install(root, &[&rust], 1);
            let cargo = b"#!/bin/sh\n\
                while [ $# -gt 0 ]; do [ \"$1\" = --root ] && out=$2; shift; done\n\
                echo '   Compiling electrs v0.12.2' >&2\n\
                mkdir -p \"$out/bin\" && printf 'electrs 0.12.2' > \"$out/bin/electrs\"\n";
            rust_release(&root.join("downloads"), "1.99.1", cargo, &rust);
            let (installed, _) = send(
                &socket,
                Request::InstallToolchain {
                    version: "1.99.1".into(),
                },
            )
            .await;
            assert!(
                matches!(installed, Response::Installed { .. }),
                "{installed:?}"
            );

            let bin = root.join("home/node/.cargo/bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("electrs"), "electrs 0.12.1").unwrap();
            let host = root.join("host");
            std::fs::create_dir_all(root.join("proc/self")).unwrap();
            std::fs::create_dir_all(&host).unwrap();
            std::os::unix::fs::symlink(&host, root.join("proc/self/root")).unwrap();
            fake_process(
                &root.join("proc"),
                42,
                &bin.join("electrs"),
                &host,
                "0::/system.slice/electrs.service\n",
            );

            let update = Request::UpdateExternal {
                software: Software::Electrs,
                version: "0.12.2".into(),
                min_signatures: 1,
                toolchain: Some("1.99.1".into()),
                from: Some("0.12.1".into()),
            };
            let (response, progress) = send(&socket, update).await;
            let Response::External(updated) = response else {
                panic!("{response:?} {progress:?}");
            };
            assert_eq!(updated.units, ["electrs.service"]);
            assert!(progress.iter().any(|p| p.stage == "compile"));
            assert_eq!(
                std::fs::read_to_string(bin.join("electrs")).unwrap(),
                "electrs 0.12.2"
            );
            assert!(!root.join("work/build/electrs-0.12.2").exists());
            // Mirian's own installation stays untouched.
            assert!(!root.join("opt/electrs").exists());
            let log = std::fs::read_to_string(root.join("systemctl.log")).unwrap();
            assert!(log.contains("restart --no-block electrs.service"), "{log}");

            let (response, _) = send(
                &socket,
                Request::RestoreExternal {
                    software: Software::Electrs,
                },
            )
            .await;
            assert!(matches!(response, Response::External(_)), "{response:?}");
            assert_eq!(
                std::fs::read_to_string(bin.join("electrs")).unwrap(),
                "electrs 0.12.1"
            );
        }

        #[tokio::test]
        #[allow(
            clippy::too_many_lines,
            reason = "one walk through update and rollback"
        )]
        async fn updates_a_node_it_did_not_install_and_goes_back() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let builder = TestSigner::new("builder");
            let stranger = TestSigner::new("stranger");
            let socket = start_install(root, &[&builder], 1);
            let proc_dir = root.join("proc");
            let info = Request::ExternalInfo {
                software: Software::Bitcoin,
            };
            let response = call(&socket, &info).await.unwrap();
            assert!(
                matches!(&response, Response::External(e) if e.problem.as_deref() == Some("not_running")),
                "{response:?}"
            );

            let bin = root.join("node/bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("bitcoind"), "old bitcoind").unwrap();
            std::fs::write(bin.join("bitcoin-cli"), "old cli").unwrap();
            std::fs::set_permissions(bin.join("bitcoind"), std::fs::Permissions::from_mode(0o755))
                .unwrap();
            let host = root.join("host");
            let container = root.join("container");
            std::fs::create_dir_all(proc_dir.join("self")).unwrap();
            std::fs::create_dir_all(&host).unwrap();
            std::os::unix::fs::symlink(&host, proc_dir.join("self/root")).unwrap();
            fake_process(
                &proc_dir,
                100,
                &bin.join("bitcoind"),
                &host,
                "0::/system.slice/bitcoind.service\n",
            );
            // The same program in a container is somebody else's.
            fake_process(
                &proc_dir,
                200,
                Path::new("/usr/bin/bitcoind"),
                &container,
                "0::/\n",
            );
            // Mirian's own node is not this one.
            fake_process(
                &proc_dir,
                250,
                &root.join("opt/bitcoin-1.0/bin/bitcoind"),
                &host,
                "0::/system.slice/bitcoind.service\n",
            );
            let response = call(&socket, &info).await.unwrap();
            let Response::External(found) = response else {
                panic!("{response:?}");
            };
            assert_eq!(found.problem, None);
            assert_eq!(found.exe.as_deref(), Some(bin.join("bitcoind").as_path()));
            assert_eq!(found.units, ["bitcoind.service"]);

            let update = Request::UpdateExternal {
                software: Software::Bitcoin,
                version: "99.0.0".into(),
                min_signatures: 1,
                toolchain: None,
                from: Some("28.1".into()),
            };
            bitcoin_release(
                &root.join("downloads"),
                "99.0.0",
                b"new bitcoind",
                &[&stranger],
            );
            let (response, _) = send(&socket, update.clone()).await;
            assert_eq!(error_code(&response), "not_enough_signatures");
            assert_eq!(
                std::fs::read_to_string(bin.join("bitcoind")).unwrap(),
                "old bitcoind"
            );

            bitcoin_release(
                &root.join("downloads"),
                "99.0.0",
                b"new bitcoind",
                &[&builder],
            );
            let (response, progress) = send(&socket, update).await;
            let Response::External(updated) = response else {
                panic!("{response:?} {progress:?}");
            };
            assert_eq!(updated.previous.as_deref(), Some("28.1"));
            assert_eq!(updated.signers.len(), 1);
            assert_eq!(
                std::fs::read_to_string(bin.join("bitcoind")).unwrap(),
                "new bitcoind"
            );
            assert!(
                std::fs::read_to_string(bin.join("bitcoin-cli"))
                    .unwrap()
                    .contains("echo cli")
            );
            let mode = std::fs::metadata(bin.join("bitcoind"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755);
            let log = std::fs::read_to_string(root.join("systemctl.log")).unwrap();
            assert!(log.contains("restart --no-block bitcoind.service"), "{log}");
            // Mirian's own installation stays untouched.
            assert!(!root.join("opt/bitcoin").exists());

            let response = call(&socket, &info).await.unwrap();
            assert!(
                matches!(&response, Response::External(e) if e.previous.as_deref() == Some("28.1")),
                "{response:?}"
            );
            let restore = Request::RestoreExternal {
                software: Software::Bitcoin,
            };
            let response = call(&socket, &restore).await.unwrap();
            assert!(matches!(response, Response::External(_)), "{response:?}");
            assert_eq!(
                std::fs::read_to_string(bin.join("bitcoind")).unwrap(),
                "old bitcoind"
            );
            assert_eq!(
                std::fs::read_to_string(bin.join("bitcoin-cli")).unwrap(),
                "old cli"
            );
            let (response, _) = send(&socket, restore).await;
            assert_eq!(error_code(&response), "not_installed");

            // Two different binaries running: the helper does not guess.
            fake_process(&proc_dir, 300, &root.join("bitcoind"), &host, "0::/\n");
            std::fs::write(root.join("bitcoind"), "x").unwrap();
            let response = call(&socket, &info).await.unwrap();
            assert!(
                matches!(&response, Response::External(e) if e.problem.as_deref() == Some("ambiguous")),
                "{response:?}"
            );
        }

        #[tokio::test]
        async fn updates_mirian_from_a_signed_release_only() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let mirian = TestSigner::new("mirian");
            let stranger = TestSigner::new("stranger");
            let socket = start_install(root, &[&mirian], 1);
            for sub in ["bin", "units", "polkit"] {
                std::fs::create_dir_all(root.join(sub)).unwrap();
            }
            std::fs::write(root.join("bin/mirian"), "old").unwrap();
            std::fs::write(root.join("units/mirian.service"), "old").unwrap();

            let artifact = call(
                &socket,
                &Request::MirianArtifact {
                    version: "99.0.0".into(),
                },
            )
            .await
            .unwrap();
            assert!(
                matches!(&artifact, Response::Artifact { install, .. } if install == "archive"),
                "{artifact:?}"
            );

            // Signed by someone else: refused, nothing replaced.
            mirian_release(&root.join("downloads"), "99.0.0", &stranger);
            let upgrade = Request::UpgradeMirian {
                version: "99.0.0".into(),
            };
            let (response, _) = send(&socket, upgrade.clone()).await;
            assert_eq!(error_code(&response), "not_enough_signatures");
            assert_eq!(
                std::fs::read_to_string(root.join("bin/mirian")).unwrap(),
                "old"
            );

            // Not newer than the running version: refused before anything is read.
            let (response, _) = send(
                &socket,
                Request::UpgradeMirian {
                    version: "0.0.1".into(),
                },
            )
            .await;
            assert_eq!(error_code(&response), "not_newer");

            mirian_release(&root.join("downloads"), "99.0.0", &mirian);
            let (response, progress) = send(&socket, upgrade).await;
            assert_eq!(response, Response::Done, "{progress:?}");
            assert!(progress.iter().any(|p| p.stage == "verify"));
            let new = std::fs::read_to_string(root.join("bin/mirian")).unwrap();
            assert!(new.contains("99.0.0"), "{new}");
            assert!(root.join("bin/mirian-helper").is_file());
            assert_eq!(
                std::fs::read_to_string(root.join("units/mirian.service")).unwrap(),
                "[Unit]\n"
            );
            assert!(root.join("polkit/50-mirian.rules").is_file());
            let log = std::fs::read_to_string(root.join("systemctl.log")).unwrap();
            assert!(log.contains("daemon-reload"), "{log}");
            // Both services restart a moment after the answer: the panel first, in
            // a call of its own, because restarting the helper ends this process.
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let log = std::fs::read_to_string(root.join("systemctl.log")).unwrap();
            let lines: Vec<&str> = log.lines().collect();
            let panel = lines
                .iter()
                .position(|l| *l == "--no-block restart mirian.service");
            let helper = lines
                .iter()
                .position(|l| *l == "--no-block restart mirian-helper.service");
            assert!(
                panel.is_some() && helper.is_some() && panel < helper,
                "{log}"
            );
        }
    }

    fn script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Tailscale and Tor against stand-ins: `tailscale` keeps its serve state in a file,
    /// and "reloading Tor" writes the hostname of every service in the drop-in.
    #[tokio::test]
    #[allow(clippy::too_many_lines, reason = "one walk through both tools")]
    async fn switches_tailscale_serve_and_onion_services() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut config = config(root);
        let tor_etc = root.join("etc-tor");
        let tor_lib = root.join("lib-tor");
        std::fs::create_dir_all(&tor_etc).unwrap();
        std::fs::create_dir_all(&tor_lib).unwrap();
        std::fs::write(tor_etc.join("torrc"), "SocksPort 9050\n").unwrap();
        let serve = root.join("serve.json");
        script(
            &root.join("tailscale"),
            &format!(
                "case \"$1 $2\" in\n\
                 'status --json') echo '{{\"BackendState\":\"Running\",\"Self\":{{\"DNSName\":\"node.tail1.ts.net.\"}}}}' ;;\n\
                 'serve status') cat {serve} 2>/dev/null || echo '{{}}' ;;\n\
                 'serve --bg') echo \"{{\\\"Web\\\":{{\\\"x:443\\\":{{\\\"Proxy\\\":\\\"$4\\\"}}}}}}\" > {serve} ;;\n\
                 'serve --https=443') rm -f {serve} ;;\n\
                 *) exit 2 ;;\n\
                 esac\n",
                serve = serve.display()
            ),
        );
        script(
            &root.join("systemctl"),
            &format!(
                "echo \"$@\" >> {log}\n\
                 for d in $(sed -n 's/^HiddenServiceDir //p' {dropin} 2>/dev/null); do\n\
                 mkdir -p \"$d\" && echo \"$(basename \"$d\")abcdefghijklmnop.onion\" > \"$d/hostname\"\n\
                 done\n",
                log = root.join("systemctl.log").display(),
                dropin = tor_etc.join("torrc.d/mirian.conf").display()
            ),
        );
        config.install.commands.systemctl = root.join("systemctl");
        config.remote = crate::config::RemoteConfig {
            tailscale: root.join("tailscale"),
            tor_config_dir: tor_etc.clone(),
            tor_data_dir: tor_lib,
            tor_wait_secs: 5,
            ..crate::config::RemoteConfig::default()
        };
        let socket = start(config, vec![my_uid(root)]);

        let Response::Remote { tailscale, tor } =
            call(&socket, &Request::RemoteStatus).await.unwrap()
        else {
            panic!("expected the remote state");
        };
        assert!(tailscale.installed && tailscale.running && !tailscale.serving);
        assert_eq!(tailscale.name.as_deref(), Some("node.tail1.ts.net"));
        assert!(tor.installed && !tor.panel && !tor.electrs);

        let Response::Remote { tailscale, .. } =
            call(&socket, &Request::Tailscale { enable: true })
                .await
                .unwrap()
        else {
            panic!("expected the remote state");
        };
        assert!(tailscale.serving);
        assert!(
            std::fs::read_to_string(&serve)
                .unwrap()
                .contains("https+insecure://127.0.0.1:8443")
        );
        let Response::Remote { tailscale, .. } =
            call(&socket, &Request::Tailscale { enable: false })
                .await
                .unwrap()
        else {
            panic!("expected the remote state");
        };
        assert!(!tailscale.serving);

        let Response::Remote { tor, .. } = call(
            &socket,
            &Request::Tor {
                panel: true,
                electrs: true,
            },
        )
        .await
        .unwrap() else {
            panic!("expected the remote state");
        };
        assert!(tor.panel && tor.electrs);
        assert_eq!(
            tor.panel_onion.as_deref(),
            Some("mirian-panelabcdefghijklmnop.onion")
        );
        assert!(tor.electrs_onion.is_some());
        let torrc = std::fs::read_to_string(tor_etc.join("torrc")).unwrap();
        assert!(torrc.contains("%include"));

        let Response::Remote { tor, .. } = call(
            &socket,
            &Request::Tor {
                panel: false,
                electrs: false,
            },
        )
        .await
        .unwrap() else {
            panic!("expected the remote state");
        };
        assert!(!tor.panel && !tor.electrs && tor.panel_onion.is_none());
        assert!(!tor_etc.join("torrc.d/mirian.conf").exists());
        let log = std::fs::read_to_string(root.join("systemctl.log")).unwrap();
        assert_eq!(log, "reload-or-restart tor\nreload-or-restart tor\n");
    }

    #[tokio::test]
    async fn remote_access_without_the_tools_explains_what_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = config(dir.path());
        config.remote = crate::config::RemoteConfig {
            tailscale: dir.path().join("no-tailscale"),
            tor_config_dir: dir.path().join("no-tor"),
            ..crate::config::RemoteConfig::default()
        };
        let socket = start(config, vec![my_uid(dir.path())]);
        for request in [
            Request::Tailscale { enable: true },
            Request::Tor {
                panel: true,
                electrs: false,
            },
        ] {
            let response = call(&socket, &request).await.unwrap();
            assert!(
                matches!(&response, Response::Error { code, .. } if code == "not_installed"),
                "{response:?}"
            );
        }
    }
}
