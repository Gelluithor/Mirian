//! Finds the configuration files of the Bitcoin Core and electrs processes that
//! are running, so the panel can edit the files the node really uses (not only
//! the ones listed in `helper.toml`).
//!
//! A path found here is trusted only as far as its process: a file must be
//! owned by the account the process runs as (or the process runs as root), and
//! the helper reads and writes it as that account, never as root. A local user
//! who starts a fake `bitcoind -conf=…` can therefore only point the helper at
//! files they could change anyway.

use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::protocol::ConfigFile;

/// A configuration file of a running process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub file: ConfigFile,
    pub path: PathBuf,
    /// The account the helper reads and writes the file as.
    pub uid: u32,
}

/// One running process, as `/proc` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Process {
    uid: u32,
    args: Vec<String>,
    cwd: Option<PathBuf>,
}

/// Configuration files of the running `file` program (`bitcoind` or `electrs`),
/// without duplicates.
#[must_use]
pub fn running(file: ConfigFile, proc_dir: &Path, passwd: &str) -> Vec<Found> {
    let mut found: Vec<Found> = Vec::new();
    for process in processes(proc_dir) {
        let Some(program) = process.args.first().map(|a| program_name(a)) else {
            continue;
        };
        let candidates = match (file, program) {
            (ConfigFile::Bitcoin, "bitcoind") => bitcoin_conf(&process, passwd),
            (ConfigFile::Electrs, "electrs") => electrs_conf(&process, passwd),
            _ => continue,
        };
        for path in candidates {
            if let Some(uid) = permitted(file, &path, process.uid)
                && !found.iter().any(|f| f.path == path)
            {
                found.push(Found { file, path, uid });
            }
        }
    }
    found
}

fn processes(proc_dir: &Path) -> Vec<Process> {
    let Ok(entries) = std::fs::read_dir(proc_dir) else {
        return Vec::new();
    };
    let mut list = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let dir = entry.path();
        let Ok(cmdline) = std::fs::read(dir.join("cmdline")) else {
            continue;
        };
        let Some(uid) = std::fs::read_to_string(dir.join("status"))
            .ok()
            .and_then(|s| effective_uid(&s))
        else {
            continue;
        };
        let args: Vec<String> = cmdline
            .split(|b| *b == 0)
            .filter(|a| !a.is_empty())
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .collect();
        let cwd = std::fs::read_link(dir.join("cwd")).ok();
        list.push(Process { uid, args, cwd });
    }
    list
}

/// The effective uid from `/proc/<pid>/status` (`Uid: real effective saved fs`).
fn effective_uid(status: &str) -> Option<u32> {
    status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))
        .and_then(|rest| rest.split_whitespace().nth(1))
        .and_then(|uid| uid.parse().ok())
}

fn program_name(arg0: &str) -> &str {
    arg0.rsplit('/').next().unwrap_or(arg0)
}

/// `-name=value` or `--name=value`, the last one winning like in Bitcoin Core.
fn bitcoin_arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().skip(1).rev().find_map(|arg| {
        let arg = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-'))?;
        arg.strip_prefix(name)?.strip_prefix('=')
    })
}

/// `--name value` or `--name=value`.
fn electrs_arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let flag = format!("--{name}");
    let mut value = None;
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if *arg == flag {
            value = iter.next().map(String::as_str);
        } else if let Some(v) = arg.strip_prefix(&flag).and_then(|r| r.strip_prefix('=')) {
            value = Some(v);
        }
    }
    value
}

/// A user's home directory from `/etc/passwd`-formatted text.
fn home_of(passwd: &str, uid: u32) -> Option<PathBuf> {
    passwd.lines().find_map(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        (fields.len() >= 7 && fields[2].parse() == Ok(uid)).then(|| PathBuf::from(fields[5]))
    })
}

/// A user's primary group from `/etc/passwd`-formatted text.
#[must_use]
pub fn primary_gid(passwd: &str, uid: u32) -> Option<u32> {
    passwd.lines().find_map(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        (fields.len() >= 7 && fields[2].parse() == Ok(uid)).then(|| fields[3].parse().ok())?
    })
}

