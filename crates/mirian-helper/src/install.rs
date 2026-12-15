//! Installing Bitcoin Core and electrs: the root side of the wizard.
//!
//! The panel downloads releases into a directory it owns; every operation
//! here first copies what it needs into the helper's own `work_dir` and only
//! then verifies and installs, so nothing the panel changes afterwards can
//! slip past the checks. Unverified binaries are never run.

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::archive::{self, ArchiveError};
use crate::config::{Accounts, HelperConfig, InstallConfig, gid_of, uid_of};
use crate::files::write_atomically;
use crate::protocol::{Installed, Progress, Response, Software};
use crate::units;
use crate::verify::{self, Keyring, Signer, VerifyError};

/// Accounts the installed services run as.
pub const BITCOIN_USER: &str = "bitcoin";
pub const ELECTRS_USER: &str = "electrs";
/// Builds electrs for a node Mirian did not install, so code from crates.io
/// never runs as the account that owns that node.
pub const BUILD_USER: &str = "mirian-build";

/// Directories inside the chosen base directory.
pub const BITCOIN_SUBDIR: &str = "bitcoin";
pub const ELECTRS_SUBDIR: &str = "electrs";

/// Components of the Rust toolchain needed to build electrs.
pub const RUST_COMPONENTS: [&str; 3] = ["rustc", "cargo", "rust-std"];

/// An installation step that failed, with a code the panel translates.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct InstallError {
    pub code: &'static str,
    pub message: String,
}

impl InstallError {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    #[must_use]
    pub fn into_response(self) -> Response {
        Response::error(self.code, self.message)
    }
}

impl From<VerifyError> for InstallError {
    fn from(e: VerifyError) -> Self {
        let code = match e {
            VerifyError::NotEnoughSignatures { .. } => "not_enough_signatures",
            VerifyError::HashMismatch { .. } => "hash_mismatch",
            VerifyError::NotListed(_) | VerifyError::MalformedSums(_) => "bad_checksums",
            VerifyError::Io { .. } => "missing_download",
            VerifyError::EmptyKeyring | VerifyError::WrongKey => "keyring",
        };
        Self::new(code, e.to_string())
    }
}

impl From<ArchiveError> for InstallError {
    fn from(e: ArchiveError) -> Self {
        Self::new("bad_archive", e.to_string())
    }
}

pub(crate) fn io_error(what: &str) -> impl Fn(io::Error) -> InstallError + '_ {
    move |e| InstallError::new("io", format!("{what}: {e}"))
}

/// Sends progress to the client; never blocks (drops updates when the
/// client is slow).
#[derive(Debug, Clone)]
pub struct Reporter {
    tx: mpsc::Sender<Progress>,
}

impl Reporter {
    #[must_use]
    pub fn new(tx: mpsc::Sender<Progress>) -> Self {
        Self { tx }
    }

    pub fn report(&self, stage: &str, done: u64, total: u64, detail: Option<String>) {
        let _ = self.tx.try_send(Progress {
            stage: stage.to_owned(),
            done,
            total,
            detail: detail.map(|d| d.chars().take(300).collect()),
        });
    }
}

/// `x86_64` or `aarch64`, as release file names spell the machine.
pub(crate) fn machine() -> Result<&'static str, InstallError> {
    match std::env::consts::ARCH {
        arch @ ("x86_64" | "aarch64") => Ok(arch),
        other => Err(InstallError::new(
            "unsupported_architecture",
            format!("no releases are published for {other}"),
        )),
    }
}

/// Name of the Bitcoin Core archive for this machine.
pub fn bitcoin_archive(version: &str) -> Result<String, InstallError> {
    Ok(format!("bitcoin-{version}-{}-linux-gnu.tar.gz", machine()?))
}

/// Rust target triple for this machine.
pub fn rust_target() -> Result<String, InstallError> {
    Ok(format!("{}-unknown-linux-gnu", machine()?))
}

/// Name of a Rust component archive for this machine.
pub fn rust_archive(component: &str, version: &str) -> Result<String, InstallError> {
    Ok(format!("{component}-{version}-{}.tar.gz", rust_target()?))
}

/// `major.minor` or `major.minor.patch`, digits only.
pub(crate) fn check_version(
    version: &str,
    parts: std::ops::RangeInclusive<usize>,
) -> Result<(), InstallError> {
    let numbers: Vec<&str> = version.split('.').collect();
    let valid = parts.contains(&numbers.len())
        && numbers
            .iter()
            .all(|n| !n.is_empty() && n.len() <= 4 && n.bytes().all(|b| b.is_ascii_digit()));
    if valid {
        Ok(())
    } else {
        Err(InstallError::new(
            "invalid_version",
            format!("{version:?} is not a release version"),
        ))
    }
}

