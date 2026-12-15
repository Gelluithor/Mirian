//! What counts as a problem: the rules, their thresholds and how a snapshot of
//! the node turns into firing conditions.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::control::Service;
use crate::control::services::ServiceStatus;
use crate::install::updates::UpdatesView;
use crate::monitor::Snapshot;
use crate::node::Network;

/// Settings key of the rules.
pub const SETTINGS_KEY: &str = "alerts.rules";

/// Language of the messages sent out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    En,
    Cs,
}

/// Which alerts are on, with their thresholds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "one switch per rule")]
pub struct Rules {
    /// A service crashed (systemd marks it failed or restarts it).
    pub service_down: bool,
    /// The node is at least `behind_blocks` behind the best known header.
    pub node_behind: bool,
    pub behind_blocks: u32,
    /// No new block for `no_block_minutes` (blocks come every ten minutes on average).
    pub no_block: bool,
    pub no_block_minutes: u32,
    /// Less than `low_disk_percent` of the node's disk is free.
    pub low_disk: bool,
    pub low_disk_percent: u8,
    /// Fewer than `min_peers` connections.
    pub few_peers: bool,
    pub min_peers: u32,
    /// A new Bitcoin Core or electrs release.
    pub new_version: bool,
    /// A sign-in from a device or IP address not seen before.
    pub new_login: bool,
    pub language: Language,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            service_down: true,
            node_behind: true,
            behind_blocks: 6,
            no_block: true,
            no_block_minutes: 120,
            low_disk: true,
            low_disk_percent: 10,
            few_peers: true,
            min_peers: 4,
            new_version: true,
            new_login: true,
            language: Language::En,
        }
    }
}

impl Rules {
    /// Checks the thresholds.
    ///
    /// # Errors
    /// Returns a message for the first threshold out of range.
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(1..=1000).contains(&self.behind_blocks) {
            return Err("Blocks behind must be between 1 and 1000.");
        }
        if !(30..=1440).contains(&self.no_block_minutes) {
            return Err("Minutes without a block must be between 30 and 1440.");
        }
        if !(1..=50).contains(&self.low_disk_percent) {
            return Err("Free disk space must be between 1 and 50 %.");
        }
        if !(1..=100).contains(&self.min_peers) {
            return Err("Peers must be between 1 and 100.");
        }
        Ok(())
    }

    /// The saved rules, or the defaults.
    ///
    /// # Errors
    /// Fails when the database does.
    pub async fn load(db: &SqlitePool) -> sqlx::Result<Self> {
        let value: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
            .bind(SETTINGS_KEY)
            .fetch_optional(db)
            .await?;
        Ok(value
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default())
    }

    /// Stores the rules.
    ///
    /// # Errors
    /// Fails when the database does.
    pub async fn save(&self, db: &SqlitePool) -> sqlx::Result<()> {
        let value = serde_json::to_string(self).unwrap_or_default();
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?, ?) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )
        .bind(SETTINGS_KEY)
        .bind(value)
        .execute(db)
        .await?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Critical,
    Warning,
    Info,
}

impl Severity {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }

    #[must_use]
    pub fn parse(text: &str) -> Self {
        match text {
            "critical" => Self::Critical,
            "warning" => Self::Warning,
            _ => Self::Info,
        }
    }
}

/// A problem that holds right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    /// Rule and subject; an alert fires once per key until it clears.
    pub key: String,
    pub rule: &'static str,
    pub severity: Severity,
    /// How long it must hold before it fires (to ride out restarts and hiccups).
    pub hold: Duration,
    pub title: String,
    pub body: String,
}

/// What the rules look at.
#[derive(Debug, Clone, Copy)]
pub struct Inputs<'a> {
    pub snapshot: &'a Snapshot,
    /// systemd state of the services the node uses.
    pub services: &'a [ServiceStatus],
    pub updates: Option<&'a UpdatesView>,
    /// Unix seconds.
    pub now: i64,
}

pub(crate) fn pick(language: Language, en: String, cs: String) -> String {
    match language {
        Language::En => en,
        Language::Cs => cs,
    }
}

#[expect(clippy::cast_precision_loss, reason = "a rounded size for a message")]
fn gigabytes(language: Language, bytes: u64) -> String {
    let text = format!("{:.1} GB", bytes as f64 / 1e9);
    match language {
        Language::En => text,
        // Czech writes a decimal comma.
        Language::Cs => text.replace('.', ","),
    }
}

/// Whether a service crashed: systemd gave up on it or is restarting it. A
/// service stopped on purpose is `inactive` and does not count. Without
/// systemd (or without the unit) the node's own answer decides.
fn service_down(status: &ServiceStatus, snapshot: &Snapshot) -> bool {
    match status.state.as_str() {
        "failed" => true,
        "missing" | "unknown" => match status.service {
            Service::Bitcoind => snapshot
                .bitcoin
                .as_ref()
                .is_some_and(|b| b.state == "unreachable"),
            Service::Electrs => snapshot
                .electrs
                .as_ref()
                .is_some_and(|e| matches!(e.state, "unreachable" | "timeout")),
        },
        _ => status.sub_state.as_deref() == Some("auto-restart"),
    }
}

