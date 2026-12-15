//! Updating Mirian itself from the panel.
//!
//! The panel downloads a release into its downloads folder; the helper copies
//! it, checks `SHA256SUMS.asc` against the pinned Mirian release key and the
//! file against `SHA256SUMS`, and installs it the way Mirian was installed:
//!
//! - from the archive (`install.sh`, binaries next to the running helper): the
//!   binaries are replaced by rename, the systemd units and the polkit rule are
//!   refreshed, then both services restart;
//! - from a `.deb` or `.rpm` (binaries in `/usr/bin`): the package manager
//!   installs the new package in a transient systemd unit, outside the helper's
//!   own service, because the package restarts the helper while it installs.
//!
//! Only a newer version is installed, so an old signed release cannot be
//! pushed back onto a machine.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::archive;
use crate::config::HelperConfig;
use crate::install::{
    InstallError, Reporter, check_version, copy_with_progress, io_error, keyring, machine, run,
    staging, version_key,
};
use crate::protocol::Response;
use crate::verify::{self, Keyring};

/// How this copy of Mirian was installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layout {
    /// The release archive, with the binaries in `bin_dir`.
    Archive {
        bin_dir: PathBuf,
    },
    Deb,
    Rpm,
}

impl Layout {
    /// Decides from where the running helper lives: packages put it in `/usr/bin`.
    #[must_use]
    pub fn detect(exe: &Path) -> Self {
        let bin_dir = exe.parent().unwrap_or(Path::new("/usr/local/bin"));
        if bin_dir == Path::new("/usr/bin") {
            if Path::new("/usr/bin/dpkg").exists() {
                Self::Deb
            } else {
                Self::Rpm
            }
        } else {
            Self::Archive {
                bin_dir: bin_dir.to_owned(),
            }
        }
    }

    /// The release file to download for `version`.
    pub fn artifact(&self, version: &str) -> Result<String, InstallError> {
        let machine = machine()?;
        Ok(match self {
            Self::Archive { .. } => {
                format!("mirian-v{version}-{machine}-unknown-linux-musl.tar.gz")
            }
            Self::Deb => {
                let arch = if machine == "x86_64" {
                    "amd64"
                } else {
                    "arm64"
                };
                format!("mirian_{version}_{arch}.deb")
            }
            Self::Rpm => format!("mirian-{version}-1.{machine}.rpm"),
        })
    }
}

/// Where the panel leaves the files of `version`.
#[must_use]
pub fn download_dir(downloads: &Path, version: &str) -> PathBuf {
    downloads.join(format!("mirian-{version}"))
}

/// Verifies and installs Mirian `version`. On success both services are about
/// to restart (an archive installation restarts them right after answering; a
/// package restarts them itself, possibly before the answer arrives).
pub async fn upgrade(
    config: &HelperConfig,
    layout: Layout,
    version: &str,
    reporter: &Reporter,
) -> Result<Response, InstallError> {
    check_version(version, 3..=3)?;
    let current = env!("CARGO_PKG_VERSION");
    if version_key(version) <= version_key(current) {
        return Err(InstallError::new(
            "not_newer",
            format!("{version} is not newer than the installed {current}"),
        ));
    }
    let install = config.install.clone();
    let artifact = layout.artifact(version)?;
    let staged = {
        let artifact = artifact.clone();
        let version = version.to_owned();
        let reporter = reporter.clone();
        tokio::task::spawn_blocking(move || {
            stage_and_verify(&install, &version, &artifact, &reporter)
        })
        .await
        .map_err(|_| InstallError::new("interrupted", "the update was interrupted"))??
    };

    reporter.report("install", 0, 0, None);
    match &layout {
        Layout::Archive { bin_dir } => {
            let (stage, bin_dir) = (staged.clone(), bin_dir.clone());
            let install = config.install.clone();
            let name = artifact.trim_end_matches(".tar.gz").to_owned();
            tokio::task::spawn_blocking(move || install_archive(&install, &stage, &name, &bin_dir))
                .await
                .map_err(|_| InstallError::new("interrupted", "the update was interrupted"))??;
            run(
                &config.install.commands.systemctl,
                &["daemon-reload"],
                "reloading systemd",
            )
            .await?;
            let _ = fs::remove_dir_all(&staged);
            restart_soon(config.install.commands.systemctl.clone());
        }
        Layout::Deb | Layout::Rpm => {
            let package = staged.join(&artifact);
            let package = package.to_string_lossy();
            let commands = &config.install.commands;
            let (manager, args): (&Path, Vec<&str>) = if layout == Layout::Deb {
                (
                    &commands.apt_get,
                    vec![
                        "install",
                        "-y",
                        "-o",
                        "Dpkg::Options::=--force-confdef",
                        "-o",
                        "Dpkg::Options::=--force-confold",
                        &package,
                    ],
                )
            } else {
                (&commands.dnf, vec!["install", "-y", &package])
            };
            let manager = manager.to_string_lossy();
            let mut command = vec![
                "--wait",
                "--collect",
                "--quiet",
                "--unit",
                "mirian-upgrade",
                "--setenv",
                "DEBIAN_FRONTEND=noninteractive",
                "--",
                &manager,
            ];
            command.extend(args);
            // The package restarts mirian-helper.service while it installs; in a
            // unit of its own the package manager keeps running when that happens.
            run(&commands.systemd_run, &command, "installing the package").await?;
            let _ = fs::remove_dir_all(&staged);
        }
    }
    Ok(Response::Done)
}

