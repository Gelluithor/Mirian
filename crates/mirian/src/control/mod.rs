//! Operating the node: services, logs and configuration files.
//!
//! Services are started and stopped with `systemctl`; a polkit rule lets the
//! panel's account manage only `bitcoind.service` and `electrs.service`.
//! Configuration files are replaced through `mirian-helper`, which runs as
//! root, or directly when the panel may write them itself (development).

pub mod config;
pub mod handlers;
pub mod logs;
pub mod services;

use std::path::PathBuf;

/// External programs and sockets the panel uses to operate the node.
#[derive(Debug, Clone)]
pub struct Tools {
    pub systemctl: PathBuf,
    pub journalctl: PathBuf,
    pub helper_socket: PathBuf,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            systemctl: PathBuf::from("systemctl"),
            journalctl: PathBuf::from("journalctl"),
            helper_socket: PathBuf::from(mirian_helper::protocol::DEFAULT_SOCKET),
        }
    }
}

/// The services the panel may operate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Bitcoind,
    Electrs,
}

impl Service {
    pub const ALL: [Self; 2] = [Self::Bitcoind, Self::Electrs];

    /// The systemd unit; the polkit rule allows exactly these names.
    pub fn unit(self) -> &'static str {
        match self {
            Self::Bitcoind => "bitcoind.service",
            Self::Electrs => "electrs.service",
        }
    }

    /// Parses a path segment such as `bitcoind`.
    pub fn from_slug(slug: &str) -> Option<Self> {
        match slug {
            "bitcoind" => Some(Self::Bitcoind),
            "electrs" => Some(Self::Electrs),
            _ => None,
        }
    }
}