/// Top-level directories a node may never be stored in or below.
const FORBIDDEN: &[&str] = &[
    "/bin",
    "/boot",
    "/dev",
    "/efi",
    "/etc",
    "/home",
    "/lib",
    "/lib32",
    "/lib64",
    "/libx32",
    "/proc",
    "/root",
    "/run",
    "/sbin",
    "/sys",
    "/usr",
    "/var/tmp",
    "/var/lib/mirian",
    "/var/lib/mirian-helper",
    "/opt/mirian",
];

/// Checks the base directory chosen in the wizard: an absolute, plain path
/// (it ends up in unit files), not a system directory, not reached through a
/// symlink into one.
pub fn check_base_dir(path: &Path, install: &InstallConfig) -> Result<(), InstallError> {
    let invalid = |why: &str| {
        InstallError::new(
            "invalid_path",
            format!("{} cannot be used: {why}", path.display()),
        )
    };
    let text = path
        .to_str()
        .ok_or_else(|| invalid("it is not valid UTF-8"))?;
    if !path.is_absolute() || text.len() > 200 {
        return Err(invalid("use an absolute path"));
    }
    if !text
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
    {
        return Err(invalid("use only letters, digits, '.', '_', '-' and '/'"));
    }
    if path
        .components()
        .any(|c| !matches!(c, Component::RootDir | Component::Normal(_)))
    {
        return Err(invalid("'.' and '..' are not allowed"));
    }
    if path.components().count() < 3 {
        return Err(invalid(
            "choose a directory at least two levels deep, like /srv/bitcoin",
        ));
    }
    // The real location counts too: follow the longest existing ancestor.
    let mut existing = path;
    while !existing.exists() {
        existing = existing.parent().unwrap_or(Path::new("/"));
    }
    let real = existing
        .canonicalize()
        .map_err(|e| invalid(&e.to_string()))?
        .join(path.strip_prefix(existing).unwrap_or(Path::new("")));
    let mut forbidden: Vec<PathBuf> = FORBIDDEN.iter().map(PathBuf::from).collect();
    forbidden.extend([
        install.prefix.clone(),
        install.work_dir.clone(),
        install.downloads.clone(),
    ]);
    if install.accounts == Accounts::System {
        // Services run with PrivateTmp, so /tmp would be a different place for them.
        forbidden.push(PathBuf::from("/tmp"));
    }
    // Compare resolved locations as well (on some systems /etc is a link).
    let resolved: Vec<PathBuf> = forbidden
        .iter()
        .filter_map(|f| f.canonicalize().ok())
        .collect();
    forbidden.extend(resolved);
    for candidate in [path, real.as_path()] {
        if let Some(bad) = forbidden.iter().find(|f| candidate.starts_with(f)) {
            return Err(invalid(&format!("it is inside {}", bad.display())));
        }
    }
    if real.exists() && !real.is_dir() {
        return Err(invalid("it is not a directory"));
    }
    Ok(())
}

/// Runs a command to completion; fails with the tail of its output.
pub(crate) async fn run(program: &Path, args: &[&str], what: &str) -> Result<(), InstallError> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| InstallError::new("command_failed", format!("{what}: {e}")))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let tail: Vec<&str> = stderr.lines().rev().take(5).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        Err(InstallError::new(
            "command_failed",
            format!("{what} failed: {}", tail.join(" / ")),
        ))
    }
}

/// uid and gid of a local account.
fn account(name: &str) -> Option<(u32, u32)> {
    let passwd = fs::read_to_string("/etc/passwd").ok()?;
    let group = fs::read_to_string("/etc/group").ok()?;
    Some((uid_of(&passwd, name)?, gid_of(&group, name)?))
}

/// Creates a system group and user named `name` unless they exist.
async fn ensure_account(config: &InstallConfig, name: &str) -> Result<(), InstallError> {
    let group = fs::read_to_string("/etc/group").unwrap_or_default();
    if gid_of(&group, name).is_none() {
        run(
            &config.commands.groupadd,
            &["--system", name],
            "creating a group",
        )
        .await?;
    }
    let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
    if uid_of(&passwd, name).is_none() {
        run(
            &config.commands.useradd,
            &[
                "--system",
                "--gid",
                name,
                "--home-dir",
                "/nonexistent",
                "--no-create-home",
                "--shell",
                "/usr/sbin/nologin",
                "--comment",
                "Mirian-managed service",
                name,
            ],
            "creating a user",
        )
        .await?;
    }
    Ok(())
}

