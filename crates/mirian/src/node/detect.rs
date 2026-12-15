//! Finds Bitcoin Core and electrs already present on this machine.
//!
//! Sources, from most to least specific: running processes, systemd units, and config files
//! in the usual places. Every candidate is then probed (cookie readable, RPC answers,
//! Electrum answers), so the UI can offer "Connect existing" with confidence.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::conf::{BitcoinConf, ElectrsConf, parse_addr};
use super::rpc::RpcClient;
use super::{Network, default_cookie_path, electrum};

/// A Bitcoin Core installation that was found.
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent facts shown in the UI"
)]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BitcoinCandidate {
    pub datadir: PathBuf,
    pub conf_file: Option<PathBuf>,
    pub network: Network,
    pub rpc_port: u16,
    pub cookie_file: PathBuf,
    /// The panel can read the cookie (it may need to join the node's group otherwise).
    pub cookie_readable: bool,
    /// A `bitcoind` process with this data directory is running.
    pub running: bool,
    /// The RPC answered with the expected chain.
    pub rpc_ok: bool,
    /// Machine-readable reason when the RPC did not answer.
    pub rpc_error: Option<&'static str>,
    /// `rest=1` (electrs 0.12 needs it).
    pub rest: Option<bool>,
    /// `prune` is set to a non-zero value (electrs needs an unpruned node).
    pub pruned: Option<bool>,
    /// The config sets `rpcpassword`; the panel only uses the cookie.
    pub uses_rpcpassword: bool,
    /// Where it was found: `process`, `systemd`, `config`.
    pub sources: Vec<&'static str>,
}

/// An electrs instance that was found.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ElectrsCandidate {
    pub network: Network,
    pub electrum_addr: SocketAddr,
    pub monitoring_addr: SocketAddr,
    pub conf_file: Option<PathBuf>,
    pub daemon_dir: Option<PathBuf>,
    pub running: bool,
    pub reachable: bool,
    pub version: Option<String>,
    pub height: Option<u64>,
    pub sources: Vec<&'static str>,
}

/// Result of a detection run.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Detection {
    pub bitcoin: Vec<BitcoinCandidate>,
    pub electrs: Vec<ElectrsCandidate>,
}

/// A process or a systemd `ExecStart=` line: program name and arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub program: String,
    pub args: Vec<String>,
    /// `process` or `systemd`.
    pub source: &'static str,
}

/// Where detection looks. [`Environment::system`] reads the real machine; tests build their own.
#[derive(Debug, Clone, Default)]
pub struct Environment {
    pub commands: Vec<Command>,
    pub bitcoin_confs: Vec<PathBuf>,
    pub bitcoin_datadirs: Vec<PathBuf>,
    pub electrs_confs: Vec<PathBuf>,
}

impl Environment {
    /// The usual places on Linux (and macOS for development).
    pub fn system() -> Self {
        let mut homes: Vec<PathBuf> = std::env::var_os("HOME")
            .map(PathBuf::from)
            .into_iter()
            .collect();
        homes.push(PathBuf::from("/root"));
        // On macOS /home is an automount that can block; user homes live in /Users there.
        if cfg!(target_os = "linux")
            && let Ok(entries) = std::fs::read_dir("/home")
        {
            homes.extend(entries.flatten().map(|e| e.path()));
        }
        let mut datadirs = vec![
            PathBuf::from("/var/lib/bitcoind"),
            PathBuf::from("/var/lib/bitcoin"),
        ];
        let mut electrs_confs = vec![PathBuf::from("/etc/electrs/config.toml")];
        for home in &homes {
            datadirs.push(home.join(".bitcoin"));
            datadirs.push(home.join("Library/Application Support/Bitcoin"));
            electrs_confs.push(home.join(".electrs/config.toml"));
        }
        let mut bitcoin_confs = vec![PathBuf::from("/etc/bitcoin/bitcoin.conf")];
        bitcoin_confs.extend(datadirs.iter().map(|d| d.join("bitcoin.conf")));

        let mut commands = processes();
        commands.extend(systemd_units());
        Self {
            commands,
            bitcoin_confs,
            bitcoin_datadirs: datadirs,
            electrs_confs,
        }
    }
}

