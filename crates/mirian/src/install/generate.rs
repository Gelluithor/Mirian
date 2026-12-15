//! Configuration files for a freshly installed node.

use std::fmt::Write as _;
use std::path::Path;

use crate::node::Network;

const MIB: u64 = 1024 * 1024;

/// Marks the large first-sync cache so the panel can offer to lower it.
pub const INITIAL_DBCACHE_MARKER: &str = "# mirian: initial-sync dbcache";

/// Database cache for the first sync: about a third of the memory, between
/// Bitcoin Core's default of 450 MiB and 8 GiB.
#[must_use]
pub fn initial_dbcache_mib(memory_bytes: u64) -> u64 {
    (memory_bytes / MIB / 3).clamp(450, 8192)
}

/// Database cache once synced: the default on small machines, 1 GiB with
/// 8 GB of memory or more.
#[must_use]
pub fn steady_dbcache_mib(memory_bytes: u64) -> u64 {
    if memory_bytes >= 7_500 * MIB {
        1024
    } else {
        450
    }
}

/// What a new node looks like.
#[derive(Debug, Clone)]
pub struct NodeConfig<'a> {
    pub network: Network,
    pub memory_bytes: u64,
    /// Block storage limit in GB; `None` keeps all blocks.
    pub prune_gb: Option<u32>,
    pub cookie_file: &'a Path,
    pub bitcoin_dir: &'a Path,
    pub electrs_dir: Option<&'a Path>,
    /// Today's date for the header comment.
    pub date: &'a str,
}

/// `bitcoin.conf`: RPC on 127.0.0.1 with cookie authentication only, the
/// cookie readable by the `bitcoin` group, a big cache for the first sync.
#[must_use]
pub fn bitcoin_conf(node: &NodeConfig<'_>) -> String {
    let net = node.network.conf_name();
    let mut out = String::new();
    let _ = writeln!(out, "# bitcoin.conf written by Mirian on {}.", node.date);
    out.push_str("# Change it in Mirian (Bitcoin Core > Configuration) or by hand.\n\n");
    let _ = writeln!(out, "chain={net}");
    out.push_str("\n# Accept RPC commands from programs on this machine.\nserver=1\n");
    out.push_str(
        "# Authentication uses only the cookie file, never a password. The\n\
         # \"bitcoin\" group (electrs, Mirian) may read it.\n",
    );
    let _ = writeln!(out, "rpccookiefile={}", node.cookie_file.display());
    out.push_str("rpccookieperms=group\n");
    if node.electrs_dir.is_some() {
        out.push_str(
            "# electrs 0.12 fetches blocks over the REST interface (same port as RPC).\nrest=1\n",
        );
    }
    out.push_str(
        "\n# A large database cache speeds up the first sync; Mirian offers to\n\
         # lower it once the node has caught up.\n",
    );
    let _ = writeln!(out, "{INITIAL_DBCACHE_MARKER}");
    let _ = writeln!(out, "dbcache={}", initial_dbcache_mib(node.memory_bytes));
    if let Some(prune) = node.prune_gb {
        out.push_str("\n# Keep only the most recent blocks (in MiB).\n");
        let _ = writeln!(
            out,
            "prune={}",
            u64::from(prune) * 1000 * 1000 / 1024 * 1000 / 1024
        );
    }
    let _ = write!(
        out,
        "\n[{net}]\n# RPC only on this machine.\nrpcbind=127.0.0.1\nrpcallowip=127.0.0.1\n"
    );
    out
}

/// electrs `config.toml`, talking to Bitcoin Core on 127.0.0.1 with the
/// cookie and serving Electrum clients on this machine only (the electrs
/// settings page can open it to the network).
#[must_use]
pub fn electrs_conf(node: &NodeConfig<'_>, db_dir: &Path) -> String {
    let network = node.network;
    format!(
        "# electrs configuration written by Mirian on {date}.\n\
         # Change it in Mirian (electrs > Configuration) or by hand.\n\
         \n\
         network = \"{name}\"\n\
         daemon_dir = \"{daemon_dir}\"\n\
         db_dir = \"{db_dir}\"\n\
         cookie_file = \"{cookie}\"\n\
         daemon_rpc_addr = \"127.0.0.1:{rpc}\"\n\
         \n\
         # Electrum wallets connect here. 127.0.0.1 keeps it on this machine.\n\
         electrum_rpc_addr = \"127.0.0.1:{electrum}\"\n\
         monitoring_addr = \"127.0.0.1:{monitoring}\"\n\
         log_filters = \"INFO\"\n",
        date = node.date,
        name = network.electrs_name(),
        daemon_dir = node.bitcoin_dir.display(),
        db_dir = db_dir.display(),
        cookie = node.cookie_file.display(),
        rpc = network.default_rpc_port(),
        electrum = network.default_electrum_port(),
        monitoring = network.default_monitoring_port(),
    )
}

