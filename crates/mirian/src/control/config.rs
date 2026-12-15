//! The configuration editor: checking `bitcoin.conf` and electrs `config.toml`,
//! showing what changes, and saving through the helper.

use std::net::IpAddr;
use std::path::{Path, PathBuf};

use mirian_helper::{ConfigFile, Request, Response, files};
use serde::Serialize;

use super::Tools;
use crate::node::conf::{BitcoinConf, parse_addr};
use crate::node::{Connection, Network};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Saving is refused.
    Error,
    /// Saving is allowed, but the user should know.
    Warning,
}

/// One finding. `code` is translated in the browser; `key` and `value` fill in its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub line: Option<usize>,
    pub severity: Severity,
    pub code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

impl Problem {
    fn error(line: Option<usize>, code: &'static str) -> Self {
        Self {
            line,
            severity: Severity::Error,
            code,
            key: None,
            value: None,
        }
    }

    fn warning(line: Option<usize>, code: &'static str) -> Self {
        Self {
            severity: Severity::Warning,
            ..Self::error(line, code)
        }
    }

    fn with_key(mut self, key: &str) -> Self {
        self.key = Some(key.to_owned());
        self
    }

    fn with_value(mut self, value: &str) -> Self {
        self.value = Some(value.chars().take(200).collect());
        self
    }
}

/// What the checks need to know about the node.
#[derive(Debug, Clone, Copy)]
pub struct Context {
    pub network: Network,
    pub electrs_used: bool,
}

const SECTIONS: &[&str] = &["main", "test", "testnet4", "signet", "regtest"];

/// Options that may appear more than once.
const MULTI: &[&str] = &[
    "addnode",
    "bind",
    "connect",
    "debug",
    "debugexclude",
    "deprecatedrpc",
    "externalip",
    "loglevel",
    "onlynet",
    "rpcallowip",
    "rpcauth",
    "rpcbind",
    "rpcwhitelist",
    "seednode",
    "uacomment",
    "wallet",
    "whitebind",
    "whitelist",
];

