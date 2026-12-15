//! Connection to the local Bitcoin Core and electrs: detection, clients and settings.

pub mod conf;
pub mod detect;
pub mod electrum;
pub mod handlers;
pub mod prometheus;
pub mod rpc;

use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use mirian_helper::ConfigFile;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

/// Bitcoin network. Development and tests use regtest or signet only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Network {
    Main,
    Testnet4,
    Signet,
    Regtest,
}

impl Network {
    pub const ALL: [Self; 4] = [Self::Main, Self::Testnet4, Self::Signet, Self::Regtest];

    /// Name used in `bitcoin.conf` sections and `chain=`.
    pub fn conf_name(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Testnet4 => "testnet4",
            Self::Signet => "signet",
            Self::Regtest => "regtest",
        }
    }

    /// Parses `chain=` values, section names and electrs network names.
    pub fn from_conf_name(name: &str) -> Option<Self> {
        match name.trim() {
            "main" | "mainnet" | "bitcoin" => Some(Self::Main),
            "testnet4" => Some(Self::Testnet4),
            "signet" => Some(Self::Signet),
            "regtest" => Some(Self::Regtest),
            _ => None,
        }
    }

    /// Network name as electrs spells it.
    pub fn electrs_name(self) -> &'static str {
        match self {
            Self::Main => "bitcoin",
            other => other.conf_name(),
        }
    }

    /// Subdirectory of the Bitcoin Core data directory that holds this network's files.
    pub fn subdir(self) -> Option<&'static str> {
        match self {
            Self::Main => None,
            Self::Testnet4 => Some("testnet4"),
            Self::Signet => Some("signet"),
            Self::Regtest => Some("regtest"),
        }
    }

    /// Default Bitcoin Core RPC port.
    pub fn default_rpc_port(self) -> u16 {
        match self {
            Self::Main => 8332,
            Self::Testnet4 => 48332,
            Self::Signet => 38332,
            Self::Regtest => 18443,
        }
    }

    /// Default electrs Electrum RPC port (electrs 0.12 `config.rs`).
    pub fn default_electrum_port(self) -> u16 {
        match self {
            Self::Main => 50001,
            Self::Testnet4 => 40001,
            Self::Signet => 60601,
            Self::Regtest => 60401,
        }
    }

    /// Default electrs Prometheus port.
    pub fn default_monitoring_port(self) -> u16 {
        match self {
            Self::Main => 4224,
            Self::Testnet4 => 44224,
            Self::Signet => 34224,
            Self::Regtest => 24224,
        }
    }
}

/// How the panel reaches the node. Stored in the `settings` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    pub network: Network,
    /// Bitcoin Core data directory (the one containing `bitcoin.conf` or the chain folders).
    pub bitcoin_datadir: PathBuf,
    /// RPC port on 127.0.0.1; `None` means the network default.
    #[serde(default)]
    pub rpc_port: Option<u16>,
    /// Cookie file; `None` means `<datadir>/<network>/.cookie`.
    #[serde(default)]
    pub cookie_file: Option<PathBuf>,
    /// electrs Electrum RPC address; `None` disables electrs monitoring.
    #[serde(default)]
    pub electrs_addr: Option<SocketAddr>,
    /// electrs Prometheus address; `None` skips metrics.
    #[serde(default)]
    pub electrs_monitoring_addr: Option<SocketAddr>,
    /// `bitcoin.conf`; `None` means `<datadir>/bitcoin.conf`.
    #[serde(default)]
    pub bitcoin_conf: Option<PathBuf>,
    /// electrs configuration file, if the panel should show and edit it.
    #[serde(default)]
    pub electrs_conf: Option<PathBuf>,
}

const CONNECTION_KEY: &str = "node.connection";

impl Connection {
    /// Port of the Bitcoin Core RPC on 127.0.0.1.
    pub fn rpc_port(&self) -> u16 {
        self.rpc_port
            .unwrap_or_else(|| self.network.default_rpc_port())
    }