/// Replaces the first-sync cache with the steady value. Returns `None` when
/// the file no longer has the marked line (the user changed it).
#[must_use]
pub fn lower_dbcache(conf: &str, memory_bytes: u64) -> Option<String> {
    let mut lines: Vec<String> = conf.lines().map(str::to_owned).collect();
    let marker = lines
        .iter()
        .position(|l| l.trim() == INITIAL_DBCACHE_MARKER)?;
    let value = lines.get(marker + 1)?;
    if !value.trim_start().starts_with("dbcache=") {
        return None;
    }
    "# Database cache for normal operation.".clone_into(&mut lines[marker]);
    lines[marker + 1] = format!("dbcache={}", steady_dbcache_mib(memory_bytes));
    let mut out = lines.join("\n");
    out.push('\n');
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::config::{Context, lint_bitcoin, lint_electrs};

    fn node(network: Network, prune_gb: Option<u32>) -> NodeConfig<'static> {
        NodeConfig {
            network,
            memory_bytes: 4096 * MIB,
            prune_gb,
            cookie_file: Path::new("/run/bitcoind/bitcoind.cookie"),
            bitcoin_dir: Path::new("/srv/node/bitcoin"),
            electrs_dir: Some(Path::new("/srv/node/electrs")),
            date: "2026-12-15",
        }
    }

    #[test]
    fn generated_configs_pass_the_editor_checks() {
        for network in Network::ALL {
            let config = node(network, None);
            let ctx = Context {
                network,
                electrs_used: true,
            };
            let bitcoin = bitcoin_conf(&config);
            assert_eq!(lint_bitcoin(&bitcoin, ctx), vec![], "{bitcoin}");
            let electrs = electrs_conf(&config, Path::new("/srv/node/electrs"));
            assert_eq!(lint_electrs(&electrs, ctx), vec![], "{electrs}");
        }
    }

    #[test]
    fn bitcoin_conf_uses_the_cookie_and_loopback_rpc() {
        let text = bitcoin_conf(&node(Network::Signet, None));
        assert!(text.contains("chain=signet\n"));
        assert!(text.contains("server=1\n"));
        assert!(text.contains("rpccookiefile=/run/bitcoind/bitcoind.cookie\n"));
        assert!(text.contains("rpccookieperms=group\n"));
        assert!(text.contains(
            "[signet]\n# RPC only on this machine.\nrpcbind=127.0.0.1\nrpcallowip=127.0.0.1\n"
        ));
        assert!(text.contains("dbcache=1365\n"));
        assert!(!text.contains("rpcpassword"));
        assert!(!text.contains("prune"));
    }

    #[test]
    fn pruned_nodes_get_a_prune_target_in_mib() {
        let text = bitcoin_conf(&node(Network::Main, Some(10)));
        assert!(text.contains("prune=9536\n"), "{text}");
    }

    #[test]
    fn electrs_conf_points_at_the_node() {
        let text = electrs_conf(
            &node(Network::Regtest, None),
            Path::new("/srv/node/electrs"),
        );
        let table: toml::Table = toml::from_str(&text).expect("toml");
        assert_eq!(table["network"].as_str(), Some("regtest"));
        assert_eq!(table["daemon_rpc_addr"].as_str(), Some("127.0.0.1:18443"));
        assert_eq!(table["electrum_rpc_addr"].as_str(), Some("127.0.0.1:60401"));
        assert_eq!(
            table["cookie_file"].as_str(),
            Some("/run/bitcoind/bitcoind.cookie")
        );
        let main = electrs_conf(&node(Network::Main, None), Path::new("/srv/node/electrs"));
        assert!(main.contains("network = \"bitcoin\"\n"));
    }

    #[test]
    fn dbcache_follows_memory() {
        assert_eq!(initial_dbcache_mib(1024 * MIB), 450);
        assert_eq!(initial_dbcache_mib(16384 * MIB), 5461);
        assert_eq!(initial_dbcache_mib(64 * 1024 * MIB), 8192);
        assert_eq!(steady_dbcache_mib(4096 * MIB), 450);
        assert_eq!(steady_dbcache_mib(8192 * MIB), 1024);
    }

    #[test]
    fn the_first_sync_cache_can_be_lowered_once() {
        let text = bitcoin_conf(&node(Network::Signet, None));
        let lowered = lower_dbcache(&text, 4096 * MIB).expect("marked");
        assert!(lowered.contains("dbcache=450\n"));
        assert!(!lowered.contains(INITIAL_DBCACHE_MARKER));
        assert_eq!(lower_dbcache(&lowered, 4096 * MIB), None);
        assert_eq!(lower_dbcache("dbcache=4000\n", 4096 * MIB), None);
    }
}