/// Checks `bitcoin.conf` line by line and as a whole.
pub fn lint_bitcoin(text: &str, ctx: Context) -> Vec<Problem> {
    let mut problems = Vec::new();
    if let Err(e) = files::check_content(ConfigFile::Bitcoin, text)
        && !matches!(e, files::ContentError::RpcPassword(_))
    {
        problems.push(Problem::error(None, "too_large"));
        return problems;
    }
    let mut section: Option<String> = None;
    let mut seen: Vec<(Option<String>, String)> = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let number = Some(index + 1);
        let line = raw.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[') {
            match name.strip_suffix(']').map(str::trim) {
                Some(name) if SECTIONS.contains(&name) => section = Some(name.to_owned()),
                Some(name) => {
                    problems.push(Problem::error(number, "unknown_section").with_value(name));
                    section = Some(name.to_owned());
                }
                None => problems.push(Problem::error(number, "syntax").with_value(line)),
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            problems.push(Problem::error(number, "syntax").with_value(line));
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if key.starts_with('-') {
            problems.push(Problem::error(number, "leading_dash").with_key(key));
            continue;
        }
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_')
        {
            problems.push(Problem::error(number, "syntax").with_value(line));
            continue;
        }
        let (entry_section, name) = match key.split_once('.') {
            Some((s, k)) => (Some(s.to_owned()), k),
            None => (section.clone(), key),
        };
        problems.extend(check_bitcoin_option(name, value, number));
        let multi = MULTI.contains(&name) || name.starts_with("zmqpub");
        let id = (entry_section, name.to_owned());
        if !multi && seen.contains(&id) {
            problems.push(Problem::warning(number, "duplicate").with_key(name));
        }
        seen.push(id);
    }

    let conf = BitcoinConf::parse(text);
    let network = conf.network().unwrap_or(Network::Main);
    if network != ctx.network {
        problems.push(Problem::warning(None, "network_changed").with_value(network.conf_name()));
    }
    if conf.flag(network, "server") == Some(false) {
        problems.push(Problem::error(line_of(text, "server"), "server_disabled"));
    }
    if ctx.electrs_used {
        if conf.flag(network, "rest") != Some(true) {
            problems.push(Problem::error(line_of(text, "rest"), "rest_disabled"));
        }
        if conf
            .get(network, "prune")
            .is_some_and(|v| v.parse::<u64>().map_or(true, |n| n > 0))
        {
            problems.push(Problem::error(
                line_of(text, "prune"),
                "pruned_with_electrs",
            ));
        }
    }
    problems
}

fn check_bitcoin_option(name: &str, value: &str, line: Option<usize>) -> Vec<Problem> {
    let mut problems = Vec::new();
    match name {
        "rpcpassword" => problems.push(Problem::error(line, "rpcpassword")),
        "rpcuser" => problems.push(Problem::warning(line, "rpcuser")),
        "rpcbind" => {
            if !is_loopback(value) {
                problems.push(Problem::error(line, "rpc_not_loopback").with_value(value));
            }
        }
        "rpcallowip" => {
            let host = value.split('/').next().unwrap_or(value);
            if !is_loopback(host) {
                problems.push(Problem::error(line, "rpcallowip").with_value(value));
            }
        }
        "upnp" | "natpmp" if is_true(value) => {
            problems.push(Problem::warning(line, "port_mapping").with_key(name));
        }
        _ => {}
    }
    problems
}

/// Keys electrs 0.12 reads from its configuration file.
const ELECTRS_KEYS: &[&str] = &[
    "auth",
    "auto_reindex",
    "cookie_file",
    "daemon_dir",
    "daemon_rpc_addr",
    "db_dir",
    "db_log_dir",
    "db_parallelism",
    "disable_electrum_rpc",
    "electrum_rpc_addr",
    "ignore_mempool",
    "index_lookup_limit",
    "jsonrpc_timeout_secs",
    "log_filters",
    "monitoring_addr",
    "network",
    "reindex_last_blocks",
    "server_banner",
    "skip_block_download_wait",
    "sync_once",
    "timestamp",
    "verbose",
    "wait_duration_secs",
];

/// Checks electrs `config.toml`.
pub fn lint_electrs(text: &str, ctx: Context) -> Vec<Problem> {
    if text.len() > files::MAX_CONFIG_BYTES {
        return vec![Problem::error(None, "too_large")];
    }
    let table = match toml::from_str::<toml::Table>(text) {
        Ok(table) => table,
        Err(e) => {
            let line = e
                .span()
                .map(|span| text[..span.start.min(text.len())].matches('\n').count() + 1);
            return vec![Problem::error(line, "toml_syntax").with_value(e.message())];
        }
    };
    let mut problems = Vec::new();
    for (key, value) in &table {
        let line = line_of(text, key);
        if !ELECTRS_KEYS.contains(&key.as_str()) {
            problems.push(Problem::warning(line, "unknown_key").with_key(key));
            continue;
        }
        match key.as_str() {
            "auth" => problems.push(Problem::warning(line, "electrs_auth")),
            "network" => {
                let name = value.as_str().unwrap_or_default();
                if Network::from_conf_name(name) != Some(ctx.network) {
                    problems.push(Problem::error(line, "network_mismatch").with_value(name));
                }
            }
            "electrum_rpc_addr" | "monitoring_addr" | "daemon_rpc_addr" => {
                match parse_addr(value.as_str()) {
                    None => problems.push(
                        Problem::error(line, "invalid_address")
                            .with_key(key)
                            .with_value(value.as_str().unwrap_or_default()),
                    ),
                    Some(addr) if key == "daemon_rpc_addr" && !addr.ip().is_loopback() => {
                        problems.push(
                            Problem::error(line, "rpc_not_loopback").with_value(&addr.to_string()),
                        );
                    }
                    Some(_) => {}
                }
            }
            _ => {}
        }
    }
    if !table.contains_key("network") && ctx.network != Network::Main {
        problems.push(Problem::error(None, "network_mismatch").with_value("bitcoin"));
    }
    problems
}

fn is_loopback(host: &str) -> bool {
    let host = host
        .rsplit_once(':')
        .filter(|(h, port)| port.parse::<u16>().is_ok() && !h.ends_with(':'))
        .map_or(host, |(h, _)| h);
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn is_true(value: &str) -> bool {
    !matches!(value, "0" | "" | "false")
}

/// First line (1-based) that sets `key`, also as `section.key`.
fn line_of(text: &str, key: &str) -> Option<usize> {
    text.lines()
        .position(|raw| {
            let line = raw.split('#').next().unwrap_or_default().trim();
            let name = line.split('=').next().unwrap_or_default().trim();
            name == key || name.rsplit_once('.').is_some_and(|(_, k)| k == key)
        })
        .map(|i| i + 1)
}

/// One line of a diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiffLine {
    /// `equal`, `insert` or `delete`.
    pub kind: &'static str,
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub text: String,
}

/// Changed lines with three lines of context, grouped into hunks.
pub fn diff(old: &str, new: &str) -> Vec<Vec<DiffLine>> {
    let diff = similar::TextDiff::from_lines(old, new);
    diff.grouped_ops(3)
        .iter()
        .map(|group| {
            group
                .iter()
                .flat_map(|op| diff.iter_changes(op))
                .map(|change| DiffLine {
                    kind: match change.tag() {
                        similar::ChangeTag::Equal => "equal",
                        similar::ChangeTag::Insert => "insert",
                        similar::ChangeTag::Delete => "delete",
                    },
                    old: change.old_index().map(|i| i + 1),
                    new: change.new_index().map(|i| i + 1),
                    text: change.value().trim_end_matches(['\n', '\r']).to_owned(),
                })
                .collect()
        })
        .collect()
}

/// How a configuration file can be saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Writer {
    /// Through `mirian-helper` (normal installation).
    Helper,
    /// The panel may write the file itself (development, or a node run by the same user).
    Direct,
    /// Read-only: the helper is not set up for this file and the panel cannot write it.
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub path: Option<PathBuf>,
    pub writer: Writer,
    /// The path to name in helper requests (`None`: the helper's own file).
    pub helper_path: Option<PathBuf>,
}