    /// RPC endpoint. The host is always loopback: Bitcoin Core RPC never leaves this machine.
    pub fn rpc_addr(&self) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, self.rpc_port()))
    }

    /// Path of the RPC cookie file.
    pub fn cookie_path(&self) -> PathBuf {
        self.cookie_file
            .clone()
            .unwrap_or_else(|| default_cookie_path(&self.bitcoin_datadir, self.network))
    }

    /// A shell command that lets the panel read the RPC cookie: joins the panel's
    /// account to the group of the data directory, lets that group into the
    /// folders and read `bitcoin.conf`, and has Bitcoin Core write the cookie for
    /// the group. `None` when the folder's group cannot be found.
    pub fn cookie_access_fix(&self, panel_user: &str, groups: &str) -> Option<String> {
        use std::os::unix::fs::MetadataExt;
        let gid = std::fs::metadata(&self.bitcoin_datadir).ok()?.gid();
        let group = groups.lines().find_map(|line| {
            let fields: Vec<&str> = line.split(':').collect();
            (fields.len() >= 3 && fields[2].parse() == Ok(gid)).then(|| fields[0].to_owned())
        })?;
        if gid == 0
            || !group
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        {
            return None;
        }
        let quote = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', r"'\''"));
        let mut dirs = vec![self.bitcoin_datadir.clone()];
        if let Some(parent) = self.cookie_path().parent()
            && !dirs.iter().any(|d| d == parent)
        {
            dirs.push(parent.to_owned());
        }
        let dirs: Vec<String> = dirs.iter().map(|d| quote(d)).collect();
        let conf = quote(&self.bitcoin_conf_path());
        Some(format!(
            "sudo usermod -aG {group} {panel_user} && sudo chmod g+rx {dirs} && sudo chmod g+r {conf} \
             && {{ sudo grep -q '^rpccookieperms=' {conf} || sudo sed -i '1i rpccookieperms=group' {conf}; }} \
             && sudo systemctl restart {panel_user}",
            dirs = dirs.join(" ")
        ))
    }

    /// Path of `bitcoin.conf`.
    pub fn bitcoin_conf_path(&self) -> PathBuf {
        self.bitcoin_conf
            .clone()
            .unwrap_or_else(|| self.bitcoin_datadir.join("bitcoin.conf"))
    }

    /// Checks values a user could get wrong.
    ///
    /// # Errors
    /// Returns a machine-readable code and an English message.
    pub fn validate(&self) -> Result<(), (&'static str, &'static str)> {
        if !self.bitcoin_datadir.is_absolute() {
            return Err((
                "datadir_not_absolute",
                "The Bitcoin Core data directory must be an absolute path.",
            ));
        }
        if let Some(cookie) = &self.cookie_file
            && (!cookie.is_absolute() || cookie.file_name().is_none_or(|n| n != ".cookie"))
        {
            return Err((
                "cookie_invalid",
                "The cookie file must be an absolute path to a file named .cookie.",
            ));
        }
        if [&self.bitcoin_conf, &self.electrs_conf]
            .into_iter()
            .flatten()
            .any(|p| !p.is_absolute())
        {
            return Err((
                "conf_not_absolute",
                "Configuration files must be given as absolute paths.",
            ));
        }
        // The editor reads and may write these files, so they cannot point at anything else
        // the panel can reach (such as its own database).
        let fits = mirian_helper::discover::extension_fits;
        if self
            .bitcoin_conf
            .as_ref()
            .is_some_and(|p| !fits(ConfigFile::Bitcoin, p))
            || self
                .electrs_conf
                .as_ref()
                .is_some_and(|p| !fits(ConfigFile::Electrs, p))
        {
            return Err((
                "conf_extension",
                "bitcoin.conf must end in .conf and the electrs configuration in .toml or .conf.",
            ));
        }
        let ports = [
            self.rpc_port,
            self.electrs_addr.map(|a| a.port()),
            self.electrs_monitoring_addr.map(|a| a.port()),
        ];
        if ports.into_iter().flatten().any(|p| p == 0) {
            return Err(("port_invalid", "Ports must be between 1 and 65535."));
        }
        Ok(())
    }

    /// Loads the saved connection.
    ///
    /// # Errors
    /// Fails on database errors; an unreadable value is logged and treated as missing.
    pub async fn load(db: &SqlitePool) -> sqlx::Result<Option<Self>> {
        let value: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
            .bind(CONNECTION_KEY)
            .fetch_optional(db)
            .await?;
        Ok(value.and_then(|v| match serde_json::from_str(&v) {
            Ok(conn) => Some(conn),
            Err(err) => {
                tracing::warn!(error = %err, "ignoring unreadable node connection setting");
                None
            }
        }))
    }

    /// Saves the connection.
    ///
    /// # Errors
    /// Fails on database errors.
    pub async fn save(&self, db: &SqlitePool) -> anyhow::Result<()> {
        let value = serde_json::to_string(self)?;
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?, ?) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )
        .bind(CONNECTION_KEY)
        .bind(value)
        .execute(db)
        .await?;
        Ok(())
    }
}

