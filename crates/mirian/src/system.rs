//! Host metrics: CPU, memory, the disk holding the blockchain, temperature, uptime.

use std::path::{Path, PathBuf};

use serde::Serialize;
use sysinfo::{Components, CpuRefreshKind, Disks, MemoryRefreshKind, RefreshKind, System};

/// Host metrics at one moment.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SystemStatus {
    pub hostname: Option<String>,
    pub os: Option<String>,
    pub arch: String,
    pub cpus: usize,
    /// Average CPU use over the last interval, 0–100.
    pub cpu_percent: f32,
    pub load_average: [f64; 3],
    pub memory_total: u64,
    pub memory_used: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub disk: Option<DiskStatus>,
    /// Hottest CPU/SoC sensor in °C (e.g. Raspberry Pi `cpu_thermal`).
    pub temperature_c: Option<f32>,
    pub uptime_seconds: u64,
}

/// File system that holds the watched path.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct DiskStatus {
    pub path: PathBuf,
    pub mount_point: PathBuf,
    pub total: u64,
    pub available: u64,
    pub removable: bool,
    /// `ssd`, `hdd`, `sd` (SD card or eMMC) or `unknown`.
    pub kind: &'static str,
    /// Estimated seconds until full at the recent growth rate; filled in by the collector.
    pub full_in_seconds: Option<u64>,
}

/// Keeps sysinfo state between refreshes (CPU use needs two samples). Parts the platform
/// does not support are `None` and simply left out of the status.
#[derive(Debug)]
pub struct SystemProbe {
    system: Option<System>,
    disks: Option<Disks>,
    components: Option<Components>,
}

impl Default for SystemProbe {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemProbe {
    pub fn new() -> Self {
        let system = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::nothing().with_usage())
                .with_memory(MemoryRefreshKind::everything()),
        );
        if let Err(err) = &system {
            tracing::warn!(error = %err, "CPU and memory metrics are not available");
        }
        Self {
            system: system.ok(),
            disks: Disks::new_with_refreshed_list().ok(),
            components: Components::new_with_refreshed_list().ok(),
        }
    }

    /// Takes a new sample. `watch` is the path whose disk is reported (the blockchain).
    pub fn sample(&mut self, watch: &Path) -> SystemStatus {
        if let Some(disks) = self.disks.as_mut() {
            disks.refresh(true);
        }
        if let Some(components) = self.components.as_mut() {
            components.refresh(true);
        }
        let load = System::load_average().ok();
        let mut status = SystemStatus {
            hostname: System::host_name().ok(),
            os: System::long_os_version().ok(),
            arch: std::env::consts::ARCH.to_owned(),
            load_average: load.map_or([0.0; 3], |l| [l.one, l.five, l.fifteen]),
            disk: self.disk_for(watch),
            temperature_c: self.temperature(),
            uptime_seconds: System::uptime().unwrap_or_default(),
            ..SystemStatus::default()
        };
        if let Some(system) = self.system.as_mut() {
            system.refresh_cpu_usage();
            system.refresh_memory();
            status.cpus = system.cpus().len();
            status.cpu_percent = system.global_cpu_usage();
            status.memory_total = system.total_memory();
            status.memory_used = system.used_memory();
            status.swap_total = system.total_swap();
            status.swap_used = system.used_swap();
        }
        status
    }

    fn disk_for(&self, path: &Path) -> Option<DiskStatus> {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let disk = self
            .disks
            .as_deref()?
            .iter()
            .filter(|d| path.starts_with(d.mount_point()))
            .max_by_key(|d| d.mount_point().as_os_str().len())?;
        Some(DiskStatus {
            path,
            mount_point: disk.mount_point().to_path_buf(),
            total: disk.total_space(),
            available: disk.available_space(),
            removable: disk.is_removable(),
            kind: if disk.name().to_string_lossy().contains("mmcblk") {
                "sd"
            } else {
                match disk.kind() {
                    sysinfo::DiskKind::SSD => "ssd",
                    sysinfo::DiskKind::HDD => "hdd",
                    sysinfo::DiskKind::Unknown(_) => "unknown",
                }
            },
            full_in_seconds: None,
        })
    }

    fn temperature(&self) -> Option<f32> {
        let readings: Vec<(String, f32)> = self
            .components
            .as_deref()?
            .iter()
            .filter_map(|c| Some((c.label().to_lowercase(), c.temperature()?)))
            .filter(|(_, t)| t.is_finite() && *t > 0.0)
            .collect();
        let cpu_like = |label: &str| {
            ["cpu", "soc", "package", "core", "tctl", "tdie"]
                .iter()
                .any(|k| label.contains(k))
        };
        let preferred = readings
            .iter()
            .filter(|(l, _)| cpu_like(l))
            .map(|(_, t)| *t)
            .reduce(f32::max);
        preferred.or_else(|| readings.iter().map(|(_, t)| *t).reduce(f32::max))
    }
}

/// Established TCP connections whose local port is `port` (Linux only; `None` elsewhere).
pub fn established_connections(port: u16) -> Option<u32> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let mut total = 0;
    let mut any = false;
    for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        if let Ok(text) = std::fs::read_to_string(file) {
            any = true;
            total += count_established(&text, port);
        }
    }
    any.then_some(total)
}

/// Counts `/proc/net/tcp` rows in state `01` (ESTABLISHED) with the given local port.
pub fn count_established(table: &str, port: u16) -> u32 {
    let wanted = format!("{port:04X}");
    let count = table
        .lines()
        .skip(1)
        .filter(|line| {
            let mut fields = line.split_whitespace();
            let local = fields.nth(1);
            let state = fields.nth(1);
            state == Some("01")
                && local
                    .and_then(|l| l.rsplit_once(':'))
                    .is_some_and(|(_, p)| p.eq_ignore_ascii_case(&wanted))
        })
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TCP: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:EBF1 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1 1
   1: 0100007F:EBF1 0100007F:D2A4 01 00000000:00000000 00:00000000 00000000  1000        0 2 1
   2: 0100007F:EBF1 0100007F:D2A6 01 00000000:00000000 00:00000000 00000000  1000        0 3 1
   3: 0100007F:D2A4 0100007F:EBF1 01 00000000:00000000 00:00000000 00000000  1000        0 4 1
   4: 0100007F:EBF1 0100007F:D2A8 06 00000000:00000000 00:00000000 00000000  1000        0 5 1
";

    #[test]
    fn counts_established_server_side_connections() {
        // 0xEBF1 = 60401 (electrs regtest).
        assert_eq!(count_established(TCP, 60401), 2);
        assert_eq!(count_established(TCP, 50001), 0);
    }

    #[test]
    fn samples_this_machine() {
        let mut probe = SystemProbe::new();
        let status = probe.sample(Path::new("/"));
        assert!(status.cpus > 0);
        assert!(status.memory_total > 0);
        assert!(status.disk.is_some_and(|d| d.total > 0));
    }
}
