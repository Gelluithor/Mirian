//! Updates a Bitcoin Core or electrs that Mirian did not install: the binary
//! the running process was started from is replaced by a verified release
//! (the same checks as an installation), the old one is kept for going back,
//! and the systemd service that runs it restarts.
//!
//! The helper only touches the folder of a running `bitcoind` or `electrs`,
//! and only when that is safe:
//! - a binary owned by root is replaced by root only when its folder and every
//!   folder above it belong to root and nobody else may write to them;
//! - a binary owned by another account is replaced as that account, so a local
//!   user who starts a fake `bitcoind` can only overwrite their own files (with
//!   a verified release);
//! - a binary of a package (apt, dnf, snap, nix), of a container or of Mirian's
//!   own installation is never replaced: those have their own way of updating.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::HelperConfig;
use crate::install::{InstallError, check_version, io_error};
use crate::protocol::Software;

/// What the helper sees of a program it did not install.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct External {
    /// The binary the running program was started from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe: Option<PathBuf>,
    /// The systemd services that run it; restarted after an update.
    #[serde(default)]
    pub units: Vec<String>,
    /// Why the panel cannot update it, like `packaged` or `not_running`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The version kept from before the last update, for going back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
    /// Who signed the Bitcoin Core release just installed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signers: Vec<crate::verify::Signer>,
}

/// A program that may be updated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub exe: PathBuf,
    /// The owner of the binary; the helper replaces it as this account.
    pub owner: u32,
    pub units: Vec<String>,
}

impl Target {
    pub fn dir(&self) -> &Path {
        self.exe.parent().unwrap_or_else(|| Path::new("/"))
    }
}

/// Bitcoin Core programs replaced together with `bitcoind`, when they sit next
/// to it.
pub const BITCOIN_PROGRAMS: [&str; 5] = [
    "bitcoind",
    "bitcoin-cli",
    "bitcoin-tx",
    "bitcoin-util",
    "bitcoin-wallet",
];

#[must_use]
pub fn program(software: Software) -> &'static str {
    match software {
        Software::Bitcoin => "bitcoind",
        Software::Electrs => "electrs",
    }
}

fn refuse(code: &'static str, message: impl Into<String>) -> InstallError {
    InstallError::new(code, message)
}

/// What the panel shows: the binary, its services, a problem and the backup.
#[must_use]
pub fn info(config: &HelperConfig, software: Software) -> External {
    let previous = previous_version(config, software);
    match locate(config, software) {
        Ok(target) => External {
            exe: Some(target.exe),
            units: target.units,
            problem: None,
            previous,
            signers: Vec::new(),
        },
        Err(e) => External {
            problem: Some(e.code.to_owned()),
            previous,
            ..External::default()
        },
    }
}

