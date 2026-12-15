//! Hardware checks and disk space estimates for the installation wizard.

use serde::{Deserialize, Serialize};

use crate::node::Network;
use crate::system::{DiskStatus, SystemProbe};

const GB: u64 = 1_000_000_000;

/// Size of the Bitcoin blockchain (blocks only, as reported by public charts).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ChainSize {
    pub bytes: u64,
    pub growth_per_year: u64,
    /// Unix seconds of the measurement.
    pub as_of: i64,
    /// Whether it was fetched online just now (otherwise a built-in estimate).
    pub online: bool,
}

/// Built-in mainnet figures for when the online lookup fails
/// (blockchain.info, 2026-12-15: 788 GB, about 70 GB a year).
pub const FALLBACK_MAINNET: ChainSize = ChainSize {
    bytes: 790 * GB,
    growth_per_year: 70 * GB,
    as_of: 1_797_292_800,
    online: false,
};

/// Parses the blockchain.info "blocks-size" chart (values in MB): the
/// latest size and the yearly growth extrapolated from the first point.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "sizes are checked to be positive and far below u64::MAX"
)]
pub fn parse_chain_size(json: &str) -> Option<ChainSize> {
    #[derive(Deserialize)]
    struct Point {
        x: i64,
        y: f64,
    }
    #[derive(Deserialize)]
    struct Chart {
        values: Vec<Point>,
    }
    let chart: Chart = serde_json::from_str(json).ok()?;
    let first = chart.values.first()?;
    let last = chart.values.last()?;
    if !(last.y.is_finite() && last.y > 0.0 && last.y < 1e8) {
        return None;
    }
    let days = (last.x - first.x) as f64 / 86_400.0;
    let growth_mb = if days >= 1.0 {
        ((last.y - first.y) / days * 365.0).clamp(0.0, 1e6)
    } else {
        0.0
    };
    Some(ChainSize {
        bytes: (last.y * 1e6) as u64,
        growth_per_year: (growth_mb * 1e6) as u64,
        as_of: last.x,
        online: true,
    })
}

/// Space a node needs, with a year of headroom for mainnet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SpaceNeeds {
    pub bitcoin_bytes: u64,
    pub electrs_bytes: u64,
    pub total_bytes: u64,
}

/// Estimates the space for `network`. `prune_gb` limits block storage
/// (electrs cannot run on a pruned node).
#[must_use]
pub fn space_needs(
    network: Network,
    chain: &ChainSize,
    prune_gb: Option<u32>,
    electrs: bool,
) -> SpaceNeeds {
    // Chain state and indexes come on top of the blocks.
    let (blocks, state, electrs_bytes) = match network {
        Network::Main => (
            chain.bytes + chain.growth_per_year,
            15 * GB,
            (chain.bytes + chain.growth_per_year) / 10,
        ),
        Network::Testnet4 => (60 * GB, 5 * GB, 7 * GB),
        Network::Signet => (25 * GB, 3 * GB, 3 * GB),
        Network::Regtest => (GB, 0, GB),
    };
    let bitcoin_bytes = match prune_gb {
        Some(prune) => (u64::from(prune) * GB).min(blocks) + state,
        None => blocks + state,
    };
    let electrs_bytes = if electrs && prune_gb.is_none() {
        electrs_bytes
    } else {
        0
    };
    SpaceNeeds {
        bitcoin_bytes,
        electrs_bytes,
        total_bytes: bitcoin_bytes + electrs_bytes,
    }
}

/// Something the wizard reports about the machine or the chosen directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    /// `error` stops the installation; `warning` only informs.
    pub severity: &'static str,
    pub code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl Issue {
    fn error(code: &'static str) -> Self {
        Self {
            severity: "error",
            code,
            message: None,
        }
    }

    fn warning(code: &'static str) -> Self {
        Self {
            severity: "warning",
            code,
            message: None,
        }
    }
}

/// What the wizard shows on the hardware and directory steps.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    pub arch: String,
    pub os: Option<String>,
    pub cpus: usize,
    pub memory_bytes: u64,
    pub disk: Option<DiskStatus>,
    pub chain: ChainSize,
    pub needs: SpaceNeeds,
    /// Rough minutes to build electrs on this machine.
    pub electrs_build_minutes: u32,
    pub issues: Vec<Issue>,
}

/// The wizard's choices that affect requirements.
#[derive(Debug, Clone, Deserialize)]
pub struct Choices {
    pub network: Network,
    pub base_dir: std::path::PathBuf,
    #[serde(default)]
    pub electrs: bool,
    #[serde(default)]
    pub prune_gb: Option<u32>,
}

/// Smallest prune target Bitcoin Core accepts, in GB (it takes MiB; 550 MiB minimum).
pub const MIN_PRUNE_GB: u32 = 1;