/// Creates `dir` with `mode`, owned by `owner` (user and group of that name)
/// unless accounts are `current`. An existing directory must be empty or
/// already belong to `owner`, so a node never takes over someone else's data.
fn make_dir(
    config: &InstallConfig,
    dir: &Path,
    owner: Option<&str>,
    group: Option<&str>,
    mode: u32,
) -> Result<(), InstallError> {
    let ids = match config.accounts {
        Accounts::Current => None,
        Accounts::System => {
            let uid = match owner {
                Some(name) => Some(account(name).ok_or_else(|| missing_account(name))?.0),
                None => Some(0),
            };
            let gid = match group {
                Some(name) => Some(account(name).ok_or_else(|| missing_account(name))?.1),
                None => Some(0),
            };
            Some((uid, gid))
        }
    };
    if dir.exists() {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::symlink_metadata(dir).map_err(io_error("reading a directory"))?;
        let empty = fs::read_dir(dir)
            .map_err(io_error("reading a directory"))?
            .next()
            .is_none();
        let belongs = ids.is_none_or(|(uid, _)| uid == Some(meta.uid()));
        if !meta.is_dir() || !(empty || belongs) {
            return Err(InstallError::new(
                "directory_in_use",
                format!("{} already holds data of another user", dir.display()),
            ));
        }
    } else {
        fs::create_dir_all(dir).map_err(io_error("creating a directory"))?;
    }
    fs::set_permissions(dir, fs::Permissions::from_mode(mode))
        .map_err(io_error("setting permissions"))?;
    if let Some((uid, gid)) = ids {
        std::os::unix::fs::chown(dir, uid, gid).map_err(io_error("changing owner"))?;
    }
    Ok(())
}

fn missing_account(name: &str) -> InstallError {
    InstallError::new(
        "missing_account",
        format!("the account {name} does not exist"),
    )
}

/// Copies `from` to `to` (a fresh file), reporting progress for big files.
pub(crate) fn copy_with_progress(
    from: &Path,
    to: &Path,
    reporter: &Reporter,
) -> Result<(), InstallError> {
    let missing =
        |e: io::Error| InstallError::new("missing_download", format!("{}: {e}", from.display()));
    let mut source = fs::File::open(from).map_err(missing)?;
    let total = source.metadata().map_err(missing)?.len();
    let mut target = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)
        .map_err(io_error("copying a download"))?;
    let mut buffer = vec![0u8; 1 << 20];
    let mut done = 0u64;
    loop {
        let read = source
            .read(&mut buffer)
            .map_err(io_error("copying a download"))?;
        if read == 0 {
            break;
        }
        target
            .write_all(&buffer[..read])
            .map_err(io_error("copying a download"))?;
        done += read as u64;
        reporter.report("copy", done, total, None);
    }
    target.sync_all().map_err(io_error("copying a download"))
}

/// A fresh, root-only staging directory.
pub(crate) fn staging(config: &InstallConfig, name: &str) -> Result<PathBuf, InstallError> {
    let dir = config.work_dir.join("staging").join(name);
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(io_error("clearing the staging area"))?;
    }
    fs::create_dir_all(&dir).map_err(io_error("creating the staging area"))?;
    fs::set_permissions(&config.work_dir, fs::Permissions::from_mode(0o755))
        .map_err(io_error("setting permissions"))?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
        .map_err(io_error("setting permissions"))?;
    Ok(dir)
}

/// Points `link` at `target` (a sibling name), replacing it atomically.
fn switch_link(link: &Path, target: &str) -> Result<(), InstallError> {
    let temporary = link.with_extension("mirian-new");
    let _ = fs::remove_file(&temporary);
    symlink(target, &temporary).map_err(io_error("creating a link"))?;
    fs::rename(&temporary, link).map_err(io_error("switching a link"))
}

/// Makes `<prefix>/<name>-<version>` the active version and removes every
/// other version except the one that was active before (for a rollback).
fn activate_dir(
    config: &InstallConfig,
    software: Software,
    version: &str,
) -> Result<(), InstallError> {
    let name = software.name();
    let link = config.prefix.join(name);
    let previous = fs::read_link(&link)
        .ok()
        .and_then(|target| target.file_name().map(|n| n.to_string_lossy().into_owned()));
    let target = format!("{name}-{version}");
    switch_link(&link, &target)?;
    for old in installed_versions(config, software).versions {
        let dir = format!("{name}-{old}");
        if dir != target && Some(&dir) != previous.as_ref() {
            fs::remove_dir_all(config.prefix.join(&dir))
                .map_err(io_error("removing an old version"))?;
        }
    }
    Ok(())
}

/// Compares release versions number by number.
pub(crate) fn version_key(version: &str) -> Vec<u32> {
    version.split('.').map(|n| n.parse().unwrap_or(0)).collect()
}

