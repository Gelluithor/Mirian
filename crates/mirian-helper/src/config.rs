//! The helper's own configuration, `/etc/mirian/helper.toml`.
//!
//! It must be owned by root and writable only by root: it decides which files
//! the helper may replace, so whoever can edit it could make the helper write
//! anywhere.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::protocol::{ConfigFile, DEFAULT_SOCKET};

pub const DEFAULT_CONFIG: &str = "/etc/mirian/helper.toml";

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HelperConfig {
    /// The account the panel runs as; only it (and root) may use the socket.
    #[serde(default = "default_user")]
    pub panel_user: String,
    #[serde(default = "default_socket")]
    pub socket: PathBuf,
    pub bitcoin_conf: Option<PathBuf>,
    pub electrs_conf: Option<PathBuf>,
    /// Settings for installing nodes from the wizard.
    #[serde(default)]
    pub install: InstallConfig,
    /// Settings for remote access (Tailscale and Tor).
    #[serde(default)]
    pub remote: RemoteConfig,
    /// Where to look for running processes (tests use a stand-in).
    #[serde(default = "default_proc_dir")]
    pub proc_dir: PathBuf,
    /// The account database, for home directories (tests use a stand-in).
    #[serde(default = "default_passwd")]
    pub passwd: PathBuf,
}

/// What remote access may expose and how.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub struct RemoteConfig {
    /// The panel's local HTTPS port, the only panel port Tailscale and Tor
    /// forward to.
    pub panel_port: u16,
    /// electrs' Electrum port, offered as an onion service only.
    pub electrs_port: u16,
    pub tailscale: PathBuf,
    /// Tor's configuration directory (`torrc` and `torrc.d/`).
    pub tor_config_dir: PathBuf,
    /// Where Tor keeps the onion service keys.
    pub tor_data_dir: PathBuf,
    /// The systemd unit reloaded after a change.
    pub tor_service: String,
    /// Seconds to wait for Tor to create a new onion address.
    pub tor_wait_secs: u64,
}

impl Default for RemoteConfig {
    fn default() -> Self {
        Self {
            panel_port: 8443,
            electrs_port: 50001,
            tailscale: PathBuf::from("/usr/bin/tailscale"),
            tor_config_dir: PathBuf::from("/etc/tor"),
            tor_data_dir: PathBuf::from("/var/lib/tor"),
            tor_service: "tor".to_owned(),
            tor_wait_secs: 60,
        }
    }
}

/// How the helper installs Bitcoin Core and electrs.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub struct InstallConfig {
    /// Where the panel leaves downloaded releases. The helper copies them to
    /// its own `work_dir` before verifying, so the panel cannot swap a file
    /// after the check.
    pub downloads: PathBuf,
    /// The helper's own working directory (root only).
    pub work_dir: PathBuf,
    /// Where binaries are installed (`<prefix>/bitcoin`, `<prefix>/electrs`).
    pub prefix: PathBuf,
    /// Where systemd units are written.
    pub unit_dir: PathBuf,
    /// systemd's runtime directory; bitcoind keeps its RPC cookie in
    /// `<runtime_dir>/bitcoind/` (tests point it elsewhere).
    pub runtime_dir: PathBuf,
    /// Fewest builder signatures a Bitcoin Core release needs; the panel may
    /// ask for more, never for fewer.
    pub min_signatures: u8,
    /// `system` creates the `bitcoin` and `electrs` accounts and hands them
    /// their directories; `current` keeps everything owned by the helper's
    /// own user (for tests and development only).
    pub accounts: Accounts,
    /// Replaces the bundled Bitcoin Core builder keys (tests only).
    pub bitcoin_keys: Option<PathBuf>,
    /// Replaces the bundled Rust release key (tests only).
    pub rust_keys: Option<PathBuf>,
    /// Replaces the bundled Mirian release key (tests only).
    pub mirian_keys: Option<PathBuf>,
    /// Where the polkit rule of an archive installation lives.
    pub polkit_dir: PathBuf,
    /// Where Mirian's binaries are replaced on an update; by default the
    /// folder of the running helper (tests point it elsewhere).
    pub mirian_bin_dir: Option<PathBuf>,
    /// Programs the helper runs.
    pub commands: Commands,
}

