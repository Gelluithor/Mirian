//! Background collector: polls Bitcoin Core, electrs and the host, publishes snapshots for
//! the live view and records history.

use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use sqlx::SqlitePool;
use tokio::sync::{Notify, watch};

use crate::control::Tools;
use crate::history;
use crate::node::conf::BitcoinConf;
use crate::node::detect::{chain_matches, loopback_for};
use crate::node::prometheus::{self, ElectrsMetrics};
use crate::node::rpc::{self, RpcClient};
use crate::node::{Connection, Network, electrum};
use crate::system::{self, SystemProbe, SystemStatus};

/// How often the node is polled.
const POLL: Duration = Duration::from_secs(5);
/// How often `bitcoin.conf` is read again.
const CONF_REFRESH: Duration = Duration::from_secs(60);
/// How often fee estimates are refreshed (they change per block).
const FEE_REFRESH: Duration = Duration::from_secs(60);
/// How often history is written.
const RECORD_EVERY: Duration = Duration::from_secs(60);
/// Window for the sync speed estimate.
const ETA_WINDOW: Duration = Duration::from_mins(30);

/// Everything the overview shows, at one moment.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Snapshot {
    /// Unix seconds.
    pub at: i64,
    /// Whether a node connection is configured.
    pub configured: bool,
    pub network: Option<Network>,
    pub bitcoin: Option<BitcoinSnapshot>,
    pub electrs: Option<ElectrsSnapshot>,
    pub system: SystemStatus,
}

/// Bitcoin Core state. `state` is `ok`, `starting`, `unreachable`, `unauthorized`,
/// `cookie_unreadable`, `wrong_network` or `error`; details are filled only when `ok`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct BitcoinSnapshot {
    pub state: &'static str,
    pub message: Option<String>,
    pub version: Option<String>,
    pub subversion: Option<String>,
    pub chain: Option<String>,
    pub blocks: Option<u64>,
    pub headers: Option<u64>,
    /// 0.0–1.0.
    pub progress: Option<f64>,
    pub initial_block_download: Option<bool>,
    /// Estimated seconds until synced (only while syncing).
    pub eta_seconds: Option<u64>,
    /// Timestamp of the best block.
    pub last_block_time: Option<i64>,
    pub size_on_disk: Option<u64>,
    pub pruned: Option<bool>,
    pub uptime_seconds: Option<u64>,
    pub warnings: Vec<String>,
    pub peers: Option<PeerSummary>,
    pub mempool: Option<MempoolSummary>,
    /// Configuration problems: `conf_unreadable`, `rest_disabled`, `pruned_with_electrs`,
    /// `rpcpassword_set`, `rpc_not_loopback`.
    pub config_warnings: Vec<&'static str>,
    /// With `cookie_unreadable`: a command that gives the panel access.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_fix: Option<String>,
}

/// Peer counts.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PeerSummary {
    pub total: u32,
    pub inbound: u32,
    pub outbound: u32,
    /// Count per network: `ipv4`, `ipv6`, `onion`, `i2p`, `cjdns`, `not_publicly_routable`.
    pub by_network: BTreeMap<String, u32>,
}

/// Mempool and fee estimates. Fee rates are in sat/vB.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct MempoolSummary {
    pub transactions: u64,
    pub bytes: u64,
    pub usage: u64,
    pub max: u64,
    pub min_fee: f64,
    /// Estimate for confirmation within 1, 6 and 144 blocks.
    pub fee_fast: Option<f64>,
    pub fee_medium: Option<f64>,
    pub fee_slow: Option<f64>,
}

/// electrs state; `state` as for Bitcoin Core plus `timeout`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ElectrsSnapshot {
    pub state: &'static str,
    pub message: Option<String>,
    pub address: Option<SocketAddr>,
    pub version: Option<String>,
    /// Height electrs has indexed and serves.
    pub height: Option<u64>,
    /// Blocks behind Bitcoin Core.
    pub lag: Option<u64>,
    /// Connected Electrum clients (Linux only).
    pub clients: Option<u32>,
    pub metrics: Option<ElectrsMetrics>,
}