fn processes() -> Vec<Command> {
    use sysinfo::{ProcessRefreshKind, RefreshKind, System, UpdateKind};
    let Ok(system) = System::new_with_specifics(
        RefreshKind::nothing()
            .with_processes(ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always)),
    ) else {
        return Vec::new();
    };
    system
        .processes()
        .values()
        .filter_map(|p| {
            let cmd: Vec<String> = p
                .cmd()
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            let program = program_name(cmd.first().map_or("", String::as_str))
                .or_else(|| program_name(&p.name().to_string_lossy()))?;
            Some(Command {
                program,
                args: cmd.into_iter().skip(1).collect(),
                source: "process",
            })
        })
        .collect()
}

fn systemd_units() -> Vec<Command> {
    let dirs = [
        "/etc/systemd/system",
        "/lib/systemd/system",
        "/usr/lib/systemd/system",
    ];
    let units = ["bitcoind.service", "electrs.service"];
    let mut found = Vec::new();
    for dir in dirs {
        for unit in units {
            if let Ok(text) = std::fs::read_to_string(Path::new(dir).join(unit)) {
                found.extend(parse_exec_start(&text));
            }
        }
    }
    found
}

/// Reads `ExecStart=` lines of a systemd unit.
pub fn parse_exec_start(unit: &str) -> Vec<Command> {
    unit.lines()
        .filter_map(|line| line.trim().strip_prefix("ExecStart="))
        .filter_map(|cmd| {
            let mut words = cmd
                .trim_start_matches(['-', '@', '+', '!', ':'])
                .split_whitespace()
                .map(|w| w.trim_matches('"').to_owned());
            let program = program_name(&words.next()?)?;
            Some(Command {
                program,
                args: words.collect(),
                source: "systemd",
            })
        })
        .collect()
}

fn program_name(path: &str) -> Option<String> {
    let name = Path::new(path).file_name()?.to_string_lossy().into_owned();
    matches!(name.as_str(), "bitcoind" | "electrs").then_some(name)
}

/// Value of `-name=value` / `--name=value` / `--name value` in an argument list.
fn arg_value<'a>(args: &'a [String], names: &[&str]) -> Option<&'a str> {
    let mut iter = args.iter().peekable();
    let mut found = None;
    while let Some(arg) = iter.next() {
        let bare = arg.trim_start_matches('-');
        for name in names {
            if let Some(value) = bare.strip_prefix(name) {
                if let Some(v) = value.strip_prefix('=') {
                    found = Some(v);
                } else if value.is_empty() && arg.starts_with("--") {
                    found = iter.peek().map(|s| s.as_str());
                }
            }
        }
    }
    found
}

fn arg_flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| {
        let bare = a.trim_start_matches('-');
        bare == name || bare == format!("{name}=1")
    })
}

#[derive(Debug, Default)]
struct BitcoinSeed {
    conf_file: Option<PathBuf>,
    network: Option<Network>,
    rpc_port: Option<u16>,
    running: bool,
    sources: Vec<&'static str>,
}

/// Collects candidates without touching the network.
fn bitcoin_seeds(env: &Environment) -> BTreeMap<PathBuf, BitcoinSeed> {
    let mut seeds: BTreeMap<PathBuf, BitcoinSeed> = BTreeMap::new();
    for cmd in env.commands.iter().filter(|c| c.program == "bitcoind") {
        let conf = arg_value(&cmd.args, &["conf"])
            .map(PathBuf::from)
            .or_else(|| {
                // Without -conf, Bitcoin Core reads <datadir>/bitcoin.conf.
                arg_value(&cmd.args, &["datadir"])
                    .map(|d| Path::new(d).join("bitcoin.conf"))
                    .filter(|p| p.is_file())
            });
        let conf_text = conf
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok());
        let parsed = conf_text.as_deref().map(BitcoinConf::parse);
        let datadir = arg_value(&cmd.args, &["datadir"])
            .map(PathBuf::from)
            .or_else(|| {
                parsed
                    .as_ref()
                    .and_then(|c| c.get(Network::Main, "datadir"))
                    .map(PathBuf::from)
            })
            .or_else(|| {
                conf.as_deref()
                    .and_then(Path::parent)
                    .map(Path::to_path_buf)
            });
        let Some(datadir) = datadir else { continue };
        let network = arg_value(&cmd.args, &["chain"])
            .and_then(Network::from_conf_name)
            .or_else(|| {
                Network::ALL
                    .into_iter()
                    .find(|n| *n != Network::Main && arg_flag(&cmd.args, n.conf_name()))
            });
        let seed = seeds.entry(datadir).or_default();
        seed.conf_file = seed.conf_file.take().or(conf);
        seed.network = seed.network.or(network);
        seed.rpc_port = seed
            .rpc_port
            .or_else(|| arg_value(&cmd.args, &["rpcport"]).and_then(|p| p.parse().ok()));
        seed.running |= cmd.source == "process";
        if !seed.sources.contains(&cmd.source) {
            seed.sources.push(cmd.source);
        }
    }
    for conf in &env.bitcoin_confs {
        let Ok(text) = std::fs::read_to_string(conf) else {
            continue;
        };
        let parsed = BitcoinConf::parse(&text);
        let datadir = parsed
            .get(Network::Main, "datadir")
            .map(PathBuf::from)
            .or_else(|| conf.parent().map(Path::to_path_buf));
        let Some(datadir) = datadir else { continue };
        let seed = seeds.entry(datadir).or_default();
        seed.conf_file.get_or_insert_with(|| conf.clone());
        if !seed.sources.contains(&"config") {
            seed.sources.push("config");
        }
    }
    for dir in &env.bitcoin_datadirs {
        let has_chain = dir.join("blocks").is_dir()
            || Network::ALL
                .iter()
                .any(|n| default_cookie_path(dir, *n).exists());
        if has_chain && !seeds.contains_key(dir) {
            seeds.insert(
                dir.clone(),
                BitcoinSeed {
                    sources: vec!["datadir"],
                    ..BitcoinSeed::default()
                },
            );
        }
    }
    seeds
}

