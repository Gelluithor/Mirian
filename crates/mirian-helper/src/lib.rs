//! `mirian-helper`: the only part of Mirian that runs as root.
//!
//! The panel talks to it over a local Unix socket. The helper checks the
//! caller's uid (only the panel's account and root are served) and performs
//! only the operations of the closed [`protocol::Request`] enum. Starting and
//! stopping services does not go through the helper: a polkit rule lets the
//! panel's account manage `bitcoind.service` and `electrs.service` directly.

#![allow(
    clippy::missing_errors_doc,
    reason = "an internal library shared by the panel and the helper"
)]

pub mod archive;
pub mod config;
pub mod discover;
pub mod external;
pub mod files;
pub mod install;
pub mod protocol;
pub mod remote;
pub mod server;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub mod units;
pub mod upgrade;
pub mod verify;

pub use protocol::{ClientError, ConfigFile, Request, Response, call};