/// Finds the binary of the running `software` and checks it may be replaced.
///
/// # Errors
/// Fails with a code the panel explains: `not_running`, `ambiguous`,
/// `restart_pending`, `container`, `managed`, `packaged`, `unsafe_location`.
pub fn locate(config: &HelperConfig, software: Software) -> Result<Target, InstallError> {
    let name = program(software);
    let proc_dir = &config.proc_dir;
    // A container has a root file system of its own; the helper's sandbox
    // (its own mount namespace) does not change which one it sees.
    let own_root = root_id(&proc_dir.join("self/root"));
    let mut exes: Vec<PathBuf> = Vec::new();
    let mut units: Vec<String> = Vec::new();
    let mut elsewhere = false;
    let mut deleted = false;
    for entry in fs::read_dir(proc_dir).into_iter().flatten().flatten() {
        if !entry
            .file_name()
            .to_string_lossy()
            .bytes()
            .all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let dir = entry.path();
        let Ok(exe) = fs::read_link(dir.join("exe")) else {
            continue;
        };
        let text = exe.to_string_lossy();
        let (path, was_deleted) = match text.strip_suffix(" (deleted)") {
            Some(path) => (PathBuf::from(path), true),
            None => (exe.clone(), false),
        };
        // Mirian's own node is updated the usual way.
        if path.file_name().and_then(|n| n.to_str()) != Some(name)
            || path.starts_with(&config.install.prefix)
        {
            continue;
        }
        if own_root.is_none() || root_id(&dir.join("root")) != own_root {
            elsewhere = true;
            continue;
        }
        deleted |= was_deleted;
        if !exes.contains(&path) {
            exes.push(path);
        }
        if let Some(unit) = fs::read_to_string(dir.join("cgroup"))
            .ok()
            .and_then(|c| system_unit(&c))
            && !units.contains(&unit)
        {
            units.push(unit);
        }
    }
    let exe = match exes.as_slice() {
        [] if elsewhere => {
            return Err(refuse(
                "container",
                format!("{name} runs in a container; update the container"),
            ));
        }
        [] => return Err(refuse("not_running", format!("{name} is not running"))),
        [one] => one.clone(),
        _ => {
            return Err(refuse(
                "ambiguous",
                format!("several {name} programs from different folders are running"),
            ));
        }
    };
    if deleted {
        return Err(refuse(
            "restart_pending",
            format!("{name} was replaced on disk but not restarted yet"),
        ));
    }
    check_location(config, &exe)?;
    let owner = fs::symlink_metadata(&exe)
        .map_err(io_error("reading the program"))?
        .uid();
    Ok(Target { exe, owner, units })
}

/// Device and inode of a process's root folder.
fn root_id(link: &Path) -> Option<(u64, u64)> {
    fs::metadata(link).ok().map(|m| (m.dev(), m.ino()))
}

/// The systemd system service of a process, from `/proc/<pid>/cgroup`.
pub(crate) fn system_unit(cgroup: &str) -> Option<String> {
    let path = cgroup.lines().find_map(|l| l.strip_prefix("0::"))?;
    let parts: Vec<&str> = path.trim().split('/').collect();
    // The innermost system service: under a nested systemd (a VM-like
    // container) the path is `/…/docker-….scope/system.slice/x.service`.
    let unit = parts
        .windows(2)
        .rev()
        .find(|pair| pair[0] == "system.slice" && pair[1].ends_with(".service"))
        .map(|pair| pair[1])?;
    let valid = unit.len() <= 128
        && unit
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.@:".contains(&b))
        && !unit.starts_with('-');
    (valid && unit.ends_with(".service")).then(|| unit.to_owned())
}