/// Resolves `value` against `base` unless it is absolute already.
fn resolve(base: Option<&Path>, value: &str) -> Option<PathBuf> {
    let path = Path::new(value);
    if path.is_absolute() {
        Some(path.to_owned())
    } else {
        base.map(|b| b.join(path))
    }
}

fn bitcoin_conf(process: &Process, passwd: &str) -> Vec<PathBuf> {
    let datadir = match bitcoin_arg(&process.args, "datadir") {
        Some(dir) => resolve(process.cwd.as_deref(), dir),
        None => home_of(passwd, process.uid).map(|h| h.join(".bitcoin")),
    };
    let conf = match bitcoin_arg(&process.args, "conf") {
        // Bitcoin Core reads a relative -conf inside the data directory.
        Some(conf) => resolve(datadir.as_deref(), conf),
        None => datadir.map(|d| d.join("bitcoin.conf")),
    };
    conf.into_iter().collect()
}

fn electrs_conf(process: &Process, passwd: &str) -> Vec<PathBuf> {
    if let Some(conf) = electrs_arg(&process.args, "conf") {
        return resolve(process.cwd.as_deref(), conf).into_iter().collect();
    }
    // Without --conf, electrs reads these (when they exist); the panel edits the
    // first one that does.
    let mut list = Vec::new();
    if let Some(home) = home_of(passwd, process.uid) {
        list.push(home.join(".electrs/config.toml"));
    }
    if let Some(cwd) = &process.cwd {
        list.push(cwd.join("electrs.toml"));
    }
    list.push(PathBuf::from("/etc/electrs/config.toml"));
    list.into_iter().filter(|p| p.is_file()).take(1).collect()
}

/// Whether the extension fits the file: `.conf` for Bitcoin Core, `.toml` or
/// `.conf` for electrs.
#[must_use]
pub fn extension_fits(file: ConfigFile, path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str());
    match file {
        ConfigFile::Bitcoin => ext == Some("conf"),
        ConfigFile::Electrs => matches!(ext, Some("toml" | "conf")),
    }
}