fn service_conditions(rules: &Rules, inputs: &Inputs<'_>, found: &mut Vec<Condition>) {
    let language = rules.language;
    for status in inputs.services {
        if !service_down(status, inputs.snapshot) {
            continue;
        }
        let name = match status.service {
            Service::Bitcoind => "Bitcoin Core",
            Service::Electrs => "electrs",
        };
        found.push(Condition {
            key: format!("service_down:{}", status.unit.trim_end_matches(".service")),
            rule: "service_down",
            severity: Severity::Critical,
            hold: Duration::from_mins(1),
            title: pick(
                language,
                format!("{name} is down"),
                format!("{name} neběží"),
            ),
            body: pick(
                language,
                format!(
                    "{} stopped unexpectedly (state: {}). Its log in Mirian shows why.",
                    status.unit, status.state
                ),
                format!(
                    "{} se neočekávaně zastavil (stav: {}). Proč, ukáže jeho log v Mirianu.",
                    status.unit, status.state
                ),
            ),
        });
    }
}

/// Rules about the node itself: only once it answers and is past the first sync.
fn node_conditions(rules: &Rules, inputs: &Inputs<'_>, found: &mut Vec<Condition>) {
    let language = rules.language;
    let snapshot = inputs.snapshot;
    let regtest = snapshot.network == Some(Network::Regtest);
    let Some(bitcoin) = snapshot
        .bitcoin
        .as_ref()
        .filter(|b| b.state == "ok" && b.initial_block_download == Some(false))
    else {
        return;
    };
    if rules.node_behind
        && let (Some(blocks), Some(headers)) = (bitcoin.blocks, bitcoin.headers)
        && headers.saturating_sub(blocks) >= u64::from(rules.behind_blocks)
    {
        let behind = headers - blocks;
        found.push(Condition {
            key: "node_behind".into(),
            rule: "node_behind",
            severity: Severity::Warning,
            hold: Duration::from_mins(10),
            title: pick(
                language,
                "The node is falling behind".into(),
                "Node zaostává".into(),
            ),
            body: pick(
                language,
                format!("It has {blocks} of {headers} known blocks ({behind} behind)."),
                format!("Má {blocks} z {headers} známých bloků ({behind} pozadu)."),
            ),
        });
    }
    if rules.no_block
        && !regtest
        && let Some(last) = bitcoin.last_block_time
    {
        let minutes = (inputs.now - last) / 60;
        if minutes >= i64::from(rules.no_block_minutes) {
            found.push(Condition {
                key: "no_block".into(),
                rule: "no_block",
                severity: Severity::Warning,
                hold: Duration::ZERO,
                title: pick(
                    language,
                    "No new block for a long time".into(),
                    "Dlouho žádný nový blok".into(),
                ),
                body: pick(
                    language,
                    format!(
                        "The last block is {minutes} minutes old. The network may be slow, \
                         or the node may have lost its connections."
                    ),
                    format!(
                        "Poslední blok je {minutes} minut starý. Síť může být pomalá, \
                         nebo node ztratil spojení."
                    ),
                ),
            });
        }
    }
    if rules.few_peers
        && !regtest
        && let Some(peers) = &bitcoin.peers
        && peers.total < rules.min_peers
    {
        found.push(Condition {
            key: "few_peers".into(),
            rule: "few_peers",
            severity: Severity::Warning,
            hold: Duration::from_mins(10),
            title: pick(language, "Few peers".into(), "Málo peerů".into()),
            body: pick(
                language,
                format!(
                    "The node has {} connections (the alert is below {}).",
                    peers.total, rules.min_peers
                ),
                format!(
                    "Node má {} spojení (upozornění je pod {}).",
                    peers.total, rules.min_peers
                ),
            ),
        });
    }
}

fn disk_conditions(rules: &Rules, inputs: &Inputs<'_>, found: &mut Vec<Condition>) {
    let language = rules.language;
    if let Some(disk) = &inputs.snapshot.system.disk
        && disk.total > 0
        && u128::from(disk.available) * 100
            < u128::from(disk.total) * u128::from(rules.low_disk_percent)
    {
        let (free, total) = (
            gigabytes(language, disk.available),
            gigabytes(language, disk.total),
        );
        let mount = disk.mount_point.display();
        found.push(Condition {
            key: "low_disk".into(),
            rule: "low_disk",
            severity: Severity::Warning,
            hold: Duration::ZERO,
            title: pick(
                language,
                "Disk almost full".into(),
                "Disk je skoro plný".into(),
            ),
            body: pick(
                language,
                format!("{free} free of {total} on {mount}."),
                format!("Volno {free} z {total} na {mount}."),
            ),
        });
    }
}