/// Runs detection: reads files, then probes RPC and Electrum on loopback.
pub async fn detect(env: &Environment) -> Detection {
    let mut bitcoin = Vec::new();
    for (datadir, seed) in bitcoin_seeds(env) {
        let conf = seed
            .conf_file
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| BitcoinConf::parse(&t))
            .unwrap_or_default();
        let network = seed.network.or_else(|| conf.network()).unwrap_or_else(|| {
            // Without a config, pick the network whose cookie exists.
            Network::ALL
                .into_iter()
                .find(|n| default_cookie_path(&datadir, *n).exists())
                .unwrap_or(Network::Main)
        });
        let rpc_port = seed
            .rpc_port
            .or_else(|| conf.get(network, "rpcport").and_then(|p| p.parse().ok()))
            .unwrap_or_else(|| network.default_rpc_port());
        let cookie_file = conf.get(network, "rpccookiefile").map_or_else(
            || default_cookie_path(&datadir, network),
            |p| {
                let p = PathBuf::from(p);
                if p.is_absolute() {
                    p
                } else {
                    datadir.join(network.subdir().unwrap_or("")).join(p)
                }
            },
        );
        let cookie_readable = std::fs::File::open(&cookie_file).is_ok();
        let (rpc_ok, rpc_error) = probe_rpc(rpc_port, &cookie_file, network).await;
        bitcoin.push(BitcoinCandidate {
            rest: conf.flag(network, "rest"),
            pruned: conf
                .get(network, "prune")
                .map(|v| v.trim().parse::<u64>().map_or(true, |n| n > 0)),
            uses_rpcpassword: conf.has_rpcpassword(),
            datadir,
            conf_file: seed.conf_file,
            network,
            rpc_port,
            cookie_file,
            cookie_readable,
            running: seed.running,
            rpc_ok,
            rpc_error,
            sources: seed.sources,
        });
    }
    let electrs = detect_electrs(env, &bitcoin).await;
    Detection { bitcoin, electrs }
}

async fn probe_rpc(port: u16, cookie: &Path, network: Network) -> (bool, Option<&'static str>) {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(client) = RpcClient::new(addr, cookie.to_path_buf()) else {
        return (false, Some("error"));
    };
    match client.blockchain_info().await {
        Ok(info) if chain_matches(&info.chain, network) => (true, None),
        Ok(_) => (false, Some("wrong_network")),
        Err(err) => (false, Some(err.code())),
    }
}

/// `getblockchaininfo.chain` uses `main`, `test`, `testnet4`, `signet`, `regtest`.
pub fn chain_matches(chain: &str, network: Network) -> bool {
    Network::from_conf_name(chain) == Some(network)
}

#[derive(Debug)]
struct ElectrsSeed {
    network: Network,
    electrum: SocketAddr,
    monitoring: SocketAddr,
    conf_file: Option<PathBuf>,
    daemon_dir: Option<PathBuf>,
    running: bool,
    sources: Vec<&'static str>,
}

fn add_electrs_seed(seeds: &mut Vec<ElectrsSeed>, seed: ElectrsSeed) {
    if let Some(existing) = seeds.iter_mut().find(|s| s.electrum == seed.electrum) {
        existing.running |= seed.running;
        existing.conf_file = existing.conf_file.take().or(seed.conf_file);
        existing.daemon_dir = existing.daemon_dir.take().or(seed.daemon_dir);
        for s in seed.sources {
            if !existing.sources.contains(&s) {
                existing.sources.push(s);
            }
        }
    } else {
        seeds.push(seed);
    }
}

