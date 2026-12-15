//! The installation wizard: from a clean server to a running node.
//!
//! The panel checks the machine, downloads releases into its own data
//! directory and generates configuration; everything that needs root
//! (verifying and installing binaries, accounts, units, starting services)
//! goes through mirian-helper.

pub mod download;
pub mod generate;
pub mod handlers;
pub mod job;
pub mod requirements;
pub mod updates;

pub use job::Installer;
