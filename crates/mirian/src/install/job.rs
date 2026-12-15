//! The installation run: one at a time, step by step, observable over SSE.
//!
//! Bitcoin Core is started as soon as it is installed and configured, so the
//! first sync runs while electrs is still being built (which takes up to an
//! hour on small boards).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use mirian_helper::protocol::{Progress, Software, call_with_progress};
use mirian_helper::verify::Signer;
use mirian_helper::{ConfigFile, Request, Response};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::download::{self, Item, Sources};
use super::generate::{self, NodeConfig};
use crate::AppState;
use crate::node::{Connection, Network};

/// Rust release used to build electrs (electrs 0.12.1 needs 1.85 or newer).
pub const RUST_VERSION: &str = "1.99.1";
/// electrs release built from source.
pub const ELECTRS_VERSION: &str = "0.12.1";
/// About how many crates cargo compiles for electrs 0.12.1 on Linux.
const ELECTRS_CRATES: u64 = 125;

/// What the wizard asks for.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Plan {
    pub network: Network,
    pub base_dir: PathBuf,
    #[serde(default)]
    pub electrs: bool,
    #[serde(default)]
    pub prune_gb: Option<u32>,
    #[serde(default = "default_signatures")]
    pub min_signatures: u8,
}

fn default_signatures() -> u8 {
    3
}

/// Most signatures a user may require (guix.sigs has a few dozen builders,
/// a release usually gets 8 to 15).
pub const MAX_SIGNATURES: u8 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Pending,
    Running,
    Done,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Step {
    pub id: &'static str,
    pub state: StepState,
    pub done: u64,
    /// Zero when unknown.
    pub total: u64,
    pub detail: Option<String>,
}

impl Step {
    fn pending(id: &'static str) -> Self {
        Self {
            id,
            state: StepState::Pending,
            done: 0,
            total: 0,
            detail: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobError {
    pub step: &'static str,
    pub code: String,
    pub message: String,
}

/// An update of an installed program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdateTarget {
    pub software: Software,
    /// The version that ran before.
    pub from: Option<String>,
    pub to: String,
    /// Mirian did not install it: the helper replaces the binary the running
    /// program was started from and restarts its own service.
    #[serde(default)]
    pub external: bool,
}

/// Everything the wizard shows about the current or last run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobView {
    /// `install` or `update`.
    pub kind: &'static str,
    /// `idle`, `running`, `failed` or `done`.
    pub state: &'static str,
    pub plan: Option<Plan>,
    pub update: Option<UpdateTarget>,
    pub steps: Vec<Step>,
    pub bitcoin_version: Option<String>,
    pub electrs_version: String,
    pub rust_version: &'static str,
    pub signers: Vec<Signer>,
    pub error: Option<JobError>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

impl Default for JobView {
    fn default() -> Self {
        Self {
            kind: "install",
            state: "idle",
            plan: None,
            update: None,
            steps: Vec::new(),
            bitcoin_version: None,
            electrs_version: ELECTRS_VERSION.to_owned(),
            rust_version: RUST_VERSION,
            signers: Vec::new(),
            error: None,
            started_at: None,
            finished_at: None,
        }
    }
}

const BITCOIN_STEPS: [&str; 5] = [
    "download_bitcoin",
    "install_bitcoin",
    "prepare",
    "configure",
    "start_bitcoin",
];
const ELECTRS_STEPS: [&str; 4] = [
    "download_rust",
    "install_rust",
    "build_electrs",
    "start_electrs",
];
const BITCOIN_UPDATE_STEPS: [&str; 3] = ["download_bitcoin", "install_bitcoin", "restart_bitcoin"];
const EXTERNAL_BITCOIN_STEPS: [&str; 2] = ["download_bitcoin", "replace_bitcoin"];
const EXTERNAL_ELECTRS_STEPS: [&str; 3] = ["download_rust", "install_rust", "replace_electrs"];
const ELECTRS_UPDATE_STEPS: [&str; 4] = [
    "download_rust",
    "install_rust",
    "build_electrs",
    "restart_electrs",
];

/// How long the latest release versions are remembered.
const LATEST_TTL: Duration = Duration::from_hours(6);
/// A check that failed is retried sooner.
const LATEST_RETRY: Duration = Duration::from_mins(10);

/// The newest releases, as last checked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Latest {
    pub bitcoin: Option<String>,
    pub electrs: Option<String>,
    /// Unix seconds of the check; `None` before the first one.
    pub checked_at: Option<i64>,
}

/// Runs installations and publishes their progress.
#[derive(Debug, Clone)]
pub struct Installer {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    sources: Sources,
    downloads: PathBuf,
    client: reqwest::Client,
    view: watch::Sender<JobView>,
    /// Blockchain size, fetched at most once an hour.
    chain: tokio::sync::Mutex<Option<(std::time::Instant, super::requirements::ChainSize)>>,
    /// Latest releases, checked at most every few hours.
    latest: tokio::sync::Mutex<Option<(std::time::Instant, Latest)>>,
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("an installation is already running")]
    Busy,
    #[error("{0}")]
    Invalid(&'static str),
}

/// A failed step: which code to show and what happened.
struct Failure {
    code: String,
    message: String,
}

impl Failure {
    fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
        }
    }
}