/// The versions of `software` below the prefix and the active one.
#[must_use]
pub fn installed_versions(config: &InstallConfig, software: Software) -> Installed {
    let name = software.name();
    let prefix = format!("{name}-");
    let mut versions: Vec<String> = fs::read_dir(&config.prefix)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|entry| {
            let file = entry.file_name().to_string_lossy().into_owned();
            let version = file.strip_prefix(&prefix)?.to_owned();
            check_version(&version, 2..=3).is_ok().then_some(version)
        })
        .collect();
    versions.sort_by_key(|v| version_key(v));
    let current = fs::read_link(config.prefix.join(name))
        .ok()
        .and_then(|target| {
            let file = target.file_name()?.to_string_lossy().into_owned();
            file.strip_prefix(&prefix).map(str::to_owned)
        })
        .filter(|v| versions.contains(v));
    Installed { current, versions }
}

/// Switches `software` to an installed `version` (a rollback).
///
/// # Errors
/// Fails when that version is not installed.
pub fn activate(
    config: &InstallConfig,
    software: Software,
    version: &str,
) -> Result<Response, InstallError> {
    check_version(version, 2..=3)?;
    if !installed_versions(config, software)
        .versions
        .iter()
        .any(|v| v == version)
    {
        return Err(InstallError::new(
            "not_installed",
            format!("{} {version} is not installed", software.name()),
        ));
    }
    activate_dir(config, software, version)?;
    tracing::info!(software = software.name(), version, "version activated");
    Ok(Response::Done)
}

/// Moves a freshly built directory into place, replacing an older copy.
fn replace_dir(new: &Path, target: &Path) -> Result<(), InstallError> {
    if target.exists() {
        fs::remove_dir_all(target).map_err(io_error("removing an old copy"))?;
    }
    fs::rename(new, target).map_err(io_error("moving into place"))
}

pub(crate) fn keyring(
    path: Option<&Path>,
    bundled: fn() -> Result<Keyring, VerifyError>,
) -> Result<Keyring, InstallError> {
    match path {
        Some(path) => {
            let text = fs::read_to_string(path).map_err(io_error("reading the keyring"))?;
            Ok(Keyring::parse(&text)?)
        }
        None => Ok(bundled()?),
    }
}

/// A Bitcoin Core release that passed the signature and checksum checks, in
/// the helper's staging area.
pub(crate) struct VerifiedBitcoin {
    pub stage: PathBuf,
    pub archive: PathBuf,
    pub signers: Vec<Signer>,
}

/// Copies Bitcoin Core `version` from the panel's downloads and verifies it.
pub(crate) fn verify_bitcoin(
    config: &InstallConfig,
    version: &str,
    min_signatures: u8,
    reporter: &Reporter,
) -> Result<VerifiedBitcoin, InstallError> {
    check_version(version, 2..=3)?;
    let archive_name = bitcoin_archive(version)?;
    let source = config.downloads.join(format!("bitcoin-core-{version}"));
    let stage = staging(config, &format!("bitcoin-core-{version}"))?;
    for name in ["SHA256SUMS", "SHA256SUMS.asc", archive_name.as_str()] {
        copy_with_progress(&source.join(name), &stage.join(name), reporter)?;
    }

    reporter.report("verify", 0, 0, None);
    let sums = fs::read(stage.join("SHA256SUMS")).map_err(io_error("reading SHA256SUMS"))?;
    let signatures = fs::read_to_string(stage.join("SHA256SUMS.asc"))
        .map_err(io_error("reading SHA256SUMS.asc"))?;
    let keys = keyring(config.bitcoin_keys.as_deref(), Keyring::bitcoin_builders)?;
    let required = usize::from(min_signatures.max(config.min_signatures));
    let signers = keys.require(&sums, &signatures, required)?;
    let entries = verify::parse_sums(&String::from_utf8_lossy(&sums))?;
    let expected = verify::listed_hash(&entries, &archive_name)?;
    verify::check_hash(&stage.join(&archive_name), &expected)?;
    tracing::info!(
        version,
        signers = signers.len(),
        "Bitcoin Core release verified"
    );
    Ok(VerifiedBitcoin {
        archive: stage.join(&archive_name),
        stage,
        signers,
    })
}

