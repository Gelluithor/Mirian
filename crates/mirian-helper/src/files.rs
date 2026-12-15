//! Checking and writing configuration files.

use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use crate::protocol::ConfigFile;

/// Largest configuration file the helper writes.
pub const MAX_CONFIG_BYTES: usize = 64 * 1024;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ContentError {
    #[error("the file is larger than 64 KiB")]
    TooLarge,
    #[error("the file contains a NUL byte")]
    Nul,
    #[error("line {0}: rpcpassword is not allowed; Mirian uses cookie authentication")]
    RpcPassword(usize),
    #[error("the file is not valid TOML: {0}")]
    Toml(String),
}

/// Checks content before it is written. The panel validates much more; these
/// are the rules that must hold even if the panel were compromised.
pub fn check_content(file: ConfigFile, content: &str) -> Result<(), ContentError> {
    if content.len() > MAX_CONFIG_BYTES {
        return Err(ContentError::TooLarge);
    }
    if content.contains('\0') {
        return Err(ContentError::Nul);
    }
    match file {
        ConfigFile::Bitcoin => {
            for (index, line) in content.lines().enumerate() {
                let key = line
                    .split('#')
                    .next()
                    .unwrap_or_default()
                    .split('=')
                    .next()
                    .unwrap_or_default()
                    .trim();
                // Network sections allow "main.rpcpassword" style keys too.
                let key = key.rsplit('.').next().unwrap_or(key);
                if key.eq_ignore_ascii_case("rpcpassword") {
                    return Err(ContentError::RpcPassword(index + 1));
                }
            }
        }
        ConfigFile::Electrs => {
            toml::from_str::<toml::Table>(content)
                .map_err(|e| ContentError::Toml(e.message().to_owned()))?;
        }
    }
    Ok(())
}

/// Reads a configuration file: `Ok(None)` when it does not exist. Refuses
/// symbolic links, other non-regular files and files over the size limit.
pub fn read_limited(path: &Path) -> Result<Option<String>, WriteError> {
    use std::io::Read;
    let shown = path.display().to_string();
    let before = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => meta,
        Ok(_) => return Err(WriteError::NotRegular(shown)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let file = std::fs::File::open(path)?;
    // The file opened must be the one checked, not a link swapped in meanwhile.
    let opened = file.metadata()?;
    if opened.dev() != before.dev() || opened.ino() != before.ino() {
        return Err(WriteError::NotRegular(shown));
    }
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_CONFIG_BYTES {
        return Err(WriteError::TooLarge(shown));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| WriteError::NotText(shown))
}

#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("{0} is larger than 64 KiB")]
    TooLarge(String),
    #[error("{0} is not a text file")]
    NotText(String),
    #[error("{0} is a symbolic link or not a regular file")]
    NotRegular(String),
    #[error("the folder of {0} does not exist")]
    NoParent(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Replaces `path` atomically: writes a temporary file next to it with the
/// same owner and mode, flushes it to disk and renames it over the original.
/// A new file gets mode 0640 and the owner of its folder.
pub fn write_atomically(path: &Path, content: &[u8]) -> Result<(), WriteError> {
    let shown = path.display().to_string();
    let parent = path
        .parent()
        .filter(|p| p.is_dir())
        .ok_or_else(|| WriteError::NoParent(shown.clone()))?;
    let (uid, gid, mode) = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => (meta.uid(), meta.gid(), meta.mode() & 0o7777),
        Ok(_) => return Err(WriteError::NotRegular(shown)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let dir = std::fs::metadata(parent)?;
            (dir.uid(), dir.gid(), 0o640)
        }
        Err(e) => return Err(e.into()),
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = parent.join(format!(".{name}.mirian-tmp"));
    // A stale temporary file from an interrupted write is replaced.
    match std::fs::remove_file(&temp) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let result = (|| -> Result<(), WriteError> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(content)?;
        // Owner and mode are changed through the open file, never by path: someone who may
        // write to the folder must not be able to swap in a symlink and redirect them.
        let current = file.metadata()?;
        if current.uid() != uid || current.gid() != gid {
            std::os::unix::fs::fchown(&file, Some(uid), Some(gid))?;
        }
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)?;
        std::fs::File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_rpcpassword_anywhere() {
        let ok = "server=1\n# rpcpassword=old\nrpcauth=user:salt$hash\n";
        assert_eq!(check_content(ConfigFile::Bitcoin, ok), Ok(()));
        assert_eq!(
            check_content(ConfigFile::Bitcoin, "server=1\n  rpcpassword = x\n"),
            Err(ContentError::RpcPassword(2))
        );
        assert_eq!(
            check_content(ConfigFile::Bitcoin, "[main]\nmain.RPCPASSWORD=x\n"),
            Err(ContentError::RpcPassword(2))
        );
    }

    #[test]
    fn electrs_config_must_be_toml() {
        assert_eq!(
            check_content(ConfigFile::Electrs, "network = \"regtest\"\n"),
            Ok(())
        );
        assert!(matches!(
            check_content(ConfigFile::Electrs, "network = regtest"),
            Err(ContentError::Toml(_))
        ));
    }

    #[test]
    fn limits_size_and_nul() {
        let big = "a".repeat(MAX_CONFIG_BYTES + 1);
        assert_eq!(
            check_content(ConfigFile::Bitcoin, &big),
            Err(ContentError::TooLarge)
        );
        assert_eq!(
            check_content(ConfigFile::Bitcoin, "a\0b"),
            Err(ContentError::Nul)
        );
    }

    #[test]
    fn replaces_a_file_and_keeps_its_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bitcoin.conf");
        std::fs::write(&path, "old\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        write_atomically(&path, b"new\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new\n");
        let mode = std::fs::metadata(&path).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o640);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn creates_a_missing_file_but_refuses_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        write_atomically(&path, b"x = 1\n").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o640);

        let link = dir.path().join("link.conf");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(matches!(
            write_atomically(&link, b"x"),
            Err(WriteError::NotRegular(_))
        ));
        assert!(matches!(
            write_atomically(&dir.path().join("missing/x.conf"), b"x"),
            Err(WriteError::NoParent(_))
        ));
    }
}