/// electrs candidates from processes, units, config files and default ports.
fn electrs_seeds(env: &Environment, bitcoin: &[BitcoinCandidate]) -> Vec<ElectrsSeed> {
    let mut seeds = Vec::new();
    for cmd in env.commands.iter().filter(|c| c.program == "electrs") {
        let conf_file = arg_value(&cmd.args, &["conf"]).map(PathBuf::from);
        let conf = conf_file
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| ElectrsConf::parse(&t).ok())
            .unwrap_or_default();
        let network = arg_value(&cmd.args, &["network"])
            .and_then(Network::from_conf_name)
            .or_else(|| conf.network())
            .unwrap_or(Network::Main);
        let electrum = parse_addr(arg_value(&cmd.args, &["electrum-rpc-addr"]))
            .unwrap_or_else(|| conf.electrum_addr(network));
        let monitoring = parse_addr(arg_value(&cmd.args, &["monitoring-addr"]))
            .unwrap_or_else(|| conf.monitoring_addr(network));
        let daemon_dir = arg_value(&cmd.args, &["daemon-dir"])
            .map(PathBuf::from)
            .or(conf.daemon_dir.clone());
        add_electrs_seed(
            &mut seeds,
            ElectrsSeed {
                network,
                electrum,
                monitoring,
                conf_file,
                daemon_dir,
                running: cmd.source == "process",
                sources: vec![cmd.source],
            },
        );
    }
    for path in &env.electrs_confs {
        let Some(conf) = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| ElectrsConf::parse(&t).ok())
        else {
            continue;
        };
        let network = conf.network().unwrap_or(Network::Main);
        add_electrs_seed(
            &mut seeds,
            ElectrsSeed {
                network,
                electrum: conf.electrum_addr(network),
                monitoring: conf.monitoring_addr(network),
                conf_file: Some(path.clone()),
                daemon_dir: conf.daemon_dir.clone(),
                running: false,
                sources: vec!["config"],
            },
        );
    }
    // Default ports of the networks the found nodes run.
    for candidate in bitcoin {
        let network = candidate.network;
        add_electrs_seed(
            &mut seeds,
            ElectrsSeed {
                network,
                electrum: SocketAddr::from(([127, 0, 0, 1], network.default_electrum_port())),
                monitoring: SocketAddr::from(([127, 0, 0, 1], network.default_monitoring_port())),
                conf_file: None,
                daemon_dir: None,
                running: false,
                sources: Vec::new(),
            },
        );
    }
    seeds
}

async fn detect_electrs(env: &Environment, bitcoin: &[BitcoinCandidate]) -> Vec<ElectrsCandidate> {
    let seeds = electrs_seeds(env, bitcoin);
    let mut found = Vec::new();
    for seed in seeds {
        let probe = electrum::query(loopback_for(seed.electrum)).await.ok();
        if probe.is_none() && seed.sources.is_empty() {
            continue; // nothing on the default port
        }
        let mut sources = seed.sources;
        if sources.is_empty() {
            sources.push("port");
        }
        found.push(ElectrsCandidate {
            network: seed.network,
            electrum_addr: seed.electrum,
            monitoring_addr: seed.monitoring,
            conf_file: seed.conf_file,
            daemon_dir: seed.daemon_dir,
            running: seed.running,
            reachable: probe.is_some(),
            version: probe.as_ref().map(|p| p.server_version.clone()),
            height: probe.map(|p| p.height),
            sources,
        });
    }
    found
}