/// Verifies and installs Bitcoin Core `version` from the panel's downloads.
pub fn install_bitcoin(
    config: &InstallConfig,
    version: &str,
    min_signatures: u8,
    reporter: &Reporter,
) -> Result<Response, InstallError> {
    let VerifiedBitcoin {
        stage,
        archive: archive_path,
        signers,
    } = verify_bitcoin(config, version, min_signatures, reporter)?;

    reporter.report("extract", 0, 0, None);
    fs::create_dir_all(&config.prefix).map_err(io_error("creating the install prefix"))?;
    let name = format!("bitcoin-{version}");
    let fresh = config.prefix.join(format!("{name}.mirian-new"));
    let _ = fs::remove_dir_all(&fresh);
    let inner = format!("bitcoin-{version}/bin");
    archive::extract_files(
        &archive_path,
        &[
            (&format!("{inner}/bitcoind"), fresh.join("bin/bitcoind")),
            (
                &format!("{inner}/bitcoin-cli"),
                fresh.join("bin/bitcoin-cli"),
            ),
        ],
    )?;
    replace_dir(&fresh, &config.prefix.join(&name))?;
    activate_dir(config, Software::Bitcoin, version)?;
    let _ = fs::remove_dir_all(&stage);
    Ok(Response::Installed {
        path: config.prefix.join("bitcoin"),
        version: version.to_owned(),
        signers,
    })
}

/// Verifies and unpacks Rust `version` from the panel's downloads into the
/// helper's work directory.
pub fn install_toolchain(
    config: &InstallConfig,
    version: &str,
    reporter: &Reporter,
) -> Result<Response, InstallError> {
    check_version(version, 3..=3)?;
    let source = config.downloads.join(format!("rust-{version}"));
    let stage = staging(config, &format!("rust-{version}"))?;
    let keys = keyring(config.rust_keys.as_deref(), Keyring::rust)?;
    let toolchains = config.work_dir.join("toolchains");
    let target = toolchains.join(format!("rust-{version}"));
    let fresh = toolchains.join(format!("rust-{version}.mirian-new"));
    let _ = fs::remove_dir_all(&fresh);
    for component in RUST_COMPONENTS {
        let name = rust_archive(component, version)?;
        let signature = format!("{name}.asc");
        copy_with_progress(&source.join(&name), &stage.join(&name), reporter)?;
        copy_with_progress(&source.join(&signature), &stage.join(&signature), reporter)?;
        reporter.report("verify", 0, 0, Some(name.clone()));
        let data = fs::read(stage.join(&name)).map_err(io_error("reading the toolchain"))?;
        let armored =
            fs::read_to_string(stage.join(&signature)).map_err(io_error("reading a signature"))?;
        keys.require(&data, &armored, 1)?;
        drop(data);
        reporter.report("extract", 0, 0, Some(name.clone()));
        archive::extract_tree(&stage.join(&name), 2, &fresh)?;
    }
    replace_dir(&fresh, &target)?;
    let _ = fs::remove_dir_all(&stage);
    Ok(Response::Installed {
        path: target,
        version: version.to_owned(),
        signers: Vec::new(),
    })
}

/// Accounts, directories and units for a node below `base_dir`.
pub async fn prepare_node(
    config: &HelperConfig,
    base_dir: &Path,
    electrs: bool,
) -> Result<Response, InstallError> {
    let install = &config.install;
    check_base_dir(base_dir, install)?;
    let bitcoin_conf = config.bitcoin_conf.as_deref().ok_or_else(|| {
        InstallError::new("not_configured", "helper.toml does not name bitcoin_conf")
    })?;
    let electrs_conf = if electrs {
        Some(config.electrs_conf.as_deref().ok_or_else(|| {
            InstallError::new("not_configured", "helper.toml does not name electrs_conf")
        })?)
    } else {
        None
    };

    if install.accounts == Accounts::System {
        ensure_account(install, BITCOIN_USER).await?;
        if electrs {
            ensure_account(install, ELECTRS_USER).await?;
        }
    }
    let bitcoin_dir = base_dir.join(BITCOIN_SUBDIR);
    let electrs_dir = base_dir.join(ELECTRS_SUBDIR);
    if !base_dir.exists() {
        make_dir(install, base_dir, None, None, 0o755)?;
    }
    make_dir(
        install,
        &bitcoin_dir,
        Some(BITCOIN_USER),
        Some(BITCOIN_USER),
        0o750,
    )?;
    if let Some(parent) = bitcoin_conf.parent().filter(|p| !p.exists()) {
        make_dir(install, parent, None, Some(BITCOIN_USER), 0o750)?;
    }
    let bin = |name: &str| install.prefix.join(name).join("bin");
    let mut units = vec![(
        "bitcoind.service",
        units::bitcoind(&bin("bitcoin"), bitcoin_conf, &bitcoin_dir),
    )];
    if let Some(conf) = electrs_conf {
        make_dir(
            install,
            &electrs_dir,
            Some(ELECTRS_USER),
            Some(ELECTRS_USER),
            0o750,
        )?;
        if let Some(parent) = conf.parent().filter(|p| !p.exists()) {
            make_dir(install, parent, None, Some(ELECTRS_USER), 0o750)?;
        }
        units.push((
            "electrs.service",
            units::electrs(&bin("electrs"), conf, &electrs_dir),
        ));
    }
    fs::create_dir_all(&install.unit_dir).map_err(io_error("creating the unit directory"))?;
    for (name, text) in units {
        let path = install.unit_dir.join(name);
        write_atomically(&path, text.as_bytes())
            .map_err(|e| InstallError::new("io", format!("writing {name}: {e}")))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))
            .map_err(io_error("setting permissions"))?;
    }
    run(
        &install.commands.systemctl,
        &["daemon-reload"],
        "reloading systemd",
    )
    .await?;
    Ok(Response::Prepared {
        bitcoin_dir,
        electrs_dir: electrs.then_some(electrs_dir),
        cookie_file: units::cookie_file(&install.runtime_dir),
    })
}