/// Handle shared with the HTTP layer.
#[derive(Debug, Clone)]
pub struct Monitor {
    snapshot: watch::Receiver<Arc<Snapshot>>,
    reload: Arc<Notify>,
}

impl Monitor {
    /// Starts the collector task.
    pub fn spawn(db: SqlitePool, data_dir: PathBuf, tools: Tools) -> Self {
        let (tx, rx) = watch::channel(Arc::new(Snapshot::default()));
        let reload = Arc::new(Notify::new());
        tokio::spawn(run(db, data_dir, tools, tx, Arc::clone(&reload)));
        Self {
            snapshot: rx,
            reload,
        }
    }

    /// The latest snapshot.
    pub fn current(&self) -> Arc<Snapshot> {
        Arc::clone(&self.snapshot.borrow())
    }

    /// A receiver that wakes on every new snapshot.
    pub fn subscribe(&self) -> watch::Receiver<Arc<Snapshot>> {
        self.snapshot.clone()
    }

    /// Makes the collector reload the connection settings and poll right away.
    pub fn reload(&self) {
        self.reload.notify_one();
    }
}

/// Clients for one saved connection.
#[derive(Debug)]
struct Target {
    connection: Connection,
    rpc: RpcClient,
    http: reqwest::Client,
    /// `bitcoin.conf`; `None` when neither the panel nor the helper can read it.
    conf: Option<BitcoinConf>,
    conf_read_at: Option<Instant>,
}

impl Target {
    fn new(connection: Connection) -> anyhow::Result<Self> {
        let rpc = RpcClient::new(connection.rpc_addr(), connection.cookie_path())?;
        let http = reqwest::Client::builder().no_proxy().build()?;
        Ok(Self {
            connection,
            rpc,
            http,
            conf: Some(BitcoinConf::default()),
            conf_read_at: None,
        })
    }
}

#[derive(Debug, Default)]
struct State {
    sync: SyncTracker,
    fees: Option<(Instant, [Option<f64>; 3])>,
    last_record: Option<Instant>,
    last_prune: Option<Instant>,
    disk_full_in: Option<(Instant, Option<u64>)>,
}

async fn run(
    db: SqlitePool,
    data_dir: PathBuf,
    tools: Tools,
    tx: watch::Sender<Arc<Snapshot>>,
    reload: Arc<Notify>,
) {
    let mut probe = SystemProbe::new();
    let mut state = State::default();
    let mut target: Option<Target> = None;
    let mut need_reload = true;
    loop {
        if need_reload {
            target = match Connection::load(&db).await {
                Ok(Some(conn)) => match Target::new(conn) {
                    Ok(t) => Some(t),
                    Err(err) => {
                        tracing::warn!(error = %err, "cannot prepare node clients");
                        None
                    }
                },
                Ok(None) => None,
                Err(err) => {
                    tracing::warn!(error = %err, "cannot load node connection");
                    None
                }
            };
            state = State::default();
            need_reload = false;
        }
        // bitcoin.conf changes rarely, and the editor reloads the monitor after saving.
        if let Some(t) = target.as_mut()
            && t.conf_read_at.is_none_or(|at| at.elapsed() >= CONF_REFRESH)
        {
            t.conf = crate::control::config::load_bitcoin_conf(&tools, &t.connection).await;
            t.conf_read_at = Some(Instant::now());
        }

        let snapshot = collect(target.as_ref(), &mut probe, &mut state, &db, &data_dir).await;
        record_if_due(&db, &snapshot, &mut state).await;
        tx.send_replace(Arc::new(snapshot));

        tokio::select! {
            () = tokio::time::sleep(POLL) => {}
            () = reload.notified() => need_reload = true,
        }
        if tx.is_closed() {
            break;
        }
    }
}