/// Finds the file the node uses and how it can be saved.
///
/// The path comes from the connection settings. The helper saves it when the
/// file is in its configuration or belongs to a running `bitcoind`/`electrs`;
/// otherwise the panel saves it itself if it may, or shows it read-only.
pub async fn locate(tools: &Tools, connection: &Connection, file: ConfigFile) -> Located {
    let wanted = match file {
        ConfigFile::Bitcoin => Some(connection.bitcoin_conf_path()),
        ConfigFile::Electrs => connection.electrs_conf.clone(),
    };
    if let Ok(Response::Paths {
        bitcoin_conf,
        electrs_conf,
        running,
    }) = mirian_helper::call(&tools.helper_socket, &Request::Paths).await
    {
        let configured = match file {
            ConfigFile::Bitcoin => bitcoin_conf,
            ConfigFile::Electrs => electrs_conf,
        };
        let running: Vec<PathBuf> = running
            .into_iter()
            .filter(|f| f.file == file)
            .map(|f| f.path)
            .collect();
        if let Some(choice) = choose(wanted.as_deref(), configured.as_deref(), &running) {
            return choice;
        }
    }
    let writer = match &wanted {
        Some(p) if writable(p) => Writer::Direct,
        _ => Writer::None,
    };
    Located {
        path: wanted,
        writer,
        helper_path: None,
    }
}

/// Picks the helper's way of saving, if it has one for this file.
fn choose(
    wanted: Option<&Path>,
    configured: Option<&Path>,
    running: &[PathBuf],
) -> Option<Located> {
    let helper = |path: &Path, explicit: bool| Located {
        path: Some(path.to_owned()),
        writer: Writer::Helper,
        helper_path: explicit.then(|| path.to_owned()),
    };
    match wanted {
        Some(wanted) if configured == Some(wanted) => Some(helper(wanted, false)),
        Some(wanted) if running.iter().any(|p| p == wanted) => Some(helper(wanted, true)),
        // The settings name a file the helper cannot vouch for (the node is
        // stopped, or uses another file): the panel decides on its own.
        Some(_) => None,
        // No electrs configuration in the settings: the running electrs' file,
        // else the helper's.
        None => match running {
            [only] => Some(helper(only, true)),
            _ => configured.map(|c| helper(c, false)),
        },
    }
}