/// Copies the downloads into a root-only staging folder and verifies them.
fn stage_and_verify(
    install: &crate::config::InstallConfig,
    version: &str,
    artifact: &str,
    reporter: &Reporter,
) -> Result<PathBuf, InstallError> {
    let source = download_dir(&install.downloads, version);
    let stage = staging(install, &format!("mirian-{version}"))?;
    for name in ["SHA256SUMS", "SHA256SUMS.asc", artifact] {
        copy_with_progress(&source.join(name), &stage.join(name), reporter)?;
    }
    reporter.report("verify", 0, 0, None);
    let sums = fs::read(stage.join("SHA256SUMS")).map_err(io_error("reading SHA256SUMS"))?;
    let signature = fs::read_to_string(stage.join("SHA256SUMS.asc"))
        .map_err(io_error("reading SHA256SUMS.asc"))?;
    let keys = keyring(install.mirian_keys.as_deref(), Keyring::mirian)?;
    keys.require(&sums, &signature, 1)?;
    let entries = verify::parse_sums(&String::from_utf8_lossy(&sums))?;
    let expected = verify::listed_hash(&entries, artifact)?;
    verify::check_hash(&stage.join(artifact), &expected)?;
    tracing::info!(version, artifact, "Mirian release verified");
    Ok(stage)
}

/// Installs a verified release archive: binaries by rename, so the running
/// ones are never overwritten in place; units and the polkit rule refreshed
/// where an earlier installation put them.
fn install_archive(
    install: &crate::config::InstallConfig,
    stage: &Path,
    name: &str,
    bin_dir: &Path,
) -> Result<(), InstallError> {
    let unpacked = stage.join("unpacked");
    let files = [
        (
            "mirian",
            bin_dir.join(".mirian.new"),
            bin_dir.join("mirian"),
            0o755,
        ),
        (
            "mirian-helper",
            bin_dir.join(".mirian-helper.new"),
            bin_dir.join("mirian-helper"),
            0o755,
        ),
        (
            "packaging/systemd/mirian.service",
            unpacked.join("mirian.service"),
            install.unit_dir.join("mirian.service"),
            0o644,
        ),
        (
            "packaging/systemd/mirian-helper.service",
            unpacked.join("mirian-helper.service"),
            install.unit_dir.join("mirian-helper.service"),
            0o644,
        ),
        (
            "packaging/polkit/50-mirian.rules",
            unpacked.join("50-mirian.rules"),
            install.polkit_dir.join("50-mirian.rules"),
            0o644,
        ),
    ];
    fs::create_dir_all(&unpacked).map_err(io_error("unpacking the release"))?;
    let inner: Vec<(String, PathBuf)> = files
        .iter()
        .map(|(file, temp, _, _)| (format!("{name}/{file}"), temp.clone()))
        .collect();
    let wanted: Vec<(&str, PathBuf)> = inner.iter().map(|(n, p)| (n.as_str(), p.clone())).collect();
    archive::extract_files(&stage.join(format!("{name}.tar.gz")), &wanted)?;
    for (_, temp, target, mode) in &files {
        // Units and the rule only where the installation put them; binaries always.
        let parent_exists = target.parent().is_some_and(Path::is_dir);
        if *mode == 0o644 && !parent_exists {
            continue;
        }
        fs::set_permissions(temp, fs::Permissions::from_mode(*mode))
            .map_err(io_error("setting permissions"))?;
        if *mode == 0o644 {
            fs::copy(temp, target.with_extension("mirian-new"))
                .map_err(io_error("installing a unit"))?;
            fs::rename(target.with_extension("mirian-new"), target)
                .map_err(io_error("installing a unit"))?;
        } else {
            fs::rename(temp, target).map_err(io_error("replacing a binary"))?;
        }
    }
    tracing::info!(dir = %bin_dir.display(), "Mirian binaries replaced");
    Ok(())
}

/// Restarts both services a moment from now, after the answer went out.
fn restart_soon(systemctl: PathBuf) {
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        if let Err(e) = run(
            &systemctl,
            &[
                "--no-block",
                "restart",
                "mirian-helper.service",
                "mirian.service",
            ],
            "restarting Mirian",
        )
        .await
        {
            tracing::warn!(error = %e, "restarting after the update failed");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_key_is_the_pinned_one() {
        let keys = Keyring::mirian().unwrap();
        assert_eq!(keys.len(), 1);
        // Signed with gpg exactly like the release workflow signs SHA256SUMS.
        let data = include_bytes!("../keys/testdata/key-check.txt");
        let signature = include_str!("../keys/testdata/key-check.txt.asc");
        assert_eq!(keys.require(data, signature, 1).unwrap().len(), 1);
        assert!(keys.require(b"something else", signature, 1).is_err());
    }

    #[test]
    fn layout_follows_where_the_helper_lives() {
        assert_eq!(
            Layout::detect(Path::new("/usr/local/bin/mirian-helper")),
            Layout::Archive {
                bin_dir: PathBuf::from("/usr/local/bin")
            }
        );
        let archive = Layout::Archive {
            bin_dir: PathBuf::from("/usr/local/bin"),
        };
        let name = archive.artifact("1.2.3").unwrap();
        assert!(name.starts_with("mirian-v1.2.3-"), "{name}");
        assert!(name.ends_with("-unknown-linux-musl.tar.gz"), "{name}");
        assert!(
            Layout::Deb
                .artifact("1.2.3")
                .unwrap()
                .starts_with("mirian_1.2.3_")
        );
        assert!(
            Layout::Rpm
                .artifact("1.2.3")
                .unwrap()
                .starts_with("mirian-1.2.3-1.")
        );
    }
}