async fn collect(
    target: Option<&Target>,
    probe: &mut SystemProbe,
    state: &mut State,
    db: &SqlitePool,
    data_dir: &std::path::Path,
) -> Snapshot {
    let now = crate::db::now();
    let watch_path = target.map_or_else(
        || data_dir.to_path_buf(),
        |t| t.connection.bitcoin_datadir.clone(),
    );
    let mut system = probe.sample(&watch_path);
    if let Some(disk) = system.disk.as_mut() {
        disk.full_in_seconds = disk_full_in(state, db, disk.available, now).await;
    }

    let Some(target) = target else {
        return Snapshot {
            at: now,
            system,
            ..Snapshot::default()
        };
    };
    let bitcoin = collect_bitcoin(target, state).await;
    let electrs = match target.connection.electrs_addr {
        Some(addr) => Some(collect_electrs(target, addr, bitcoin.blocks).await),
        None => None,
    };
    Snapshot {
        at: now,
        configured: true,
        network: Some(target.connection.network),
        bitcoin: Some(bitcoin),
        electrs,
        system,
    }
}

async fn collect_bitcoin(target: &Target, state: &mut State) -> BitcoinSnapshot {
    let rpc = &target.rpc;
    let network = target.connection.network;
    let info = match rpc.blockchain_info().await {
        Ok(info) => info,
        Err(err) => {
            state.sync = SyncTracker::default();
            let state = err.code();
            let access_fix = (state == "cookie_unreadable")
                .then(|| {
                    let groups = std::fs::read_to_string("/etc/group").unwrap_or_default();
                    target.connection.cookie_access_fix(&panel_user(), &groups)
                })
                .flatten();
            return BitcoinSnapshot {
                state,
                message: Some(err.to_string()),
                config_warnings: config_warnings(target, None),
                access_fix,
                ..BitcoinSnapshot::default()
            };
        }
    };
    if !chain_matches(&info.chain, network) {
        return BitcoinSnapshot {
            state: "wrong_network",
            message: Some(format!(
                "Bitcoin Core runs on {}, the panel expects {}",
                info.chain,
                network.conf_name()
            )),
            chain: Some(info.chain),
            ..BitcoinSnapshot::default()
        };
    }

    let (net, mempool, peers, uptime) = tokio::join!(
        rpc.network_info(),
        rpc.mempool_info(),
        rpc.peer_info(),
        rpc.uptime()
    );
    let fees = fees(rpc, state).await;

    let syncing = info.initialblockdownload || info.headers > info.blocks;
    state.sync.push(Instant::now(), info.verificationprogress);
    let eta = if syncing { state.sync.eta() } else { None };

    let mut warnings = rpc::warnings(&info.warnings);
    if let Ok(net) = &net {
        for w in rpc::warnings(&net.warnings) {
            if !warnings.contains(&w) {
                warnings.push(w);
            }
        }
    }
    BitcoinSnapshot {
        state: "ok",
        message: None,
        version: net.as_ref().ok().map(|n| rpc::version_string(n.version)),
        subversion: net.as_ref().ok().map(|n| n.subversion.clone()),
        chain: Some(info.chain.clone()),
        blocks: Some(info.blocks),
        headers: Some(info.headers),
        progress: Some(info.verificationprogress.clamp(0.0, 1.0)),
        initial_block_download: Some(info.initialblockdownload),
        eta_seconds: eta,
        last_block_time: info.time.or(Some(info.mediantime)),
        size_on_disk: Some(info.size_on_disk),
        pruned: Some(info.pruned),
        uptime_seconds: uptime.ok(),
        warnings,
        peers: peers.ok().map(|list| summarize_peers(&list)),
        mempool: mempool.ok().map(|m| MempoolSummary {
            transactions: m.size,
            bytes: m.bytes,
            usage: m.usage,
            max: m.maxmempool,
            min_fee: btc_kvb_to_sat_vb(m.mempoolminfee),
            fee_fast: fees[0],
            fee_medium: fees[1],
            fee_slow: fees[2],
        }),
        config_warnings: config_warnings(target, Some(info.pruned)),
        access_fix: None,
    }
}

async fn fees(rpc: &RpcClient, state: &mut State) -> [Option<f64>; 3] {
    if let Some((at, fees)) = state.fees
        && at.elapsed() < FEE_REFRESH
    {
        return fees;
    }
    let (fast, medium, slow) = tokio::join!(
        rpc.estimate_smart_fee(1),
        rpc.estimate_smart_fee(6),
        rpc.estimate_smart_fee(144)
    );
    let rate = |r: Result<rpc::SmartFee, rpc::RpcError>| {
        r.ok().and_then(|f| f.feerate).map(btc_kvb_to_sat_vb)
    };
    let fees = [rate(fast), rate(medium), rate(slow)];
    state.fees = Some((Instant::now(), fees));
    fees
}