/// `<datadir>[/<network>]/.cookie`.
pub fn default_cookie_path(datadir: &Path, network: Network) -> PathBuf {
    let mut path = datadir.to_path_buf();
    if let Some(sub) = network.subdir() {
        path.push(sub);
    }
    path.push(".cookie");
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Connection {
        Connection {
            network: Network::Regtest,
            bitcoin_datadir: PathBuf::from("/srv/bitcoin"),
            rpc_port: None,
            cookie_file: None,
            electrs_addr: None,
            electrs_monitoring_addr: None,
            bitcoin_conf: None,
            electrs_conf: None,
        }
    }

    #[test]
    fn cookie_access_fix_names_the_real_group_and_paths() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let datadir = dir.path().join("btc node");
        std::fs::create_dir_all(&datadir).unwrap();
        let gid = std::fs::metadata(&datadir).unwrap().gid();
        let conn = Connection {
            network: Network::Main,
            bitcoin_datadir: datadir.clone(),
            ..sample()
        };
        let groups = format!("nodes:x:{gid}:alice\n");
        let fix = conn.cookie_access_fix("mirian", &groups).unwrap();
        assert!(
            fix.starts_with("sudo usermod -aG nodes mirian && "),
            "{fix}"
        );
        assert!(
            fix.contains(&format!("chmod g+rx '{}'", datadir.display())),
            "{fix}"
        );
        assert!(
            fix.contains(&format!("'{}/bitcoin.conf'", datadir.display())),
            "{fix}"
        );
        assert!(fix.ends_with("sudo systemctl restart mirian"), "{fix}");
        // An unknown group (or root's) gives no command.
        assert_eq!(conn.cookie_access_fix("mirian", ""), None);
    }

    #[test]
    fn config_paths_must_be_config_files() {
        let mut conn = sample();
        conn.bitcoin_conf = Some(PathBuf::from("/etc/bitcoin/bitcoin.conf"));
        conn.electrs_conf = Some(PathBuf::from("/etc/electrs/config.toml"));
        assert_eq!(conn.validate(), Ok(()));
        // electrs reads TOML whatever the name; many guides call it electrs.conf.
        conn.electrs_conf = Some(PathBuf::from("/home/node/.electrs/electrs.conf"));
        assert_eq!(conn.validate(), Ok(()));
        conn.bitcoin_conf = Some(PathBuf::from("/var/lib/mirian/mirian.sqlite"));
        assert_eq!(conn.validate().map_err(|e| e.0), Err("conf_extension"));
        conn.bitcoin_conf = None;
        conn.electrs_conf = Some(PathBuf::from("/etc/shadow"));
        assert_eq!(conn.validate().map_err(|e| e.0), Err("conf_extension"));
        conn.electrs_conf = Some(PathBuf::from("config.toml"));
        assert_eq!(conn.validate().map_err(|e| e.0), Err("conf_not_absolute"));
    }

    #[test]
    fn defaults_follow_the_network() {
        let conn = sample();
        assert_eq!(conn.rpc_addr().to_string(), "127.0.0.1:18443");
        assert_eq!(
            conn.cookie_path(),
            PathBuf::from("/srv/bitcoin/regtest/.cookie")
        );
        let main = Connection {
            network: Network::Main,
            ..sample()
        };
        assert_eq!(main.cookie_path(), PathBuf::from("/srv/bitcoin/.cookie"));
    }

    #[test]
    fn validation_rejects_relative_paths_and_odd_cookies() {
        assert!(sample().validate().is_ok());
        let relative = Connection {
            bitcoin_datadir: PathBuf::from("bitcoin"),
            ..sample()
        };
        assert!(relative.validate().is_err());
        let not_cookie = Connection {
            cookie_file: Some(PathBuf::from("/etc/shadow")),
            ..sample()
        };
        assert_eq!(
            not_cookie.validate().map_err(|e| e.0),
            Err("cookie_invalid")
        );
        let zero = Connection {
            rpc_port: Some(0),
            ..sample()
        };
        assert_eq!(zero.validate().map_err(|e| e.0), Err("port_invalid"));
    }

    #[test]
    fn network_names_round_trip() {
        for net in Network::ALL {
            assert_eq!(Network::from_conf_name(net.conf_name()), Some(net));
            assert_eq!(Network::from_conf_name(net.electrs_name()), Some(net));
        }
    }
}