/// The account to use for `path` of a process running as `process_uid`, if the
/// file may be edited at all.
fn permitted(file: ConfigFile, path: &Path, process_uid: u32) -> Option<u32> {
    if !path.is_absolute()
        || path.components().any(|c| c == Component::ParentDir)
        || !extension_fits(file, path)
    {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    (process_uid == 0 || meta.uid() == process_uid).then_some(meta.uid())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    struct FakeProc {
        dir: tempfile::TempDir,
        next: u32,
    }

    impl FakeProc {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
                next: 100,
            }
        }

        fn proc_dir(&self) -> PathBuf {
            self.dir.path().join("proc")
        }

        fn add(&mut self, uid: u32, args: &[&str], cwd: &Path) {
            self.next += 1;
            let dir = self.proc_dir().join(self.next.to_string());
            std::fs::create_dir_all(&dir).unwrap();
            let mut cmdline = args.join("\0");
            cmdline.push('\0');
            std::fs::write(dir.join("cmdline"), cmdline).unwrap();
            std::fs::write(
                dir.join("status"),
                format!("Name:\tx\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\n"),
            )
            .unwrap();
            symlink(cwd, dir.join("cwd")).unwrap();
        }
    }

    fn me() -> u32 {
        rustix::process::geteuid().as_raw()
    }

    #[test]
    fn finds_the_conf_of_a_running_bitcoind() {
        let mut fake = FakeProc::new();
        let root = fake.dir.path().to_owned();
        let datadir = root.join("btc-node");
        std::fs::create_dir_all(&datadir).unwrap();
        std::fs::write(datadir.join("bitcoin.conf"), "server=1\n").unwrap();
        std::fs::write(root.join("other.conf"), "").unwrap();

        let datadir_arg = format!("-datadir={}", datadir.display());
        fake.add(me(), &["/usr/local/bin/bitcoind", &datadir_arg], &root);
        // A relative -conf is read inside the data directory.
        fake.add(
            me(),
            &["bitcoind", &datadir_arg, "-conf=bitcoin.conf"],
            &root,
        );
        fake.add(me(), &["/usr/bin/bash", "-conf=/etc/x.conf"], &root);

        let found = running(ConfigFile::Bitcoin, &fake.proc_dir(), "");
        assert_eq!(
            found,
            vec![Found {
                file: ConfigFile::Bitcoin,
                path: datadir.join("bitcoin.conf"),
                uid: me(),
            }]
        );
        assert_eq!(running(ConfigFile::Electrs, &fake.proc_dir(), ""), vec![]);
    }

    #[test]
    fn default_datadir_is_in_the_home_of_the_process_user() {
        let mut fake = FakeProc::new();
        let home = fake.dir.path().join("home");
        std::fs::create_dir_all(home.join(".bitcoin")).unwrap();
        std::fs::write(home.join(".bitcoin/bitcoin.conf"), "").unwrap();
        let passwd = format!("node:x:{}:{}::{}:/bin/sh\n", me(), me(), home.display());
        fake.add(me(), &["bitcoind", "-daemon"], &home);
        let found = running(ConfigFile::Bitcoin, &fake.proc_dir(), &passwd);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, home.join(".bitcoin/bitcoin.conf"));
    }

    #[test]
    fn electrs_conf_may_end_in_conf_and_be_relative_to_its_folder() {
        let mut fake = FakeProc::new();
        let dir = fake.dir.path().join("electrs");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("electrs.conf"), "network = \"bitcoin\"\n").unwrap();
        fake.add(me(), &["./electrs", "--conf", "electrs.conf"], &dir);
        let found = running(ConfigFile::Electrs, &fake.proc_dir(), "");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, dir.join("electrs.conf"));

        let mut fake = FakeProc::new();
        let arg = format!("--conf={}", dir.join("electrs.conf").display());
        fake.add(me(), &["electrs", &arg], &dir);
        assert_eq!(running(ConfigFile::Electrs, &fake.proc_dir(), "").len(), 1);
    }

    #[test]
    fn refuses_odd_paths_and_files_of_other_accounts() {
        let mut fake = FakeProc::new();
        let root = fake.dir.path().to_owned();
        std::fs::write(root.join("secret.txt"), "").unwrap();
        std::fs::write(root.join("real.conf"), "").unwrap();
        symlink(root.join("real.conf"), root.join("link.conf")).unwrap();
        for conf in ["secret.txt", "link.conf", "missing.conf", "../real.conf"] {
            let arg = format!("-conf={}/{conf}", root.display());
            fake.add(me(), &["bitcoind", &arg], &root);
        }
        assert_eq!(running(ConfigFile::Bitcoin, &fake.proc_dir(), ""), vec![]);

        // A process of another (non-root) account may not name our files.
        let mut fake = FakeProc::new();
        let arg = format!("-conf={}/real.conf", root.display());
        fake.add(me() + 1, &["bitcoind", &arg], &root);
        assert_eq!(running(ConfigFile::Bitcoin, &fake.proc_dir(), ""), vec![]);
    }

    #[test]
    fn parses_status_and_arguments() {
        assert_eq!(effective_uid("Name:\tb\nUid:\t1\t2\t3\t4\n"), Some(2));
        assert_eq!(effective_uid("Name:\tb\n"), None);
        let args: Vec<String> = ["bitcoind", "-conf=a", "--conf=b"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert_eq!(bitcoin_arg(&args, "conf"), Some("b"));
        assert_eq!(bitcoin_arg(&args, "datadir"), None);
        let args: Vec<String> = ["electrs", "--conf", "x.toml", "--conf-dir", "y"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert_eq!(electrs_arg(&args, "conf"), Some("x.toml"));
        assert!(extension_fits(
            ConfigFile::Electrs,
            Path::new("/a/electrs.conf")
        ));
        assert!(!extension_fits(
            ConfigFile::Bitcoin,
            Path::new("/a/bitcoin.toml")
        ));
    }
}
