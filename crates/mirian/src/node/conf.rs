//! Reading `bitcoin.conf` and electrs `config.toml` (read-only; editing comes later).

use std::net::SocketAddr;
use std::path::PathBuf;

use serde::Deserialize;

use super::Network;

/// Options that Bitcoin Core applies at the top level only to mainnet.
const NETWORK_ONLY: &[&str] = &[
    "addnode",
    "bind",
    "connect",
    "port",
    "rpcbind",
    "rpcport",
    "wallet",
    "whitebind",
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    section: Option<String>,
    key: String,
    value: String,
}

/// Parsed `bitcoin.conf`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BitcoinConf {
    entries: Vec<Entry>,
}

impl BitcoinConf {
    /// Parses the file the way Bitcoin Core does: `#` starts a comment, `[name]` opens a
    /// network section, `name.key=value` targets a network, and `nokey=1` means `key=0`.
    pub fn parse(text: &str) -> Self {
        let mut section: Option<String> = None;
        let mut entries = Vec::new();
        for raw in text.lines() {
            let line = raw.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = Some(name.trim().to_owned());
                continue;
            }
            let (key, value) = match line.split_once('=') {
                Some((k, v)) => (k.trim(), v.trim()),
                None => (line, "1"),
            };
            let key = key.trim_start_matches('-');
            let (entry_section, key) = match key.split_once('.') {
                Some((sec, k)) => (Some(sec.to_owned()), k),
                None => (section.clone(), key),
            };
            let (key, value) = match key.strip_prefix("no") {
                Some(rest)
                    if is_bool_like(value) && !rest.is_empty() && is_known_negatable(rest) =>
                {
                    (rest, if is_true(value) { "0" } else { "1" })
                }
                _ => (key, value),
            };
            entries.push(Entry {
                section: entry_section,
                key: key.to_owned(),
                value: value.to_owned(),
            });
        }
        Self { entries }
    }

    /// Network selected at the top level (`chain=…`, `regtest=1`, …). `None` means mainnet
    /// unless a flag says otherwise; testnet3 is not supported and also returns `None`.
    pub fn network(&self) -> Option<Network> {
        let top = |key: &str| {
            self.entries
                .iter()
                .rev()
                .find(|e| e.section.is_none() && e.key == key)
                .map(|e| e.value.as_str())
        };
        if let Some(chain) = top("chain") {
            return Network::from_conf_name(chain);
        }
        for net in [Network::Regtest, Network::Signet, Network::Testnet4] {
            if top(net.conf_name()).is_some_and(is_true) {
                return Some(net);
            }
        }
        if top("testnet").is_some_and(is_true) {
            return None;
        }
        Some(Network::Main)
    }

    /// Value of `key` for `network`: a network section wins over the top level, and
    /// network-only options at the top level apply to mainnet only.
    pub fn get(&self, network: Network, key: &str) -> Option<&str> {
        let in_section = self
            .entries
            .iter()
            .rev()
            .find(|e| e.key == key && e.section.as_deref() == Some(section_name(network)));
        if let Some(entry) = in_section {
            return Some(&entry.value);
        }
        if network != Network::Main && NETWORK_ONLY.contains(&key) {
            return None;
        }
        self.entries
            .iter()
            .rev()
            .find(|e| e.key == key && e.section.is_none())
            .map(|e| e.value.as_str())
    }

    /// Boolean option (`1`/`0`); `None` when unset.
    pub fn flag(&self, network: Network, key: &str) -> Option<bool> {
        self.get(network, key).map(is_true)
    }

    /// Whether any `rpcpassword` is set (cookie authentication is expected instead).
    pub fn has_rpcpassword(&self) -> bool {
        self.entries.iter().any(|e| e.key == "rpcpassword")
    }
}

/// Section names as Bitcoin Core spells them (`[test]` is testnet3, so not ours).
fn section_name(network: Network) -> &'static str {
    network.conf_name()
}

fn is_true(value: &str) -> bool {
    !matches!(value.trim(), "0" | "" | "false")
}

fn is_bool_like(value: &str) -> bool {
    matches!(value.trim(), "0" | "1" | "true" | "false" | "")
}

/// Avoids turning keys that merely start with "no" (e.g. `node…`) into negations.
fn is_known_negatable(key: &str) -> bool {
    matches!(
        key,
        "rest"
            | "server"
            | "prune"
            | "txindex"
            | "listen"
            | "upnp"
            | "natpmp"
            | "daemon"
            | "blocksonly"
            | "dnsseed"
    )
}