/// Enables and starts the installed services.
pub async fn enable_services(
    config: &InstallConfig,
    electrs: bool,
) -> Result<Response, InstallError> {
    let mut args = vec!["enable", "--now", "bitcoind.service"];
    if electrs {
        args.push("electrs.service");
    }
    run(&config.commands.systemctl, &args, "starting the services").await?;
    Ok(Response::Done)
}

/// Runs cargo, turning its `Downloaded` and `Compiling` lines into progress.
async fn run_cargo(command: &mut Command, reporter: &Reporter) -> Result<(), InstallError> {
    let mut child = command
        .spawn()
        .map_err(|e| InstallError::new("command_failed", format!("starting cargo: {e}")))?;
    let mut tail: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    if let Some(stderr) = child.stderr.take() {
        let mut lines = BufReader::new(stderr).lines();
        let (mut downloaded, mut compiled) = (0u64, 0u64);
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim_start();
            if trimmed.starts_with("Downloaded ") {
                downloaded += 1;
                reporter.report("download", downloaded, 0, Some(trimmed.to_owned()));
            } else if trimmed.starts_with("Compiling ") {
                compiled += 1;
                reporter.report("compile", compiled, 0, Some(trimmed.to_owned()));
            }
            tail.push_back(line);
            if tail.len() > 20 {
                tail.pop_front();
            }
        }
    }
    let status = child
        .wait()
        .await
        .map_err(|e| InstallError::new("command_failed", format!("waiting for cargo: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        let last: Vec<String> = tail.into_iter().filter(|l| !l.trim().is_empty()).collect();
        let last = last[last.len().saturating_sub(4)..].join(" / ");
        Err(InstallError::new(
            "build_failed",
            format!("building electrs failed: {last}"),
        ))
    }
}

/// Which package manager this system uses.
fn package_command(
    config: &InstallConfig,
) -> Result<(PathBuf, Vec<Vec<&'static str>>), InstallError> {
    let release = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let like = release
        .lines()
        .filter_map(|l| l.strip_prefix("ID=").or_else(|| l.strip_prefix("ID_LIKE=")))
        .map(|v| v.trim_matches('"').to_owned())
        .collect::<Vec<_>>()
        .join(" ");
    let words: Vec<&str> = like.split_whitespace().collect();
    if words.iter().any(|w| matches!(*w, "debian" | "ubuntu")) {
        Ok((
            config.commands.apt_get.clone(),
            vec![
                vec!["update"],
                vec![
                    "install",
                    "-y",
                    "--no-install-recommends",
                    "build-essential",
                    "clang",
                    "libclang-dev",
                ],
            ],
        ))
    } else if words
        .iter()
        .any(|w| matches!(*w, "rhel" | "fedora" | "centos" | "rocky"))
    {
        Ok((
            config.commands.dnf.clone(),
            vec![vec![
                "install",
                "-y",
                "gcc",
                "gcc-c++",
                "make",
                "clang",
                "clang-devel",
            ]],
        ))
    } else {
        Err(InstallError::new(
            "unsupported_system",
            "electrs can be built automatically only on Debian, Ubuntu and RHEL-like systems",
        ))
    }
}

/// Parallel build jobs: one per CPU, but at most one per 1.5 GiB of memory,
/// so a small board does not run out of memory compiling `RocksDB`.
fn build_jobs() -> usize {
    let cpus = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let memory_kib = fs::read_to_string("/proc/meminfo").ok().and_then(|m| {
        m.lines()
            .find_map(|l| l.strip_prefix("MemTotal:"))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
    });
    match memory_kib {
        Some(kib) => cpus.min(usize::try_from(kib / (1536 * 1024)).unwrap_or(1).max(1)),
        None => cpus,
    }
}

/// Installs the compilers `RocksDB` needs from the distribution's packages.
async fn install_build_tools(
    config: &InstallConfig,
    reporter: &Reporter,
) -> Result<(), InstallError> {
    let (program, steps) = package_command(config)?;
    for (index, args) in steps.iter().enumerate() {
        reporter.report(
            "packages",
            index as u64,
            steps.len() as u64,
            Some(args.join(" ")),
        );
        run(&program, args, "installing build tools").await?;
    }
    Ok(())
}

/// Copies a built electrs binary into `<prefix>/electrs-<version>` and points
/// `<prefix>/electrs` at it.
fn place_electrs(config: &InstallConfig, version: &str, built: &Path) -> Result<(), InstallError> {
    let name = format!("electrs-{version}");
    let fresh = config.prefix.join(format!("{name}.mirian-new"));
    let _ = fs::remove_dir_all(&fresh);
    fs::create_dir_all(fresh.join("bin")).map_err(io_error("creating the install directory"))?;
    let binary = fresh.join("bin/electrs");
    fs::copy(built, &binary).map_err(io_error("installing electrs"))?;
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755))
        .map_err(io_error("setting permissions"))?;
    replace_dir(&fresh, &config.prefix.join(&name))?;
    activate_dir(config, Software::Electrs, version)?;
    Ok(())
}