/// electrs listening on `0.0.0.0` / `::` is reached on loopback.
pub fn loopback_for(addr: SocketAddr) -> SocketAddr {
    if addr.ip().is_unspecified() {
        SocketAddr::new(
            if addr.is_ipv4() {
                std::net::Ipv4Addr::LOCALHOST.into()
            } else {
                std::net::Ipv6Addr::LOCALHOST.into()
            },
            addr.port(),
        )
    } else {
        addr
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parses_arguments() {
        let a = args(&[
            "-datadir=/srv/btc",
            "-regtest",
            "--conf",
            "/etc/e.toml",
            "--db-dir=/db",
        ]);
        assert_eq!(arg_value(&a, &["datadir"]), Some("/srv/btc"));
        assert_eq!(arg_value(&a, &["conf"]), Some("/etc/e.toml"));
        assert_eq!(arg_value(&a, &["db-dir"]), Some("/db"));
        assert_eq!(arg_value(&a, &["chain"]), None);
        assert!(arg_flag(&a, "regtest"));
        assert!(!arg_flag(&a, "signet"));
    }

    #[test]
    fn parses_systemd_units() {
        let unit = "[Service]\nExecStart=/usr/local/bin/bitcoind -daemonwait \\\n\
                    ExecStart=/usr/bin/bitcoind -conf=/etc/bitcoin/bitcoin.conf -datadir=/var/lib/bitcoind\n\
                    ExecStartPre=/bin/true\nExecStart=/usr/bin/other\n";
        let cmds = parse_exec_start(unit);
        assert_eq!(cmds.len(), 2);
        assert_eq!(cmds[1].program, "bitcoind");
        assert_eq!(
            arg_value(&cmds[1].args, &["datadir"]),
            Some("/var/lib/bitcoind")
        );
        assert_eq!(cmds[1].source, "systemd");
    }

    #[tokio::test]
    async fn finds_configured_node_offline() {
        let dir = tempfile::tempdir().unwrap();
        let datadir = dir.path().join("bitcoin");
        std::fs::create_dir_all(datadir.join("regtest")).unwrap();
        std::fs::write(
            datadir.join("bitcoin.conf"),
            "regtest=1\nrest=1\n[regtest]\nrpcport=1\n",
        )
        .unwrap();
        std::fs::write(datadir.join("regtest/.cookie"), "__cookie__:x").unwrap();
        let econf = dir.path().join("electrs.toml");
        std::fs::write(
            &econf,
            "network = \"regtest\"\nelectrum_rpc_addr = \"127.0.0.1:1\"\n",
        )
        .unwrap();

        let env = Environment {
            commands: vec![Command {
                program: "electrs".into(),
                args: args(&["--conf", econf.to_str().unwrap()]),
                source: "systemd",
            }],
            bitcoin_confs: vec![
                datadir.join("bitcoin.conf"),
                dir.path().join("missing.conf"),
            ],
            bitcoin_datadirs: vec![datadir.clone(), dir.path().join("empty")],
            electrs_confs: Vec::new(),
        };
        let found = detect(&env).await;
        assert_eq!(found.bitcoin.len(), 1);
        let node = &found.bitcoin[0];
        assert_eq!(node.datadir, datadir);
        assert_eq!(node.network, Network::Regtest);
        assert_eq!(node.rpc_port, 1);
        assert!(node.cookie_readable);
        assert!(!node.rpc_ok);
        assert_eq!(node.rpc_error, Some("unreachable"));
        assert_eq!(node.rest, Some(true));
        assert_eq!(node.sources, vec!["config"]);

        assert_eq!(found.electrs.len(), 1);
        let e = &found.electrs[0];
        assert_eq!(e.electrum_addr.to_string(), "127.0.0.1:1");
        assert_eq!(e.monitoring_addr.to_string(), "127.0.0.1:24224");
        assert!(!e.reachable);
        assert_eq!(e.conf_file.as_deref(), Some(econf.as_path()));
    }

    #[tokio::test]
    async fn process_without_conf_uses_the_datadir_config() {
        let dir = tempfile::tempdir().unwrap();
        let datadir = dir.path().join("node");
        std::fs::create_dir_all(&datadir).unwrap();
        std::fs::write(
            datadir.join("bitcoin.conf"),
            "regtest=1\nrest=1\n[regtest]\nrpcport=2\n",
        )
        .unwrap();
        let env = Environment {
            commands: vec![Command {
                program: "bitcoind".into(),
                args: vec![format!("-datadir={}", datadir.display())],
                source: "process",
            }],
            ..Environment::default()
        };
        let found = detect(&env).await;
        assert_eq!(found.bitcoin.len(), 1);
        let node = &found.bitcoin[0];
        assert_eq!(node.network, Network::Regtest);
        assert_eq!(node.rpc_port, 2);
        assert_eq!(node.rest, Some(true));
        assert!(node.running);
        assert_eq!(node.conf_file, Some(datadir.join("bitcoin.conf")));
    }

    #[test]
    fn loopback_rewrites_unspecified() {
        let any: SocketAddr = "0.0.0.0:50001".parse().unwrap();
        assert_eq!(loopback_for(any).to_string(), "127.0.0.1:50001");
        let lan: SocketAddr = "192.168.1.5:50001".parse().unwrap();
        assert_eq!(loopback_for(lan), lan);
    }
}