/// BTC per 1000 vbytes → satoshi per vbyte.
fn btc_kvb_to_sat_vb(rate: f64) -> f64 {
    (rate * 100_000.0 * 1000.0).round() / 1000.0
}

fn summarize_peers(list: &[rpc::PeerInfo]) -> PeerSummary {
    let mut summary = PeerSummary::default();
    for peer in list {
        summary.total += 1;
        if peer.inbound {
            summary.inbound += 1;
        } else {
            summary.outbound += 1;
        }
        let net = if peer.network.is_empty() {
            "unknown"
        } else {
            &peer.network
        };
        *summary.by_network.entry(net.to_owned()).or_default() += 1;
    }
    summary
}

/// The account the panel runs as (systemd sets `USER` for `User=`).
fn panel_user() -> String {
    std::env::var("USER")
        .ok()
        .filter(|u| {
            !u.is_empty()
                && u.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        })
        .unwrap_or_else(|| "mirian".to_owned())
}

fn config_warnings(target: &Target, pruned: Option<bool>) -> Vec<&'static str> {
    let Some(conf) = &target.conf else {
        // Guessing from an unreadable file would only produce wrong warnings.
        return vec!["conf_unreadable"];
    };
    let network = target.connection.network;
    let mut out = Vec::new();
    let with_electrs = target.connection.electrs_addr.is_some();
    if with_electrs && conf.flag(network, "rest") != Some(true) {
        out.push("rest_disabled");
    }
    let conf_pruned = conf
        .get(network, "prune")
        .is_some_and(|v| v.trim().parse::<u64>().map_or(true, |n| n > 0));
    if with_electrs && (pruned == Some(true) || conf_pruned) {
        out.push("pruned_with_electrs");
    }
    if conf.has_rpcpassword() {
        out.push("rpcpassword_set");
    }
    let exposed = conf
        .get(network, "rpcbind")
        .is_some_and(|bind| !is_loopback_host(bind_host(bind)));
    let allowed = conf
        .get(network, "rpcallowip")
        .is_some_and(|ip| !is_loopback_host(ip.split('/').next().unwrap_or(ip)));
    if exposed || allowed {
        out.push("rpc_not_loopback");
    }
    out
}

/// Host part of `rpcbind` (`host`, `host:port`, `[v6]:port` or a bare IPv6 address).
fn bind_host(bind: &str) -> &str {
    if let Some(rest) = bind.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest);
    }
    match bind.split_once(':') {
        Some((host, port)) if !port.contains(':') => host,
        _ => bind,
    }
}

fn is_loopback_host(host: &str) -> bool {
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

async fn collect_electrs(
    target: &Target,
    addr: SocketAddr,
    node_blocks: Option<u64>,
) -> ElectrsSnapshot {
    let query_addr = loopback_for(addr);
    let metrics = match target.connection.electrs_monitoring_addr {
        Some(m) => prometheus::fetch(&target.http, loopback_for(m)).await.ok(),
        None => None,
    };
    // electrs 0.12 crashes when a client asks for the tip before its first sync.
    if metrics.as_ref().is_some_and(|m| !m.serving) {
        return ElectrsSnapshot {
            state: "starting",
            address: Some(addr),
            metrics,
            ..ElectrsSnapshot::default()
        };
    }
    match electrum::query(query_addr).await {
        Ok(status) => ElectrsSnapshot {
            state: "ok",
            message: None,
            address: Some(addr),
            version: Some(status.server_version),
            height: Some(status.height),
            lag: node_blocks.map(|b| b.saturating_sub(status.height)),
            clients: system::established_connections(addr.port()),
            metrics,
        },
        Err(err) => {
            // electrs up to 0.11 exported its index height while still indexing.
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "heights"
            )]
            let height = metrics
                .as_ref()
                .and_then(|m| m.index_height)
                .map(|h| h as u64);
            ElectrsSnapshot {
                state: err.code(),
                message: Some(err.to_string()),
                address: Some(addr),
                height,
                lag: height.zip(node_blocks).map(|(h, b)| b.saturating_sub(h)),
                metrics,
                ..ElectrsSnapshot::default()
            }
        }
    }
}