impl Installer {
    #[must_use]
    pub fn new(sources: Sources, downloads: PathBuf) -> Self {
        Self {
            inner: Arc::new(Inner {
                sources,
                downloads,
                client: download::client(),
                view: watch::Sender::new(JobView::default()),
                chain: tokio::sync::Mutex::new(None),
                latest: tokio::sync::Mutex::new(None),
            }),
        }
    }

    #[must_use]
    pub fn sources(&self) -> &Sources {
        &self.inner.sources
    }

    /// Where downloads wait for the helper.
    #[must_use]
    pub fn downloads(&self) -> &std::path::Path {
        &self.inner.downloads
    }

    #[must_use]
    pub fn client(&self) -> &reqwest::Client {
        &self.inner.client
    }

    /// The current blockchain size (cached for an hour).
    pub async fn chain_size(&self) -> super::requirements::ChainSize {
        let mut cached = self.inner.chain.lock().await;
        if let Some((at, size)) = *cached
            && at.elapsed() < Duration::from_secs(3600)
        {
            return size;
        }
        let size = download::chain_size(&self.inner.client, &self.inner.sources).await;
        *cached = Some((std::time::Instant::now(), size));
        size
    }

    /// The newest Bitcoin Core and electrs releases (cached for hours;
    /// `refresh` checks again now).
    pub async fn latest(&self, refresh: bool) -> Latest {
        let mut cached = self.inner.latest.lock().await;
        if let Some((at, latest)) = &*cached
            && !refresh
            && at.elapsed()
                < if latest.bitcoin.is_some() && latest.electrs.is_some() {
                    LATEST_TTL
                } else {
                    LATEST_RETRY
                }
        {
            return latest.clone();
        }
        let client = &self.inner.client;
        let sources = &self.inner.sources;
        let (bitcoin, electrs) = tokio::join!(
            download::latest_bitcoin(client, sources),
            download::latest_electrs(client, sources)
        );
        let latest = Latest {
            bitcoin: bitcoin.ok(),
            electrs: electrs.ok(),
            checked_at: Some(crate::db::now()),
        };
        *cached = Some((std::time::Instant::now(), latest.clone()));
        latest
    }

