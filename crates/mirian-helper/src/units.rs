//! systemd units for the nodes Mirian installs.
//!
//! The helper renders them itself from fixed templates: the panel sends only
//! validated paths, never unit text, because a unit file is code run as root.
//! The Bitcoin Core unit follows `contrib/init/bitcoind.service` from the
//! Bitcoin Core repository with stricter sandboxing.

use std::path::Path;

/// Where bitcoind puts its RPC cookie: `<runtime>/bitcoind` (normally
/// `/run/bitcoind`) is created by systemd (`RuntimeDirectory`) with mode 0710,
/// so the `bitcoin` group (electrs and the panel) can reach the
/// group-readable cookie but not list the directory.
#[must_use]
pub fn cookie_file(runtime_dir: &Path) -> std::path::PathBuf {
    runtime_dir.join("bitcoind/bitcoind.cookie")
}

/// Sandboxing shared by both services.
const HARDENING: &str = "\
# Sandboxing
NoNewPrivileges=true
PrivateTmp=true
PrivateDevices=true
ProtectSystem=strict
ProtectHome=true
ProtectClock=true
ProtectHostname=true
ProtectKernelLogs=true
ProtectKernelModules=true
ProtectKernelTunables=true
ProtectControlGroups=true
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
RestrictNamespaces=true
RestrictRealtime=true
RestrictSUIDSGID=true
LockPersonality=true
MemoryDenyWriteExecute=true
SystemCallArchitectures=native
SystemCallFilter=@system-service
CapabilityBoundingSet=
";

/// `bitcoind.service` for a binary in `bin_dir` with the given config file
/// and data directory.
#[must_use]
pub fn bitcoind(bin_dir: &Path, conf: &Path, datadir: &Path) -> String {
    format!(
        "\
# Installed by Mirian. Changes here are overwritten when Mirian
# reinstalls Bitcoin Core; put settings in {conf} instead.
[Unit]
Description=Bitcoin daemon
Documentation=https://github.com/bitcoin/bitcoin/blob/master/doc/init.md
After=network-online.target
Wants=network-online.target

[Service]
ExecStart={bin}/bitcoind -conf={conf} -datadir={datadir} \\
                         -startupnotify='systemd-notify --ready' \\
                         -shutdownnotify='systemd-notify --stopping'
Type=notify
NotifyAccess=all
Restart=on-failure
TimeoutStartSec=infinity
TimeoutStopSec=600

User=bitcoin
Group=bitcoin
RuntimeDirectory=bitcoind
RuntimeDirectoryMode=0710
ReadWritePaths={datadir}

{HARDENING}
[Install]
WantedBy=multi-user.target
",
        bin = bin_dir.display(),
        conf = conf.display(),
        datadir = datadir.display(),
    )
}

/// `electrs.service` for a binary in `bin_dir`, its config file and database
/// directory.
#[must_use]
pub fn electrs(bin_dir: &Path, conf: &Path, db_dir: &Path) -> String {
    format!(
        "\
# Installed by Mirian. Changes here are overwritten when Mirian
# reinstalls electrs; put settings in {conf} instead.
[Unit]
Description=Electrum server in Rust
Documentation=https://github.com/romanz/electrs
After=bitcoind.service
Wants=bitcoind.service

[Service]
ExecStart={bin}/electrs --conf {conf}
Type=simple
Restart=on-failure
RestartSec=60
TimeoutStopSec=300

User=electrs
Group=electrs
# Reads the RPC cookie in /run/bitcoind.
SupplementaryGroups=bitcoin
ReadWritePaths={db_dir}

{HARDENING}
[Install]
WantedBy=multi-user.target
",
        bin = bin_dir.display(),
        conf = conf.display(),
        db_dir = db_dir.display(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitcoind_unit_points_at_the_installed_paths() {
        let unit = bitcoind(
            Path::new("/opt/mirian/bitcoin/bin"),
            Path::new("/etc/bitcoin/bitcoin.conf"),
            Path::new("/srv/node/bitcoin"),
        );
        assert!(unit.contains(
            "ExecStart=/opt/mirian/bitcoin/bin/bitcoind -conf=/etc/bitcoin/bitcoin.conf -datadir=/srv/node/bitcoin \\"
        ));
        assert!(unit.contains("User=bitcoin\n"));
        assert!(unit.contains("ReadWritePaths=/srv/node/bitcoin\n"));
        assert!(unit.contains("ProtectSystem=strict\n"));
        assert!(unit.contains("RuntimeDirectoryMode=0710\n"));
    }

    #[test]
    fn electrs_unit_can_read_the_cookie() {
        let unit = electrs(
            Path::new("/opt/mirian/electrs/bin"),
            Path::new("/etc/electrs/config.toml"),
            Path::new("/srv/node/electrs"),
        );
        assert!(unit.contains(
            "ExecStart=/opt/mirian/electrs/bin/electrs --conf /etc/electrs/config.toml\n"
        ));
        assert!(unit.contains("SupplementaryGroups=bitcoin\n"));
        assert!(unit.contains("ReadWritePaths=/srv/node/electrs\n"));
    }
}