fn check_location(config: &HelperConfig, exe: &Path) -> Result<(), InstallError> {
    let shown = exe.display();
    if !exe.is_absolute() || exe.starts_with(&config.install.prefix) {
        return Err(refuse(
            "managed",
            format!("{shown} belongs to Mirian's own installation"),
        ));
    }
    if ["/snap", "/nix", "/var/lib/flatpak"]
        .iter()
        .any(|p| exe.starts_with(p))
        || owned_by_package(config, exe)
    {
        return Err(refuse(
            "packaged",
            format!("{shown} comes from a package; update it with the package manager"),
        ));
    }
    let meta = fs::symlink_metadata(exe).map_err(io_error("reading the program"))?;
    if !meta.file_type().is_file() {
        return Err(refuse(
            "unsafe_location",
            format!("{shown} is not a regular file"),
        ));
    }
    if meta.uid() == 0 {
        // Root replaces it: nobody else may be able to swap a folder on the way.
        for dir in exe.ancestors().skip(1) {
            let dir_meta = fs::symlink_metadata(dir).map_err(io_error("reading a folder"))?;
            let writable_by_others = dir_meta.mode() & 0o022 != 0;
            if !dir_meta.is_dir() || dir_meta.uid() != 0 || writable_by_others {
                return Err(refuse(
                    "unsafe_location",
                    format!(
                        "{} may be changed by other accounts, so root will not write there",
                        dir.display()
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// Whether dpkg or rpm lists the file as part of a package.
fn owned_by_package(config: &HelperConfig, exe: &Path) -> bool {
    let commands = &config.install.commands;
    [(&commands.dpkg_query, ["-S"]), (&commands.rpm, ["-qf"])]
        .into_iter()
        .filter(|(program, _)| program.is_file())
        .any(|(program, args)| {
            std::process::Command::new(program)
                .args(args)
                .arg(exe)
                .env_clear()
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        })
}

/// The helper's folder for `software`: `next/` holds the verified release,
/// `previous/` the files from before the last update.
pub fn work_dir(config: &HelperConfig, software: Software) -> PathBuf {
    config
        .install
        .work_dir
        .join("external")
        .join(program(software))
}

fn previous_version(config: &HelperConfig, software: Software) -> Option<String> {
    let text = fs::read_to_string(work_dir(config, software).join("previous/VERSION")).ok()?;
    let version = text.trim().to_owned();
    check_version(&version, 2..=3).is_ok().then_some(version)
}

/// A fresh, private folder.
pub fn fresh_dir(path: &Path) -> Result<(), InstallError> {
    if path.exists() {
        fs::remove_dir_all(path).map_err(io_error("clearing a folder"))?;
    }
    fs::create_dir_all(path).map_err(io_error("creating a folder"))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(io_error("setting permissions"))
}

/// The programs to replace: those of `software` that sit next to the binary
/// and belong to the same account.
#[must_use]
pub fn programs(software: Software, target: &Target) -> Vec<&'static str> {
    let list: &[&'static str] = match software {
        Software::Bitcoin => &BITCOIN_PROGRAMS,
        Software::Electrs => &["electrs"],
    };
    list.iter()
        .copied()
        .filter(|name| {
            fs::symlink_metadata(target.dir().join(name))
                .is_ok_and(|m| m.file_type().is_file() && m.uid() == target.owner)
        })
        .collect()
}

/// Copies the current programs to `previous/` with the version they are.
///
/// # Errors
/// Fails when a file cannot be copied.
pub fn back_up(
    config: &HelperConfig,
    software: Software,
    target: &Target,
    names: &[&str],
    version: Option<&str>,
) -> Result<(), InstallError> {
    let base = work_dir(config, software);
    let fresh = base.join("previous.new");
    fresh_dir(&fresh)?;
    for name in names {
        fs::copy(target.dir().join(name), fresh.join(name))
            .map_err(io_error("keeping the current version"))?;
    }
    let version = version
        .filter(|v| check_version(v, 2..=3).is_ok())
        .unwrap_or("unknown");
    fs::write(fresh.join("VERSION"), format!("{version}\n"))
        .map_err(io_error("keeping the current version"))?;
    let previous = base.join("previous");
    if previous.exists() {
        fs::remove_dir_all(&previous).map_err(io_error("removing an old backup"))?;
    }
    fs::rename(&fresh, &previous).map_err(io_error("keeping the current version"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_system_service_of_a_process() {
        assert_eq!(
            system_unit("0::/system.slice/bitcoind.service\n").as_deref(),
            Some("bitcoind.service")
        );
        assert_eq!(
            system_unit("0::/system.slice/electrs@main.service/sub\n").as_deref(),
            Some("electrs@main.service")
        );
        assert_eq!(
            system_unit("0::/user.slice/user-1000.slice/session-3.scope"),
            None
        );
        assert_eq!(system_unit("0::/system.slice/cron.timer"), None);
        assert_eq!(
            system_unit("0::/system.slice/docker-1a2b.scope/system.slice/own-bitcoind.service\n")
                .as_deref(),
            Some("own-bitcoind.service")
        );
        assert_eq!(system_unit("0::/system.slice/a;b.service"), None);
        assert_eq!(system_unit("1:name=systemd:/system.slice/x.service"), None);
    }
}