/// Reads the located file: `Ok(None)` when it does not exist. Asks the helper
/// when the panel may not read the file itself.
///
/// # Errors
/// Fails when neither the panel nor the helper can read the file.
pub async fn read(
    tools: &Tools,
    located: &Located,
    file: ConfigFile,
) -> std::io::Result<Option<String>> {
    let Some(path) = &located.path else {
        return Ok(None);
    };
    match tokio::fs::read_to_string(path).await {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e)
            if e.kind() == std::io::ErrorKind::PermissionDenied
                && located.writer == Writer::Helper =>
        {
            let request = Request::ReadConfig {
                file,
                path: located.helper_path.clone(),
            };
            match mirian_helper::call(&tools.helper_socket, &request).await {
                Ok(Response::Config { content, .. }) => Ok(content),
                _ => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}

/// Reads `bitcoin.conf` of the connection for the panel's own use (warnings,
/// log paths): `None` when it cannot be read, an empty one when it does not exist.
pub async fn load_bitcoin_conf(tools: &Tools, connection: &Connection) -> Option<BitcoinConf> {
    let located = locate(tools, connection, ConfigFile::Bitcoin).await;
    read(tools, &located, ConfigFile::Bitcoin)
        .await
        .ok()
        .map(|text| BitcoinConf::parse(&text.unwrap_or_default()))
}

/// The panel can open the file for writing (without changing it).
fn writable(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
        && std::fs::OpenOptions::new().append(true).open(path).is_ok()
}

#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error("this file cannot be saved from the panel")]
    ReadOnly,
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Helper(String),
}

/// Saves new content with the located writer.
///
/// # Errors
/// Fails when the file is read-only for the panel or the write fails.
pub async fn save(
    tools: &Tools,
    located: &Located,
    file: ConfigFile,
    content: String,
) -> Result<(), SaveError> {
    match (located.writer, &located.path) {
        (Writer::Helper, _) => {
            let request = Request::WriteConfig {
                file,
                content,
                path: located.helper_path.clone(),
            };
            match mirian_helper::call(&tools.helper_socket, &request).await {
                Ok(Response::Written { .. }) => Ok(()),
                Ok(Response::Error { message, .. }) => Err(SaveError::Refused(message)),
                Ok(_) => Err(SaveError::Helper("unexpected answer".into())),
                Err(e) => Err(SaveError::Helper(e.to_string())),
            }
        }
        (Writer::Direct, Some(path)) => {
            files::check_content(file, &content).map_err(|e| SaveError::Refused(e.to_string()))?;
            let path = path.clone();
            tokio::task::spawn_blocking(move || files::write_atomically(&path, content.as_bytes()))
                .await
                .map_err(|_| SaveError::Helper("the write was interrupted".into()))?
                .map_err(|e| SaveError::Helper(e.to_string()))
        }
        _ => Err(SaveError::ReadOnly),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGTEST: Context = Context {
        network: Network::Regtest,
        electrs_used: true,
    };

    fn codes(problems: &[Problem]) -> Vec<(&'static str, Option<usize>)> {
        problems.iter().map(|p| (p.code, p.line)).collect()
    }

    #[test]
    fn edits_the_file_the_node_uses() {
        let p = PathBuf::from;
        let configured = p("/etc/bitcoin/bitcoin.conf");
        let real = p("/mnt/btc-node/bitcoin.conf");
        let located = |wanted: Option<&str>, running: &[PathBuf]| {
            choose(wanted.map(Path::new), Some(&configured), running)
                .map(|l| (l.path.unwrap(), l.helper_path))
        };
        // Installed by Mirian: the helper's own file.
        assert_eq!(
            located(Some("/etc/bitcoin/bitcoin.conf"), &[]),
            Some((configured.clone(), None))
        );
        // A node of its own: the file of the running bitcoind, named explicitly.
        assert_eq!(
            located(
                Some("/mnt/btc-node/bitcoin.conf"),
                std::slice::from_ref(&real)
            ),
            Some((real.clone(), Some(real.clone())))
        );
        // Stopped, or another file: the helper cannot vouch for it.
        assert_eq!(located(Some("/mnt/btc-node/bitcoin.conf"), &[]), None);
        // electrs without a file in the settings: the running one, else the helper's.
        assert_eq!(
            located(None, std::slice::from_ref(&real)),
            Some((real.clone(), Some(real)))
        );
        assert_eq!(located(None, &[]), Some((configured, None)));
    }

    #[test]
    fn a_good_config_has_no_problems() {
        let text = "regtest=1\nserver=1\nrest=1\n# comment\n[regtest]\nrpcport=18443\nrpcbind=127.0.0.1\nrpcallowip=127.0.0.1\n";
        assert_eq!(lint_bitcoin(text, REGTEST), vec![]);
    }

    #[test]
    fn finds_bitcoin_conf_problems() {
        let text = "regtest=1\nrest=1\nrpcpassword=x\n-txindex=1\n[regtst]\nrpcbind=0.0.0.0\nrpcallowip=192.168.1.0/24\nupnp=1\ndbcache=100\ndbcache=200\nfoo\n";
        assert_eq!(
            codes(&lint_bitcoin(text, REGTEST)),
            vec![
                ("rpcpassword", Some(3)),
                ("leading_dash", Some(4)),
                ("unknown_section", Some(5)),
                ("rpc_not_loopback", Some(6)),
                ("rpcallowip", Some(7)),
                ("port_mapping", Some(8)),
                ("duplicate", Some(10)),
                ("syntax", Some(11)),
            ]
        );
    }

    #[test]
    fn electrs_needs_rest_and_no_pruning() {
        let text = "regtest=1\nprune=550\nserver=0\n";
        assert_eq!(
            codes(&lint_bitcoin(text, REGTEST)),
            vec![
                ("server_disabled", Some(3)),
                ("rest_disabled", None),
                ("pruned_with_electrs", Some(2)),
            ]
        );
        let no_electrs = Context {
            electrs_used: false,
            ..REGTEST
        };
        assert_eq!(
            codes(&lint_bitcoin("regtest=1\nprune=550\n", no_electrs)),
            vec![]
        );
    }

    #[test]
    fn warns_when_the_network_changes() {
        let problems = lint_bitcoin("signet=1\nrest=1\n", REGTEST);
        assert_eq!(codes(&problems), vec![("network_changed", None)]);
        assert_eq!(problems[0].value.as_deref(), Some("signet"));
    }

    #[test]
    fn loopback_hosts() {
        for host in [
            "127.0.0.1",
            "127.0.0.1:8332",
            "::1",
            "[::1]:8332",
            "localhost",
        ] {
            assert!(is_loopback(host), "{host}");
        }
        for host in ["0.0.0.0", "192.168.1.5:8332", "::", "example.com"] {
            assert!(!is_loopback(host), "{host}");
        }
    }

    #[test]
    fn checks_electrs_config() {
        let good = "network = \"regtest\"\nelectrum_rpc_addr = \"0.0.0.0:60401\"\ndaemon_rpc_addr = \"127.0.0.1:18443\"\n";
        assert_eq!(lint_electrs(good, REGTEST), vec![]);

        let bad = "network = \"signet\"\nauth = \"u:p\"\ndaemon_rpc_addr = \"10.0.0.2:8332\"\nelectrum_rpc_addr = \"nope\"\nfoo = 1\n";
        assert_eq!(
            codes(&lint_electrs(bad, REGTEST)),
            vec![
                ("electrs_auth", Some(2)),
                ("rpc_not_loopback", Some(3)),
                ("invalid_address", Some(4)),
                ("unknown_key", Some(5)),
                ("network_mismatch", Some(1)),
            ]
        );

        let broken = lint_electrs("network = \n", REGTEST);
        assert_eq!(codes(&broken), vec![("toml_syntax", Some(1))]);
        assert_eq!(
            codes(&lint_electrs("", REGTEST)),
            vec![("network_mismatch", None)]
        );
    }

    #[test]
    fn diffs_lines_with_numbers() {
        let hunks = diff("a\nb\nc\n", "a\nB\nc\nd\n");
        assert_eq!(hunks.len(), 1);
        let kinds: Vec<_> = hunks[0]
            .iter()
            .map(|l| (l.kind, l.old, l.new, l.text.as_str()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("equal", Some(1), Some(1), "a"),
                ("delete", Some(2), None, "b"),
                ("insert", None, Some(2), "B"),
                ("equal", Some(3), Some(3), "c"),
                ("insert", None, Some(4), "d"),
            ]
        );
        assert_eq!(diff("same\n", "same\n"), Vec::<Vec<DiffLine>>::new());
    }

    #[tokio::test]
    async fn saves_directly_when_the_panel_may_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bitcoin.conf");
        std::fs::write(&path, "regtest=1\n").unwrap();
        let tools = Tools {
            helper_socket: dir.path().join("no-helper.sock"),
            ..Tools::default()
        };
        let connection = Connection {
            network: Network::Regtest,
            bitcoin_datadir: dir.path().to_owned(),
            rpc_port: None,
            cookie_file: None,
            electrs_addr: None,
            electrs_monitoring_addr: None,
            bitcoin_conf: None,
            electrs_conf: None,
        };
        let located = locate(&tools, &connection, ConfigFile::Bitcoin).await;
        assert_eq!(located.writer, Writer::Direct);
        assert_eq!(located.path.as_deref(), Some(path.as_path()));
        save(
            &tools,
            &located,
            ConfigFile::Bitcoin,
            "regtest=1\nrest=1\n".into(),
        )
        .await
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "regtest=1\nrest=1\n"
        );
        assert!(matches!(
            save(
                &tools,
                &located,
                ConfigFile::Bitcoin,
                "rpcpassword=x\n".into()
            )
            .await,
            Err(SaveError::Refused(_))
        ));

        let electrs = locate(&tools, &connection, ConfigFile::Electrs).await;
        assert_eq!(electrs.writer, Writer::None);
    }
}