async fn disk_full_in(state: &mut State, db: &SqlitePool, available: u64, now: i64) -> Option<u64> {
    if let Some((at, value)) = state.disk_full_in
        && at.elapsed() < Duration::from_secs(600)
    {
        return value;
    }
    let value = history::disk_full_in(db, available, now)
        .await
        .unwrap_or_else(|err| {
            tracing::warn!(error = %err, "cannot estimate disk growth");
            None
        });
    state.disk_full_in = Some((Instant::now(), value));
    value
}

async fn record_if_due(db: &SqlitePool, snapshot: &Snapshot, state: &mut State) {
    if state
        .last_record
        .is_some_and(|t| t.elapsed() < RECORD_EVERY)
    {
        return;
    }
    state.last_record = Some(Instant::now());
    let samples = samples(snapshot);
    if let Err(err) = history::record(db, snapshot.at, &samples).await {
        tracing::warn!(error = %err, "cannot record metric history");
    }
    if state
        .last_prune
        .is_none_or(|t| t.elapsed() > Duration::from_secs(3600))
    {
        state.last_prune = Some(Instant::now());
        if let Err(err) = history::prune(db, snapshot.at).await {
            tracing::warn!(error = %err, "cannot prune metric history");
        }
    }
}

/// History samples from a snapshot.
#[allow(clippy::cast_precision_loss, reason = "chart values")]
pub fn samples(s: &Snapshot) -> Vec<(&'static str, f64)> {
    let mut out = vec![
        ("cpu", f64::from(s.system.cpu_percent)),
        ("memory_used", s.system.memory_used as f64),
    ];
    if let Some(disk) = &s.system.disk {
        out.push((
            "disk_used",
            disk.total.saturating_sub(disk.available) as f64,
        ));
    }
    if let Some(t) = s.system.temperature_c {
        out.push(("temperature", f64::from(t)));
    }
    if let Some(b) = s.bitcoin.as_ref().filter(|b| b.state == "ok") {
        let opt = |name, v: Option<f64>| v.map(|v| (name, v));
        out.extend(
            [
                opt("blocks", b.blocks.map(|v| v as f64)),
                opt("headers", b.headers.map(|v| v as f64)),
                opt("progress", b.progress),
                opt("peers_in", b.peers.as_ref().map(|p| f64::from(p.inbound))),
                opt("peers_out", b.peers.as_ref().map(|p| f64::from(p.outbound))),
                opt(
                    "mempool_txs",
                    b.mempool.as_ref().map(|m| m.transactions as f64),
                ),
                opt("mempool_bytes", b.mempool.as_ref().map(|m| m.bytes as f64)),
                opt("mempool_min_fee", b.mempool.as_ref().map(|m| m.min_fee)),
                opt("fee_fast", b.mempool.as_ref().and_then(|m| m.fee_fast)),
                opt("fee_medium", b.mempool.as_ref().and_then(|m| m.fee_medium)),
                opt("fee_slow", b.mempool.as_ref().and_then(|m| m.fee_slow)),
            ]
            .into_iter()
            .flatten(),
        );
    }
    if let Some(e) = &s.electrs {
        if let Some(h) = e.height {
            out.push(("electrs_height", h as f64));
        }
        if let Some(c) = e.clients {
            out.push(("electrs_clients", f64::from(c)));
        }
    }
    out
}

/// Estimates time to full sync from recent verification progress.
#[derive(Debug, Default)]
struct SyncTracker {
    points: VecDeque<(Instant, f64)>,
}

impl SyncTracker {
    fn push(&mut self, at: Instant, progress: f64) {
        if self
            .points
            .back()
            .is_some_and(|(_, p)| progress + 1e-9 < *p)
        {
            self.points.clear(); // progress went backwards (reindex)
        }
        self.points.push_back((at, progress));
        while self
            .points
            .front()
            .is_some_and(|(t, _)| at.duration_since(*t) > ETA_WINDOW)
        {
            self.points.pop_front();
        }
    }