/// Rough electrs build time: about 32 core-minutes on a current x86 machine
/// and several times that on ARM boards, limited by memory per build job.
#[must_use]
pub fn build_minutes(arch: &str, cpus: usize, memory_bytes: u64) -> u32 {
    let core_minutes = if arch == "x86_64" { 32 } else { 180 };
    let by_memory = usize::try_from(memory_bytes / 1_610_612_736)
        .unwrap_or(1)
        .max(1);
    let jobs = cpus.clamp(1, 64).min(by_memory);
    let jobs = u32::try_from(jobs).unwrap_or(1);
    core_minutes / jobs + 5
}

/// Checks the machine and the chosen directory against the choices.
/// `path_check` is the helper's verdict on the directory (it knows where it
/// installs and which places services cannot use).
#[must_use]
pub fn evaluate(
    choices: &Choices,
    chain: &ChainSize,
    path_check: Result<(), String>,
    probe: &mut SystemProbe,
) -> Report {
    // The directory may not exist yet: measure the closest existing parent.
    let mut existing = choices.base_dir.as_path();
    while !existing.exists() {
        match existing.parent() {
            Some(parent) => existing = parent,
            None => break,
        }
    }
    let status = probe.sample(existing);
    let needs = space_needs(choices.network, chain, choices.prune_gb, choices.electrs);
    let mut issues = Vec::new();

    if !matches!(status.arch.as_str(), "x86_64" | "aarch64") {
        issues.push(Issue::error("arch_unsupported"));
    }
    if let Err(message) = path_check {
        issues.push(Issue {
            severity: "error",
            code: "path_invalid",
            message: Some(message),
        });
    }
    if choices.electrs && choices.prune_gb.is_some() {
        issues.push(Issue::error("prune_with_electrs"));
    }
    if choices.prune_gb.is_some_and(|p| p < MIN_PRUNE_GB) {
        issues.push(Issue::error("prune_too_small"));
    }
    if status.memory_total > 0 && status.memory_total < 1_500_000_000 {
        issues.push(Issue::warning("low_memory"));
    }
    match &status.disk {
        Some(disk) => {
            if disk.available < needs.total_bytes {
                issues.push(Issue::error("not_enough_space"));
            }
            match disk.kind {
                "sd" => issues.push(Issue::warning("sd_card")),
                "hdd" => issues.push(Issue::warning("hdd")),
                _ => {}
            }
        }
        None => issues.push(Issue::warning("disk_unknown")),
    }

    Report {
        electrs_build_minutes: build_minutes(&status.arch, status.cpus, status.memory_total),
        arch: status.arch,
        os: status.os,
        cpus: status.cpus,
        memory_bytes: status.memory_total,
        disk: status.disk,
        chain: *chain,
        needs,
        issues,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_chain_size_chart() {
        let json = r#"{"status":"ok","unit":"MB","values":[{"x":1796083200,"y":787065.29},{"x":1797292800,"y":789700.0}]}"#;
        let size = parse_chain_size(json).expect("parse");
        assert_eq!(size.bytes, 789_700_000_000);
        assert_eq!(size.as_of, 1_797_292_800);
        assert!(size.online);
        // 2635 MB in 14 days is about 68.7 GB a year.
        assert!((68 * GB..70 * GB).contains(&size.growth_per_year));
        assert_eq!(parse_chain_size("{}"), None);
        assert_eq!(parse_chain_size(r#"{"values":[]}"#), None);
        assert_eq!(parse_chain_size(r#"{"values":[{"x":1,"y":-5}]}"#), None);
    }

    #[test]
    fn mainnet_needs_room_for_a_year() {
        let needs = space_needs(Network::Main, &FALLBACK_MAINNET, None, true);
        assert_eq!(needs.bitcoin_bytes, 875 * GB);
        assert_eq!(needs.electrs_bytes, 86 * GB);
        assert_eq!(needs.total_bytes, 961 * GB);
    }

    #[test]
    fn pruning_shrinks_bitcoin_and_drops_electrs() {
        let needs = space_needs(Network::Main, &FALLBACK_MAINNET, Some(10), true);
        assert_eq!(needs.bitcoin_bytes, 25 * GB);
        assert_eq!(needs.electrs_bytes, 0);
    }

    #[test]
    fn small_networks_need_little() {
        let needs = space_needs(Network::Regtest, &FALLBACK_MAINNET, None, true);
        assert_eq!(needs.total_bytes, 2 * GB);
    }

    #[test]
    fn build_time_depends_on_the_machine() {
        assert_eq!(build_minutes("x86_64", 8, 16 * GB), 9);
        assert_eq!(build_minutes("aarch64", 4, 8 * GB), 50);
        // A 4-core board with 2 GB builds with one job.
        assert_eq!(build_minutes("aarch64", 4, 2 * GB), 185);
    }
}