/// Builds electrs `version` from crates.io with the toolchain installed by
/// [`install_toolchain`], as the unprivileged `electrs` account, and installs it.
pub async fn build_electrs(
    config: &InstallConfig,
    version: &str,
    toolchain: &str,
    reporter: &Reporter,
) -> Result<Response, InstallError> {
    let build = compile_electrs(config, version, toolchain, ELECTRS_USER, reporter).await?;
    reporter.report("install", 0, 0, None);
    place_electrs(config, version, &build.join("out/bin/electrs"))?;
    let _ = fs::remove_dir_all(&build);
    Ok(Response::Installed {
        path: config.prefix.join("electrs"),
        version: version.to_owned(),
        signers: Vec::new(),
    })
}

/// Builds electrs `version` as the unprivileged account `builder` and returns
/// its build directory; the binary is `out/bin/electrs` inside it.
pub(crate) async fn compile_electrs(
    config: &InstallConfig,
    version: &str,
    toolchain: &str,
    builder: &str,
    reporter: &Reporter,
) -> Result<PathBuf, InstallError> {
    check_version(version, 3..=3)?;
    check_version(toolchain, 3..=3)?;
    let rust = config
        .work_dir
        .join("toolchains")
        .join(format!("rust-{toolchain}"));
    let cargo = rust.join("bin/cargo");
    if !cargo.is_file() {
        return Err(InstallError::new(
            "missing_toolchain",
            "install the Rust toolchain first",
        ));
    }

    if config.accounts == Accounts::System {
        install_build_tools(config, reporter).await?;
        ensure_account(config, builder).await?;
    }

    let build = config
        .work_dir
        .join("build")
        .join(format!("electrs-{version}"));
    if build.exists() {
        fs::remove_dir_all(&build).map_err(io_error("clearing the build directory"))?;
    }
    make_dir(config, &build, Some(builder), Some(builder), 0o750)?;
    fs::set_permissions(
        config.work_dir.join("build"),
        fs::Permissions::from_mode(0o755),
    )
    .map_err(io_error("setting permissions"))?;

    let out = build.join("out");
    let path = format!(
        "{}:/usr/local/bin:/usr/bin:/bin",
        rust.join("bin").display()
    );
    let cargo_text = cargo.display().to_string();
    let out_text = out.display().to_string();
    let jobs = build_jobs().to_string();
    let cargo_args = [
        cargo_text.as_str(),
        "install",
        "electrs",
        "--version",
        version,
        "--locked",
        "--root",
        out_text.as_str(),
        "--jobs",
        jobs.as_str(),
    ];
    let mut command = match config.accounts {
        Accounts::System => {
            let mut command = Command::new(&config.commands.setpriv);
            command
                .args([
                    "--reuid",
                    builder,
                    "--regid",
                    builder,
                    "--init-groups",
                    "--",
                ])
                .args(cargo_args);
            command
        }
        Accounts::Current => {
            let mut command = Command::new(&cargo);
            command.args(&cargo_args[1..]);
            command
        }
    };
    command
        .env_clear()
        .env("PATH", path)
        .env("HOME", &build)
        .env("CARGO_HOME", build.join("cargo-home"))
        .env("CARGO_TARGET_DIR", build.join("target"))
        .env("CARGO_TERM_COLOR", "never")
        .current_dir(&build)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    run_cargo(&mut command, reporter).await?;
    Ok(build)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install_config(root: &Path) -> InstallConfig {
        InstallConfig {
            downloads: root.join("downloads"),
            work_dir: root.join("work"),
            prefix: root.join("opt"),
            unit_dir: root.join("units"),
            accounts: Accounts::Current,
            ..InstallConfig::default()
        }
    }

    #[test]
    fn keeps_the_current_and_previous_version_and_rolls_back() {
        let dir = tempfile::tempdir().unwrap();
        let config = install_config(dir.path());
        let install = |version: &str| {
            fs::create_dir_all(config.prefix.join(format!("bitcoin-{version}/bin"))).unwrap();
            activate_dir(&config, Software::Bitcoin, version).unwrap();
        };
        install("31.0");
        install("32.0");
        install("32.1");
        // 31.0 is gone; 32.0 stays for a rollback.
        let installed = installed_versions(&config, Software::Bitcoin);
        assert_eq!(installed.current.as_deref(), Some("32.1"));
        assert_eq!(installed.versions, ["32.0", "32.1"]);
        assert_eq!(
            fs::read_link(config.prefix.join("bitcoin")).unwrap(),
            Path::new("bitcoin-32.1")
        );

        assert_eq!(
            activate(&config, Software::Bitcoin, "32.0").unwrap(),
            Response::Done
        );
        let installed = installed_versions(&config, Software::Bitcoin);
        assert_eq!(installed.current.as_deref(), Some("32.0"));
        assert_eq!(installed.versions, ["32.0", "32.1"]);

        let missing = activate(&config, Software::Bitcoin, "31.0").unwrap_err();
        assert_eq!(missing.code, "not_installed");
        assert_eq!(
            activate(&config, Software::Bitcoin, "../x")
                .unwrap_err()
                .code,
            "invalid_version"
        );
        // electrs is separate, and versions sort as numbers.
        assert_eq!(
            installed_versions(&config, Software::Electrs),
            Installed::default()
        );
        for version in ["0.9.10", "0.10.1"] {
            fs::create_dir_all(config.prefix.join(format!("electrs-{version}"))).unwrap();
        }
        assert_eq!(
            installed_versions(&config, Software::Electrs).versions,
            ["0.9.10", "0.10.1"]
        );
    }

    #[test]
    fn versions_are_checked() {
        assert!(check_version("32.1", 2..=3).is_ok());
        assert!(check_version("1.99.1", 3..=3).is_ok());
        assert!(check_version("32", 2..=3).is_err());
        assert!(check_version("32.1rc1", 2..=3).is_err());
        assert!(check_version("../32.1", 2..=3).is_err());
        assert!(check_version("1.99", 3..=3).is_err());
    }

    #[test]
    fn base_directories_are_checked() {
        let config = InstallConfig::default();
        assert!(check_base_dir(Path::new("/srv/node"), &config).is_ok());
        assert!(check_base_dir(Path::new("/mnt/ssd/mirian"), &config).is_ok());
        for bad in [
            "relative/dir",
            "/srv",
            "/etc/bitcoin",
            "/usr/local/node",
            "/home/me/node",
            "/srv/../etc/x",
            "/srv/my node",
            "/srv/node;rm",
            "/opt/mirian/data",
            "/var/lib/mirian/x",
            "/tmp/node",
        ] {
            assert!(check_base_dir(Path::new(bad), &config).is_err(), "{bad}");
        }
    }

    #[test]
    fn symlinks_into_system_directories_are_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = install_config(dir.path());
        fs::create_dir_all(&config.prefix).expect("prefix");
        let link = dir.path().join("sneaky");
        symlink(&config.prefix, &link).expect("symlink");
        assert!(check_base_dir(&link.join("node"), &config).is_err());
        assert!(check_base_dir(&dir.path().join("fine/node"), &config).is_ok());
    }

    #[test]
    fn archive_names_follow_the_release_scheme() {
        if let Ok(name) = bitcoin_archive("32.1") {
            assert!(name.starts_with("bitcoin-32.1-") && name.ends_with("-linux-gnu.tar.gz"));
        }
        if let Ok(name) = rust_archive("cargo", "1.99.1") {
            assert!(
                name.starts_with("cargo-1.99.1-") && name.ends_with("-unknown-linux-gnu.tar.gz")
            );
        }
    }

    #[test]
    fn existing_directories_of_others_are_not_taken_over() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = install_config(dir.path());
        let data = dir.path().join("data");
        fs::create_dir(&data).expect("mkdir");
        fs::write(data.join("file"), b"x").expect("write");
        // Accounts are `current`, so ownership is not compared.
        assert!(make_dir(&config, &data, Some(BITCOIN_USER), None, 0o750).is_ok());
        let file = dir.path().join("file");
        fs::write(&file, b"x").expect("write");
        assert!(make_dir(&config, &file, None, None, 0o750).is_err());
    }
}