impl Default for InstallConfig {
    fn default() -> Self {
        Self {
            downloads: PathBuf::from("/var/lib/mirian/downloads"),
            work_dir: PathBuf::from("/var/lib/mirian-helper"),
            prefix: PathBuf::from("/opt/mirian"),
            unit_dir: PathBuf::from("/etc/systemd/system"),
            runtime_dir: PathBuf::from("/run"),
            min_signatures: 3,
            accounts: Accounts::System,
            bitcoin_keys: None,
            rust_keys: None,
            mirian_keys: None,
            polkit_dir: PathBuf::from("/etc/polkit-1/rules.d"),
            mirian_bin_dir: None,
            commands: Commands::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Accounts {
    System,
    Current,
}

/// Absolute paths of the programs the helper runs.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub struct Commands {
    pub systemctl: PathBuf,
    pub useradd: PathBuf,
    pub groupadd: PathBuf,
    pub setpriv: PathBuf,
    pub apt_get: PathBuf,
    pub dnf: PathBuf,
    pub systemd_run: PathBuf,
    /// Asked whether a program belongs to a package (skipped when missing).
    pub dpkg_query: PathBuf,
    pub rpm: PathBuf,
}

impl Default for Commands {
    fn default() -> Self {
        Self {
            systemctl: PathBuf::from("/usr/bin/systemctl"),
            useradd: PathBuf::from("/usr/sbin/useradd"),
            groupadd: PathBuf::from("/usr/sbin/groupadd"),
            setpriv: PathBuf::from("/usr/bin/setpriv"),
            apt_get: PathBuf::from("/usr/bin/apt-get"),
            dnf: PathBuf::from("/usr/bin/dnf"),
            systemd_run: PathBuf::from("/usr/bin/systemd-run"),
            dpkg_query: PathBuf::from("/usr/bin/dpkg-query"),
            rpm: PathBuf::from("/usr/bin/rpm"),
        }
    }
}

fn default_user() -> String {
    "mirian".to_owned()
}

fn default_socket() -> PathBuf {
    PathBuf::from(DEFAULT_SOCKET)
}

fn default_proc_dir() -> PathBuf {
    PathBuf::from("/proc")
}

fn default_passwd() -> PathBuf {
    PathBuf::from("/etc/passwd")
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path} is invalid: {message}")]
    Invalid { path: PathBuf, message: String },
    #[error("{path} must be owned by root and not writable by others")]
    Permissions { path: PathBuf },
}

impl HelperConfig {
    pub fn parse(text: &str, path: &Path) -> Result<Self, ConfigError> {
        let config: Self = toml::from_str(text).map_err(|e| ConfigError::Invalid {
            path: path.to_owned(),
            message: e.message().to_owned(),
        })?;
        let install = &config.install;
        let commands = &install.commands;
        for file in [&config.bitcoin_conf, &config.electrs_conf]
            .into_iter()
            .flatten()
            .chain([&config.socket, &config.proc_dir, &config.passwd])
            .chain([
                &install.downloads,
                &install.work_dir,
                &install.prefix,
                &install.unit_dir,
            ])
            .chain(
                [
                    &install.bitcoin_keys,
                    &install.rust_keys,
                    &install.mirian_keys,
                    &install.mirian_bin_dir,
                ]
                .into_iter()
                .flatten(),
            )
            .chain([
                &commands.systemctl,
                &commands.useradd,
                &commands.groupadd,
                &commands.setpriv,
                &commands.apt_get,
                &commands.dnf,
                &commands.systemd_run,
                &install.polkit_dir,
            ])
        {
            if !file.is_absolute() || file.components().any(|c| c.as_os_str() == "..") {
                return Err(ConfigError::Invalid {
                    path: path.to_owned(),
                    message: format!("{} must be an absolute path", file.display()),
                });
            }
        }
        if install.min_signatures == 0 {
            return Err(ConfigError::Invalid {
                path: path.to_owned(),
                message: "install.min_signatures must be at least 1".to_owned(),
            });
        }
        Ok(config)
    }