    fn eta(&self) -> Option<u64> {
        let (t0, p0) = self.points.front()?;
        let (t1, p1) = self.points.back()?;
        let elapsed = t1.duration_since(*t0).as_secs_f64();
        let gained = p1 - p0;
        if elapsed < 60.0 || gained <= 0.0 {
            return None;
        }
        let seconds = (1.0 - p1).max(0.0) / (gained / elapsed);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "bounded"
        )]
        (seconds.is_finite() && seconds < 1e9).then_some(seconds as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_eta_from_progress_rate() {
        let mut tracker = SyncTracker::default();
        let start = Instant::now();
        tracker.push(start, 0.50);
        assert_eq!(tracker.eta(), None);
        tracker.push(start + Duration::from_secs(600), 0.51);
        // 1 % per 10 minutes, 49 % left → 490 minutes.
        let eta = tracker.eta().unwrap();
        assert!((29_390..=29_410).contains(&eta), "{eta}");
        tracker.push(start + Duration::from_secs(700), 0.10);
        assert_eq!(tracker.eta(), None);
    }

    #[test]
    fn fee_units_and_peer_summary() {
        assert!((btc_kvb_to_sat_vb(0.000_012_34) - 1.234).abs() < 1e-9);
        let peers = [
            rpc::PeerInfo {
                inbound: true,
                network: "ipv4".into(),
                ..Default::default()
            },
            rpc::PeerInfo {
                network: "onion".into(),
                ..Default::default()
            },
            rpc::PeerInfo {
                network: "ipv4".into(),
                ..Default::default()
            },
        ];
        let s = summarize_peers(&peers);
        assert_eq!((s.total, s.inbound, s.outbound), (3, 1, 2));
        assert_eq!(s.by_network.get("ipv4"), Some(&2));
        assert_eq!(s.by_network.get("onion"), Some(&1));
    }

    fn target_with(conf: &str, electrs: bool) -> Target {
        let mut t = Target::new(Connection {
            network: Network::Regtest,
            bitcoin_datadir: PathBuf::from("/nonexistent"),
            rpc_port: None,
            cookie_file: None,
            electrs_addr: electrs.then(|| "127.0.0.1:60401".parse().unwrap()),
            electrs_monitoring_addr: None,
            bitcoin_conf: None,
            electrs_conf: None,
        })
        .unwrap();
        t.conf = Some(BitcoinConf::parse(conf));
        t
    }

    #[test]
    fn warns_about_risky_or_incompatible_config() {
        let t = target_with("[regtest]\nrest=1\nrpcbind=127.0.0.1:18443\n", true);
        assert_eq!(config_warnings(&t, Some(false)), Vec::<&str>::new());

        let t = target_with(
            "rpcpassword=x\n[regtest]\nprune=550\nrpcbind=0.0.0.0\n",
            true,
        );
        assert_eq!(
            config_warnings(&t, Some(true)),
            vec![
                "rest_disabled",
                "pruned_with_electrs",
                "rpcpassword_set",
                "rpc_not_loopback"
            ]
        );
        let t = target_with(
            "[regtest]\nrpcbind=[::1]:18443\nrpcallowip=127.0.0.1\n",
            false,
        );
        assert_eq!(config_warnings(&t, None), Vec::<&str>::new());
        let t = target_with("[regtest]\nrpcallowip=192.168.0.0/16\n", false);
        assert_eq!(config_warnings(&t, None), vec!["rpc_not_loopback"]);
    }

    #[test]
    fn samples_skip_missing_values() {
        let snapshot = Snapshot {
            bitcoin: Some(BitcoinSnapshot {
                state: "unreachable",
                ..Default::default()
            }),
            ..Snapshot::default()
        };
        let names: Vec<_> = samples(&snapshot).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, vec!["cpu", "memory_used"]);
        for name in names {
            assert!(history::SERIES.contains(&name));
        }
    }
}
