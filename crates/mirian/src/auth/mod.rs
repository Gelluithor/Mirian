//! Authentication: first-run setup, passwords, sessions and login throttling.

pub mod devices;
pub mod handlers;
pub mod password;
pub mod rate_limit;
pub mod session;
pub mod setup;
pub mod totp;

use std::time::Duration;

/// Session lifetime; extended on activity.
pub const SESSION_TTL: Duration = Duration::from_hours(7 * 24);
/// Dangerous actions require a password confirmation newer than this.
pub const REAUTH_WINDOW: Duration = Duration::from_mins(10);