    /// Loads the file; with `require_root` it must be owned by root and not
    /// writable by group or others.
    pub fn load(path: &Path, require_root: bool) -> Result<Self, ConfigError> {
        use std::os::unix::fs::MetadataExt;
        let read_error = |source| ConfigError::Read {
            path: path.to_owned(),
            source,
        };
        let meta = std::fs::symlink_metadata(path).map_err(read_error)?;
        if require_root && (meta.uid() != 0 || meta.mode() & 0o022 != 0 || !meta.is_file()) {
            return Err(ConfigError::Permissions {
                path: path.to_owned(),
            });
        }
        let text = std::fs::read_to_string(path).map_err(read_error)?;
        Self::parse(&text, path)
    }

    pub fn path_for(&self, file: ConfigFile) -> Option<&Path> {
        match file {
            ConfigFile::Bitcoin => self.bitcoin_conf.as_deref(),
            ConfigFile::Electrs => self.electrs_conf.as_deref(),
        }
    }
}

/// Finds a user's uid in `/etc/passwd`-formatted text.
pub fn uid_of(passwd: &str, user: &str) -> Option<u32> {
    field_of(passwd, user, 2)
}

/// Finds a group's gid in `/etc/group`-formatted text.
pub fn gid_of(group: &str, name: &str) -> Option<u32> {
    field_of(group, name, 2)
}

fn field_of(text: &str, name: &str, index: usize) -> Option<u32> {
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split(':').collect::<Vec<_>>())
        .find(|fields| fields.first() == Some(&name))
        .and_then(|fields| fields.get(index)?.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_full_config() {
        let config = HelperConfig::parse(
            "panel_user = \"mirian\"\nbitcoin_conf = \"/etc/bitcoin/bitcoin.conf\"\n",
            Path::new("helper.toml"),
        )
        .unwrap();
        assert_eq!(config.socket, PathBuf::from(DEFAULT_SOCKET));
        assert_eq!(
            config.path_for(ConfigFile::Bitcoin),
            Some(Path::new("/etc/bitcoin/bitcoin.conf"))
        );
        assert_eq!(config.path_for(ConfigFile::Electrs), None);
    }

    #[test]
    fn the_packaged_config_parses() {
        let text = include_str!("../../../packaging/helper.toml");
        let config = HelperConfig::parse(text, Path::new("helper.toml")).unwrap();
        assert_eq!(config.install, InstallConfig::default());
        assert!(config.electrs_conf.is_some());
    }

    #[test]
    fn install_settings_are_checked() {
        let path = Path::new("helper.toml");
        let config = HelperConfig::parse(
            "[install]\nprefix = \"/srv/opt\"\naccounts = \"current\"\n[install.commands]\nsystemctl = \"/bin/true\"\n",
            path,
        )
        .unwrap();
        assert_eq!(config.install.prefix, PathBuf::from("/srv/opt"));
        assert_eq!(config.install.accounts, Accounts::Current);
        assert_eq!(
            config.install.commands.systemctl,
            PathBuf::from("/bin/true")
        );
        assert!(HelperConfig::parse("[install]\nprefix = \"opt\"\n", path).is_err());
        assert!(HelperConfig::parse("[install]\nmin_signatures = 0\n", path).is_err());
        assert!(HelperConfig::parse("[install.commands]\nsh = \"/bin/sh\"\n", path).is_err());
    }

    #[test]
    fn rejects_relative_paths_and_unknown_keys() {
        let path = Path::new("helper.toml");
        assert!(HelperConfig::parse("bitcoin_conf = \"bitcoin.conf\"", path).is_err());
        assert!(HelperConfig::parse("bitcoin_conf = \"/etc/../root/x\"", path).is_err());
        assert!(HelperConfig::parse("run = \"/bin/sh\"", path).is_err());
    }

    #[test]
    fn looks_up_users_and_groups() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\n# comment\nmirian:x:995:991::/var/lib/mirian:/usr/sbin/nologin\n";
        assert_eq!(uid_of(passwd, "mirian"), Some(995));
        assert_eq!(uid_of(passwd, "root"), Some(0));
        assert_eq!(uid_of(passwd, "node"), None);
        assert_eq!(gid_of("mirian:x:991:\n", "mirian"), Some(991));
    }
}