fn version_conditions(rules: &Rules, updates: &UpdatesView, found: &mut Vec<Condition>) {
    let language = rules.language;
    for (name, slug, program) in [
        ("Bitcoin Core", "bitcoin", &updates.bitcoin),
        ("electrs", "electrs", &updates.electrs),
    ] {
        let Some(latest) = program
            .latest
            .as_deref()
            .filter(|_| program.update_available)
        else {
            continue;
        };
        let how = if program.managed.is_some() {
            pick(
                language,
                "Update it in Mirian; the previous version stays for a rollback.".into(),
                "Aktualizuj v Mirianu; předchozí verze zůstane pro návrat.".into(),
            )
        } else {
            pick(
                language,
                "Update it the way it was installed.".into(),
                "Aktualizuj stejně, jak byl nainstalovaný.".into(),
            )
        };
        found.push(Condition {
            key: format!("new_version:{slug}:{latest}"),
            rule: "new_version",
            severity: Severity::Info,
            hold: Duration::ZERO,
            title: pick(
                language,
                format!("{name} {latest} is available"),
                format!("Je k dispozici {name} {latest}"),
            ),
            body: how,
        });
    }
}

/// The conditions that hold for `inputs` under `rules`.
#[must_use]
pub fn evaluate(rules: &Rules, inputs: &Inputs<'_>) -> Vec<Condition> {
    let mut found = Vec::new();
    if !inputs.snapshot.configured {
        return found;
    }
    if rules.service_down {
        service_conditions(rules, inputs, &mut found);
    }
    node_conditions(rules, inputs, &mut found);
    if rules.low_disk {
        disk_conditions(rules, inputs, &mut found);
    }
    if rules.new_version
        && let Some(updates) = inputs.updates
    {
        version_conditions(rules, updates, &mut found);
    }
    found
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::install::updates::ProgramUpdate;
    use crate::monitor::{BitcoinSnapshot, ElectrsSnapshot, PeerSummary};
    use crate::system::DiskStatus;

    const NOW: i64 = 1_800_000_000;
    const NONE: [&str; 0] = [];

    fn synced() -> Snapshot {
        let mut snapshot = Snapshot {
            configured: true,
            network: Some(Network::Main),
            bitcoin: Some(BitcoinSnapshot {
                state: "ok",
                blocks: Some(900_000),
                headers: Some(900_000),
                initial_block_download: Some(false),
                last_block_time: Some(NOW - 300),
                peers: Some(PeerSummary {
                    total: 10,
                    ..PeerSummary::default()
                }),
                ..BitcoinSnapshot::default()
            }),
            ..Snapshot::default()
        };
        snapshot.system.disk = Some(DiskStatus {
            path: PathBuf::from("/srv/node"),
            mount_point: PathBuf::from("/srv"),
            total: 2_000_000_000_000,
            available: 1_000_000_000_000,
            ..DiskStatus::default()
        });
        snapshot
    }

    fn status(service: Service, state: &str, sub: &str) -> ServiceStatus {
        ServiceStatus {
            service,
            unit: service.unit(),
            state: state.into(),
            sub_state: Some(sub.into()),
            since: None,
            main_pid: None,
            unit_file_state: Some("enabled".into()),
        }
    }

    fn keys(rules: &Rules, snapshot: &Snapshot, services: &[ServiceStatus]) -> Vec<String> {
        let inputs = Inputs {
            snapshot,
            services,
            updates: None,
            now: NOW,
        };
        evaluate(rules, &inputs)
            .into_iter()
            .map(|c| c.key)
            .collect()
    }

    #[test]
    fn a_healthy_node_raises_nothing() {
        let running = [
            status(Service::Bitcoind, "active", "running"),
            status(Service::Electrs, "active", "running"),
        ];
        assert_eq!(keys(&Rules::default(), &synced(), &running), NONE);
        // Nothing at all without a node.
        assert_eq!(
            keys(&Rules::default(), &Snapshot::default(), &running),
            NONE
        );
    }

    #[test]
    fn crashed_services_count_but_stopped_ones_do_not() {
        let rules = Rules::default();
        let snapshot = synced();
        let services = [
            status(Service::Bitcoind, "failed", "failed"),
            status(Service::Electrs, "activating", "auto-restart"),
        ];
        assert_eq!(
            keys(&rules, &snapshot, &services),
            ["service_down:bitcoind", "service_down:electrs"]
        );
        let stopped = [status(Service::Bitcoind, "inactive", "dead")];
        assert_eq!(keys(&rules, &snapshot, &stopped), NONE);

        // Without systemd the node's answer decides.
        let mut unreachable = synced();
        unreachable.electrs = Some(ElectrsSnapshot {
            state: "timeout",
            ..ElectrsSnapshot::default()
        });
        let unknown = [
            status(Service::Bitcoind, "unknown", ""),
            status(Service::Electrs, "missing", ""),
        ];
        assert_eq!(
            keys(&rules, &unreachable, &unknown),
            ["service_down:electrs"]
        );
        let off = Rules {
            service_down: false,
            ..Rules::default()
        };
        assert_eq!(keys(&off, &snapshot, &services), NONE);
    }

    #[test]
    fn thresholds_decide_node_alerts() {
        let mut snapshot = synced();
        if let Some(bitcoin) = &mut snapshot.bitcoin {
            bitcoin.headers = Some(900_010);
            bitcoin.last_block_time = Some(NOW - 3 * 3600);
            bitcoin.peers = Some(PeerSummary {
                total: 2,
                ..PeerSummary::default()
            });
        }
        if let Some(disk) = &mut snapshot.system.disk {
            disk.available = 100_000_000_000;
        }
        let rules = Rules::default();
        assert_eq!(
            keys(&rules, &snapshot, &[]),
            ["node_behind", "no_block", "few_peers", "low_disk"]
        );
        let relaxed = Rules {
            behind_blocks: 20,
            no_block_minutes: 240,
            min_peers: 2,
            low_disk_percent: 4,
            ..Rules::default()
        };
        assert_eq!(keys(&relaxed, &snapshot, &[]), NONE);

        // During the first sync only the disk counts; regtest has no block clock or peers.
        if let Some(bitcoin) = &mut snapshot.bitcoin {
            bitcoin.initial_block_download = Some(true);
        }
        assert_eq!(keys(&rules, &snapshot, &[]), ["low_disk"]);
        if let Some(bitcoin) = &mut snapshot.bitcoin {
            bitcoin.initial_block_download = Some(false);
            bitcoin.headers = bitcoin.blocks;
        }
        snapshot.network = Some(Network::Regtest);
        assert_eq!(keys(&rules, &snapshot, &[]), ["low_disk"]);
    }

    #[test]
    fn new_releases_are_announced_once_per_version() {
        let updates = UpdatesView {
            bitcoin: ProgramUpdate {
                running: Some("32.1.0".into()),
                managed: None,
                latest: Some("32.2".into()),
                update_available: true,
                external: None,
            },
            electrs: ProgramUpdate {
                running: Some("0.12.1".into()),
                managed: None,
                latest: Some("0.12.1".into()),
                update_available: false,
                external: None,
            },
            checked_at: Some(NOW),
        };
        let snapshot = synced();
        let inputs = Inputs {
            snapshot: &snapshot,
            services: &[],
            updates: Some(&updates),
            now: NOW,
        };
        let found = evaluate(&Rules::default(), &inputs);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key, "new_version:bitcoin:32.2");
        assert_eq!(found[0].severity, Severity::Info);
        assert_eq!(found[0].title, "Bitcoin Core 32.2 is available");
        assert!(found[0].body.contains("the way it was installed"));
    }

    #[test]
    fn messages_follow_the_language() {
        let services = [status(Service::Bitcoind, "failed", "failed")];
        let snapshot = synced();
        let inputs = Inputs {
            snapshot: &snapshot,
            services: &services,
            updates: None,
            now: NOW,
        };
        let english = evaluate(&Rules::default(), &inputs);
        assert_eq!(english[0].title, "Bitcoin Core is down");
        let czech = evaluate(
            &Rules {
                language: Language::Cs,
                ..Rules::default()
            },
            &inputs,
        );
        assert_eq!(czech[0].title, "Bitcoin Core neběží");
        assert_eq!(czech[0].severity, Severity::Critical);
    }

    #[test]
    fn czech_sizes_use_a_decimal_comma() {
        assert_eq!(gigabytes(Language::En, 4_800_000_000), "4.8 GB");
        assert_eq!(gigabytes(Language::Cs, 4_800_000_000), "4,8 GB");
    }

    #[test]
    fn thresholds_are_validated() {
        assert!(Rules::default().validate().is_ok());
        for bad in [
            Rules {
                behind_blocks: 0,
                ..Rules::default()
            },
            Rules {
                no_block_minutes: 5,
                ..Rules::default()
            },
            Rules {
                low_disk_percent: 90,
                ..Rules::default()
            },
            Rules {
                min_peers: 0,
                ..Rules::default()
            },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
        // Unknown fields are refused, missing ones take defaults.
        assert!(serde_json::from_str::<Rules>(r#"{"bogus":1}"#).is_err());
        let partial: Rules = serde_json::from_str(r#"{"min_peers":8}"#).expect("parse");
        assert_eq!(partial.min_peers, 8);
        assert!(partial.service_down);
    }
}