/// Fields of electrs `config.toml` the panel cares about.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ElectrsConf {
    pub network: Option<String>,
    pub electrum_rpc_addr: Option<String>,
    pub monitoring_addr: Option<String>,
    pub daemon_dir: Option<PathBuf>,
    pub daemon_rpc_addr: Option<String>,
    pub cookie_file: Option<PathBuf>,
    pub db_dir: Option<PathBuf>,
}

impl ElectrsConf {
    /// Parses `config.toml`; unknown keys are ignored.
    ///
    /// # Errors
    /// Fails on invalid TOML.
    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }

    /// Network, defaulting to mainnet like electrs does.
    pub fn network(&self) -> Option<Network> {
        self.network
            .as_deref()
            .map_or(Some(Network::Main), Network::from_conf_name)
    }

    /// Electrum RPC address, or the network default.
    pub fn electrum_addr(&self, network: Network) -> SocketAddr {
        parse_addr(self.electrum_rpc_addr.as_deref())
            .unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], network.default_electrum_port())))
    }

    /// Prometheus address, or the network default.
    pub fn monitoring_addr(&self, network: Network) -> SocketAddr {
        parse_addr(self.monitoring_addr.as_deref()).unwrap_or_else(|| {
            SocketAddr::from(([127, 0, 0, 1], network.default_monitoring_port()))
        })
    }
}

/// Parses `host:port`, accepting `localhost`.
pub fn parse_addr(value: Option<&str>) -> Option<SocketAddr> {
    let value = value?.trim();
    value.parse().ok().or_else(|| {
        value
            .strip_prefix("localhost:")
            .and_then(|port| port.parse::<u16>().ok())
            .map(|port| SocketAddr::from(([127, 0, 0, 1], port)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONF: &str = "\
# comment
server=1
rest=1
rpcport=9999       # mainnet only at the top level
dbcache=4000
noprune=1
regtest=1

[regtest]
rpcport=18500
fallbackfee=0.0002

[signet]
rest=0
main.rpcbind=127.0.0.1
";

    #[test]
    fn sections_override_and_network_only_options() {
        let conf = BitcoinConf::parse(CONF);
        assert_eq!(conf.network(), Some(Network::Regtest));
        assert_eq!(conf.get(Network::Regtest, "rpcport"), Some("18500"));
        assert_eq!(conf.get(Network::Main, "rpcport"), Some("9999"));
        assert_eq!(conf.get(Network::Signet, "rpcport"), None);
        assert_eq!(conf.get(Network::Signet, "dbcache"), Some("4000"));
        assert_eq!(conf.flag(Network::Regtest, "rest"), Some(true));
        assert_eq!(conf.flag(Network::Signet, "rest"), Some(false));
        assert_eq!(conf.flag(Network::Main, "prune"), Some(false));
        assert_eq!(conf.get(Network::Main, "rpcbind"), Some("127.0.0.1"));
        assert!(!conf.has_rpcpassword());
    }

    #[test]
    fn chain_option_and_defaults() {
        assert_eq!(
            BitcoinConf::parse("chain=signet").network(),
            Some(Network::Signet)
        );
        assert_eq!(BitcoinConf::parse("").network(), Some(Network::Main));
        assert_eq!(BitcoinConf::parse("testnet=1").network(), None);
        assert_eq!(
            BitcoinConf::parse("[regtest]\nchain=main").network(),
            Some(Network::Main)
        );
        assert!(BitcoinConf::parse("rpcpassword=x").has_rpcpassword());
        // A key that merely starts with "no" is not a negation.
        let conf = BitcoinConf::parse("nodebuglogfile=1");
        assert_eq!(conf.get(Network::Main, "nodebuglogfile"), Some("1"));
    }

    #[test]
    fn electrs_config() {
        let conf = ElectrsConf::parse(
            "network = \"regtest\"\nelectrum_rpc_addr = \"0.0.0.0:60401\"\n\
             daemon_dir = \"/srv/bitcoin\"\nlog_filters = \"INFO\"\n",
        )
        .unwrap_or_default();
        assert_eq!(conf.network(), Some(Network::Regtest));
        assert_eq!(
            conf.electrum_addr(Network::Regtest).to_string(),
            "0.0.0.0:60401"
        );
        assert_eq!(
            conf.monitoring_addr(Network::Regtest).to_string(),
            "127.0.0.1:24224"
        );
        assert_eq!(conf.daemon_dir, Some(PathBuf::from("/srv/bitcoin")));
        assert_eq!(ElectrsConf::default().network(), Some(Network::Main));
        assert_eq!(
            parse_addr(Some("localhost:50001")).map(|a| a.to_string()),
            Some("127.0.0.1:50001".into())
        );
    }
}