    #[must_use]
    pub fn view(&self) -> JobView {
        self.inner.view.borrow().clone()
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<JobView> {
        self.inner.view.subscribe()
    }

    /// Starts an installation in the background.
    ///
    /// # Errors
    /// Fails when one is already running or the plan is inconsistent.
    pub fn start(&self, state: AppState, plan: Plan, actor: String) -> Result<(), StartError> {
        if plan.electrs && plan.prune_gb.is_some() {
            return Err(StartError::Invalid(
                "electrs needs a node that is not pruned",
            ));
        }
        if !(1..=MAX_SIGNATURES).contains(&plan.min_signatures) {
            return Err(StartError::Invalid(
                "the number of signatures is out of range",
            ));
        }
        let mut started = false;
        self.inner.view.send_if_modified(|view| {
            if view.state == "running" {
                return false;
            }
            let skipped = |id| Step {
                id,
                state: if plan.electrs {
                    StepState::Pending
                } else {
                    StepState::Skipped
                },
                done: 0,
                total: 0,
                detail: None,
            };
            *view = JobView {
                state: "running",
                plan: Some(plan.clone()),
                steps: BITCOIN_STEPS
                    .iter()
                    .map(|id| Step {
                        id,
                        state: StepState::Pending,
                        done: 0,
                        total: 0,
                        detail: None,
                    })
                    .chain(ELECTRS_STEPS.iter().map(|id| skipped(id)))
                    .collect(),
                started_at: Some(crate::db::now()),
                ..JobView::default()
            };
            started = true;
            true
        });
        if !started {
            return Err(StartError::Busy);
        }
        let installer = self.clone();
        tokio::spawn(async move { installer.run(state, plan, actor).await });
        Ok(())
    }

    /// Starts updating `software` to `version` in the background: download,
    /// verify and install it next to the current one, then restart.
    ///
    /// # Errors
    /// Fails when a job is already running or the request is invalid.
    pub fn start_update(
        &self,
        state: AppState,
        target: UpdateTarget,
        min_signatures: u8,
        actor: String,
    ) -> Result<(), StartError> {
        if !download::is_release(&target.to) {
            return Err(StartError::Invalid("not a release version"));
        }
        if !(1..=MAX_SIGNATURES).contains(&min_signatures) {
            return Err(StartError::Invalid(
                "the number of signatures is out of range",
            ));
        }
        let steps: &[&'static str] = match (target.software, target.external) {
            (Software::Bitcoin, false) => &BITCOIN_UPDATE_STEPS,
            (Software::Electrs, false) => &ELECTRS_UPDATE_STEPS,
            (Software::Bitcoin, true) => &EXTERNAL_BITCOIN_STEPS,
            (Software::Electrs, true) => &EXTERNAL_ELECTRS_STEPS,
        };
        let mut started = false;
        self.inner.view.send_if_modified(|view| {
            if view.state == "running" {
                return false;
            }
            *view = JobView {
                kind: "update",
                state: "running",
                update: Some(target.clone()),
                steps: steps.iter().map(|id| Step::pending(id)).collect(),
                bitcoin_version: (target.software == Software::Bitcoin).then(|| target.to.clone()),
                electrs_version: if target.software == Software::Electrs {
                    target.to.clone()
                } else {
                    ELECTRS_VERSION.to_owned()
                },
                started_at: Some(crate::db::now()),
                ..JobView::default()
            };
            started = true;
            true
        });
        if !started {
            return Err(StartError::Busy);
        }
        let installer = self.clone();
        let steps = steps.to_vec();
        tokio::spawn(async move {
            let detail = format!(
                "{} {} → {}",
                target.software.name(),
                target.from.as_deref().unwrap_or("?"),
                target.to
            );
            let mut work = Work::Update {
                target,
                min_signatures,
            };
            installer
                .execute(&state, &actor, &detail, &steps, &mut work)
                .await;
        });
        Ok(())
    }

    async fn update_step(
        &self,
        id: &'static str,
        state: &AppState,
        target: &UpdateTarget,
        min_signatures: u8,
    ) -> Result<(), Failure> {
        let socket = &state.tools.helper_socket;
        match id {
            "download_bitcoin" => {
                let items = download::bitcoin_items(&self.inner.sources, &target.to)
                    .map_err(|e| Failure::new("unsupported_architecture", e))?;
                self.download(id, &items).await
            }
            "install_bitcoin" => {
                let request = Request::InstallBitcoin {
                    version: target.to.clone(),
                    min_signatures,
                };
                match self.helper(socket, &request, id).await? {
                    Response::Installed { signers, .. } => {
                        self.update(|v| v.signers = signers);
                        Ok(())
                    }
                    other => Err(unexpected(&other)),
                }
            }
            "download_rust" | "install_rust" => self.rust_step(id, socket).await,
            "replace_bitcoin" | "replace_electrs" => {
                let request = Request::UpdateExternal {
                    software: target.software,
                    version: target.to.clone(),
                    min_signatures,
                    toolchain: (target.software == Software::Electrs)
                        .then(|| RUST_VERSION.to_owned()),
                    from: target.from.clone(),
                };
                match self.helper(socket, &request, id).await? {
                    Response::External(external) => {
                        self.update(|v| v.signers = external.signers);
                        state.monitor.reload();
                        Ok(())
                    }
                    other => Err(unexpected(&other)),
                }
            }
            "build_electrs" => {
                let request = Request::BuildElectrs {
                    version: target.to.clone(),
                    toolchain: RUST_VERSION.to_owned(),
                };
                self.helper(socket, &request, id).await.map(drop)
            }
            "restart_bitcoin" | "restart_electrs" => {
                let service = if id == "restart_bitcoin" {
                    crate::control::Service::Bitcoind
                } else {
                    crate::control::Service::Electrs
                };
                crate::control::services::act(
                    &state.tools,
                    service,
                    crate::control::services::Action::Restart,
                )
                .await
                .map_err(|e| Failure::new(e.code(), e.to_string()))?;
                state.monitor.reload();
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Downloads or installs the Rust toolchain that builds electrs.
    async fn rust_step(&self, id: &'static str, socket: &Path) -> Result<(), Failure> {
        if id == "download_rust" {
            let items = download::rust_items(&self.inner.sources, RUST_VERSION)
                .map_err(|e| Failure::new("unsupported_architecture", e))?;
            self.download(id, &items).await
        } else {
            let request = Request::InstallToolchain {
                version: RUST_VERSION.to_owned(),
            };
            self.helper(socket, &request, id).await.map(drop)
        }
    }

    fn update(&self, f: impl FnOnce(&mut JobView)) {
        self.inner.view.send_modify(f);
    }

    fn step(&self, id: &'static str, f: impl FnOnce(&mut Step)) {
        self.update(|view| {
            if let Some(step) = view.steps.iter_mut().find(|s| s.id == id) {
                f(step);
            }
        });
    }

    /// Reports helper progress on a step.
    fn progress(&self, id: &'static str) -> impl FnMut(Progress) + '_ {
        move |p: Progress| {
            self.step(id, |step| {
                step.done = p.done;
                step.total =
                    if matches!(id, "build_electrs" | "replace_electrs") && p.stage == "compile" {
                        ELECTRS_CRATES.max(p.done + 1)
                    } else {
                        p.total
                    };
                step.detail = Some(p.detail.unwrap_or(p.stage));
            });
        }
    }

    async fn run(self, state: AppState, plan: Plan, actor: String) {
        let detail = format!(
            "{} in {}{}",
            plan.network.conf_name(),
            plan.base_dir.display(),
            if plan.electrs { " with electrs" } else { "" }
        );
        let mut steps: Vec<&'static str> = BITCOIN_STEPS.to_vec();
        if plan.electrs {
            steps.extend(ELECTRS_STEPS);
        }
        let mut work = Work::Install {
            plan,
            node: NodeState::default(),
        };
        self.execute(&state, &actor, &detail, &steps, &mut work)
            .await;
    }

    /// Runs `steps` in order, recording the job in the view and the audit log
    /// (`install.started`, `update.completed`, ...).
    async fn execute(
        &self,
        state: &AppState,
        actor: &str,
        detail: &str,
        steps: &[&'static str],
        work: &mut Work,
    ) {
        let action = work.action();
        audit(state, actor, &format!("{action}.started"), detail).await;
        for &id in steps {
            self.step(id, |s| s.state = StepState::Running);
            let result = match work {
                Work::Install { plan, node } => self.run_step(id, state, plan, node).await,
                Work::Update {
                    target,
                    min_signatures,
                } => self.update_step(id, state, target, *min_signatures).await,
            };
            match result {
                Ok(()) => self.step(id, |s| {
                    s.state = StepState::Done;
                    if s.total > 0 {
                        s.done = s.total;
                    }
                }),
                Err(failure) => {
                    tracing::warn!(step = id, code = %failure.code, error = %failure.message, "{action} failed");
                    let failed = format!("{detail}: {id}: {}", failure.code);
                    audit(state, actor, &format!("{action}.failed"), &failed).await;
                    self.update(|view| {
                        if let Some(step) = view.steps.iter_mut().find(|s| s.id == id) {
                            step.state = StepState::Failed;
                        }
                        view.state = "failed";
                        view.error = Some(JobError {
                            step: id,
                            code: failure.code,
                            message: failure.message,
                        });
                        view.finished_at = Some(crate::db::now());
                    });
                    return;
                }
            }
        }
        audit(state, actor, &format!("{action}.completed"), detail).await;
        self.update(|view| {
            view.state = "done";
            view.finished_at = Some(crate::db::now());
        });
    }

    async fn run_step(
        &self,
        id: &'static str,
        state: &AppState,
        plan: &Plan,
        node: &mut NodeState,
    ) -> Result<(), Failure> {
        let socket = &state.tools.helper_socket;
        match id {
            "download_bitcoin" => {
                let version = download::latest_bitcoin(&self.inner.client, &self.inner.sources)
                    .await
                    .map_err(|e| Failure::new("download_failed", e.to_string()))?;
                self.update(|v| v.bitcoin_version = Some(version.clone()));
                let items = download::bitcoin_items(&self.inner.sources, &version)
                    .map_err(|e| Failure::new("unsupported_architecture", e))?;
                self.download(id, &items).await?;
                node.bitcoin_version = Some(version);
            }
            "install_bitcoin" => {
                let version = node.bitcoin_version.clone().unwrap_or_default();
                let request = Request::InstallBitcoin {
                    version,
                    min_signatures: plan.min_signatures,
                };
                match self.helper(socket, &request, id).await? {
                    Response::Installed { signers, .. } => self.update(|v| v.signers = signers),
                    other => return Err(unexpected(&other)),
                }
            }
            "prepare" => {
                let request = Request::PrepareNode {
                    base_dir: plan.base_dir.clone(),
                    electrs: plan.electrs,
                };
                match self.helper(socket, &request, id).await? {
                    Response::Prepared {
                        bitcoin_dir,
                        electrs_dir,
                        cookie_file,
                    } => {
                        node.bitcoin_dir = Some(bitcoin_dir);
                        node.electrs_dir = electrs_dir;
                        node.cookie_file = Some(cookie_file);
                    }
                    other => return Err(unexpected(&other)),
                }
            }
            "configure" => self.configure(state, plan, node).await?,
            "start_bitcoin" => {
                self.helper(socket, &Request::EnableServices { electrs: false }, id)
                    .await?;
                save_connection(state, plan, node, false).await?;
            }
            "download_rust" | "install_rust" => self.rust_step(id, socket).await?,
            "build_electrs" => {
                let request = Request::BuildElectrs {
                    version: ELECTRS_VERSION.to_owned(),
                    toolchain: RUST_VERSION.to_owned(),
                };
                self.helper(socket, &request, id).await?;
            }
            "start_electrs" => {
                self.helper(socket, &Request::EnableServices { electrs: true }, id)
                    .await?;
                save_connection(state, plan, node, true).await?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Downloads `items`, skipping files that are already complete.
    async fn download(&self, id: &'static str, items: &[Item]) -> Result<(), Failure> {
        let client = &self.inner.client;
        let total = download::total_size(client, items).await.unwrap_or(0);
        self.step(id, |s| s.total = total);
        let mut finished = 0u64;
        for item in items {
            let dest = self.inner.downloads.join(&item.path);
            self.step(id, |s| {
                s.detail = item
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned());
            });
            let received = download::fetch(client, &item.url, &dest, |bytes| {
                self.step(id, |s| s.done = finished + bytes);
            })
            .await
            .map_err(|e| Failure::new("download_failed", e.to_string()))?;
            finished += received;
        }
        Ok(())
    }

    async fn helper(
        &self,
        socket: &Path,
        request: &Request,
        id: &'static str,
    ) -> Result<Response, Failure> {
        // A long build may stay quiet while RocksDB compiles; allow an hour.
        let answer = call_with_progress(
            socket,
            request,
            Duration::from_secs(3600),
            self.progress(id),
        )
        .await
        .map_err(|e| Failure::new("helper_unavailable", e.to_string()))?;
        match answer {
            Response::Error { code, message } => Err(Failure { code, message }),
            other => Ok(other),
        }
    }

    /// Writes `bitcoin.conf` and the electrs configuration through the helper.
    async fn configure(
        &self,
        state: &AppState,
        plan: &Plan,
        node: &mut NodeState,
    ) -> Result<(), Failure> {
        let socket = &state.tools.helper_socket;
        let (Some(bitcoin_dir), Some(cookie_file)) = (&node.bitcoin_dir, &node.cookie_file) else {
            return Err(Failure::new("internal", "the node directories are missing"));
        };
        let memory = sysinfo_memory();
        let date = today();
        let config = NodeConfig {
            network: plan.network,
            memory_bytes: memory,
            prune_gb: plan.prune_gb,
            cookie_file,
            bitcoin_dir,
            electrs_dir: node.electrs_dir.as_deref(),
            date: &date,
        };
        let mut files = vec![(ConfigFile::Bitcoin, generate::bitcoin_conf(&config))];
        if let Some(db_dir) = &node.electrs_dir {
            files.push((ConfigFile::Electrs, generate::electrs_conf(&config, db_dir)));
        }
        for (file, content) in files {
            let request = Request::WriteConfig {
                file,
                content,
                path: None,
            };
            match self.helper(socket, &request, "configure").await? {
                Response::Written { path } => match file {
                    ConfigFile::Bitcoin => node.bitcoin_conf = Some(path),
                    ConfigFile::Electrs => node.electrs_conf = Some(path),
                },
                other => return Err(unexpected(&other)),
            }
        }
        Ok(())
    }
}

/// What a job does, with what its steps share.
enum Work {
    Install {
        plan: Plan,
        node: NodeState,
    },
    Update {
        target: UpdateTarget,
        min_signatures: u8,
    },
}

impl Work {
    fn action(&self) -> &'static str {
        match self {
            Self::Install { .. } => "install",
            Self::Update { .. } => "update",
        }
    }
}

async fn audit(state: &AppState, actor: &str, action: &str, detail: &str) {
    crate::audit::record(&state.db, Some(actor), action, Some(detail), None).await;
}

/// What earlier steps produced.
#[derive(Debug, Default)]
struct NodeState {
    bitcoin_version: Option<String>,
    bitcoin_dir: Option<PathBuf>,
    electrs_dir: Option<PathBuf>,
    cookie_file: Option<PathBuf>,
    bitcoin_conf: Option<PathBuf>,
    electrs_conf: Option<PathBuf>,
}

fn unexpected(response: &Response) -> Failure {
    Failure::new(
        "helper_unexpected",
        format!("unexpected answer from the helper: {response:?}"),
    )
}

/// Points the panel at the new node.
async fn save_connection(
    state: &AppState,
    plan: &Plan,
    node: &NodeState,
    with_electrs: bool,
) -> Result<(), Failure> {
    let localhost = |port| Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
    let connection = Connection {
        network: plan.network,
        bitcoin_datadir: node.bitcoin_dir.clone().unwrap_or_default(),
        rpc_port: None,
        cookie_file: node.cookie_file.clone(),
        electrs_addr: if with_electrs {
            localhost(plan.network.default_electrum_port())
        } else {
            None
        },
        electrs_monitoring_addr: if with_electrs {
            localhost(plan.network.default_monitoring_port())
        } else {
            None
        },
        bitcoin_conf: node.bitcoin_conf.clone(),
        electrs_conf: if with_electrs {
            node.electrs_conf.clone()
        } else {
            None
        },
    };
    connection
        .save(&state.db)
        .await
        .map_err(|e| Failure::new("internal", e.to_string()))?;
    state.monitor.reload();
    Ok(())
}

fn sysinfo_memory() -> u64 {
    let mut probe = crate::system::SystemProbe::new();
    probe.sample(Path::new("/")).memory_total
}

fn today() -> String {
    let now = time::OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}",
        now.year(),
        u8::from(now.month()),
        now.day()
    )
}
