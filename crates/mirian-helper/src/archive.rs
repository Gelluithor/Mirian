//! Careful extraction of verified `.tar.gz` archives.
//!
//! Only regular files and directories are written; absolute paths, `..`,
//! links and devices are refused or skipped, so an archive can never write
//! outside the target directory.

use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use flate2::read::GzDecoder;

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("could not read the archive: {0}")]
    Io(#[from] io::Error),
    #[error("the archive contains an unsafe path: {0}")]
    UnsafePath(String),
    #[error("the archive does not contain {0}")]
    Missing(String),
}

fn entries(archive: &Path) -> io::Result<tar::Archive<GzDecoder<fs::File>>> {
    Ok(tar::Archive::new(GzDecoder::new(fs::File::open(archive)?)))
}

/// A relative path made only of normal components.
fn safe_relative(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// Writes a file's contents to `dest` with the given mode.
fn write_file(entry: &mut impl Read, dest: &Path, mode: u32) -> io::Result<u64> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(dest)?;
    let written = io::copy(entry, &mut file)?;
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    file.sync_all()?;
    Ok(written)
}

/// Extracts the named regular files; `wanted` pairs a path inside the archive
/// with a destination. Every wanted file must be present. Files are written
/// with mode 0755.
pub fn extract_files(archive: &Path, wanted: &[(&str, PathBuf)]) -> Result<(), ArchiveError> {
    let mut found = vec![false; wanted.len()];
    for entry in entries(archive)?.entries()? {
        let mut entry = entry?;
        if entry.header().entry_type() != tar::EntryType::Regular {
            continue;
        }
        let path = entry.path()?.into_owned();
        let Some(index) = wanted.iter().position(|(name, _)| Path::new(name) == path) else {
            continue;
        };
        write_file(&mut entry, &wanted[index].1, 0o755)?;
        found[index] = true;
    }
    match found.iter().position(|f| !f) {
        Some(index) => Err(ArchiveError::Missing(wanted[index].0.to_owned())),
        None => Ok(()),
    }
}

/// Extracts a whole archive below `dest`, dropping the first `strip` path
/// components (like `tar --strip-components`). Entries with fewer components
/// are skipped. Directories get 0755 and files keep only their executable
/// bit (0755 or 0644). Returns the number of files written.
pub fn extract_tree(archive: &Path, strip: usize, dest: &Path) -> Result<u64, ArchiveError> {
    let mut files = 0;
    for entry in entries(archive)?.entries()? {
        let mut entry = entry?;
        let raw = entry.path()?.into_owned();
        let Some(relative) = safe_relative(&raw) else {
            return Err(ArchiveError::UnsafePath(raw.display().to_string()));
        };
        let stripped: PathBuf = relative.components().skip(strip).collect();
        if stripped.as_os_str().is_empty() {
            continue;
        }
        let target = dest.join(&stripped);
        match entry.header().entry_type() {
            tar::EntryType::Directory => {
                fs::create_dir_all(&target)?;
                fs::set_permissions(&target, fs::Permissions::from_mode(0o755))?;
            }
            tar::EntryType::Regular => {
                let executable = entry.header().mode().unwrap_or(0) & 0o111 != 0;
                write_file(&mut entry, &target, if executable { 0o755 } else { 0o644 })?;
                files += 1;
            }
            // Links, devices and the like are never needed from a release.
            _ => {}
        }
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    use flate2::Compression;
    use flate2::write::GzEncoder;

    /// Builds a .tar.gz from (path, contents, mode, kind) entries.
    fn build(dir: &Path, entries: &[(&str, &[u8], u32, tar::EntryType)]) -> PathBuf {
        let path = dir.join("test.tar.gz");
        let file = fs::File::create(&path).expect("create");
        let mut builder = tar::Builder::new(GzEncoder::new(file, Compression::fast()));
        for (name, data, mode, kind) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(*kind);
            header.set_mode(*mode);
            header.set_size(data.len() as u64);
            if *kind == tar::EntryType::Symlink {
                header.set_link_name("/etc/passwd").expect("link");
            }
            // Write the raw name so tests can include unsafe paths.
            let bytes = name.as_bytes();
            header.as_old_mut().name[..bytes.len()].copy_from_slice(bytes);
            header.set_cksum();
            builder.append(&header, *data).expect("append");
        }
        builder
            .into_inner()
            .expect("finish")
            .finish()
            .expect("gzip");
        path
    }

    #[test]
    fn extracts_named_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = build(
            dir.path(),
            &[
                (
                    "bitcoin-32.1/bin/bitcoind",
                    b"daemon",
                    0o755,
                    tar::EntryType::Regular,
                ),
                (
                    "bitcoin-32.1/bin/bitcoin-qt",
                    b"gui",
                    0o755,
                    tar::EntryType::Regular,
                ),
            ],
        );
        let out = dir.path().join("out/bitcoind");
        extract_files(&archive, &[("bitcoin-32.1/bin/bitcoind", out.clone())]).expect("extract");
        assert_eq!(fs::read(&out).expect("read"), b"daemon");
        assert_eq!(
            fs::metadata(&out).expect("meta").permissions().mode() & 0o777,
            0o755
        );
        assert!(!dir.path().join("out/bitcoin-qt").exists());

        let missing = extract_files(&archive, &[("bitcoin-32.1/bin/bitcoin-cli", out)]);
        assert!(matches!(missing, Err(ArchiveError::Missing(_))));
    }

    #[test]
    fn named_files_must_be_regular() {
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = build(
            dir.path(),
            &[("bin/bitcoind", b"", 0o755, tar::EntryType::Symlink)],
        );
        let out = dir.path().join("bitcoind");
        assert!(extract_files(&archive, &[("bin/bitcoind", out.clone())]).is_err());
        assert!(!out.exists());
    }

    #[test]
    fn extracts_a_tree_with_stripped_components() {
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = build(
            dir.path(),
            &[
                (
                    "cargo-1.0/cargo/bin/cargo",
                    b"bin",
                    0o755,
                    tar::EntryType::Regular,
                ),
                (
                    "cargo-1.0/cargo/share/doc",
                    b"doc",
                    0o600,
                    tar::EntryType::Regular,
                ),
                (
                    "cargo-1.0/manifest.in",
                    b"skip",
                    0o644,
                    tar::EntryType::Regular,
                ),
                (
                    "cargo-1.0/cargo/lib/link",
                    b"",
                    0o777,
                    tar::EntryType::Symlink,
                ),
            ],
        );
        let prefix = dir.path().join("prefix");
        assert_eq!(extract_tree(&archive, 2, &prefix).expect("extract"), 2);
        assert_eq!(fs::read(prefix.join("bin/cargo")).expect("read"), b"bin");
        let doc = fs::metadata(prefix.join("share/doc")).expect("meta");
        assert_eq!(doc.permissions().mode() & 0o777, 0o644);
        assert!(!prefix.join("manifest.in").exists());
        assert!(fs::symlink_metadata(prefix.join("lib/link")).is_err());
    }

    #[test]
    fn refuses_paths_that_leave_the_target() {
        let dir = tempfile::tempdir().expect("tempdir");
        for name in ["../evil", "/etc/evil", "a/../../evil"] {
            let archive = build(dir.path(), &[(name, b"x", 0o644, tar::EntryType::Regular)]);
            let result = extract_tree(&archive, 0, &dir.path().join("prefix"));
            assert!(matches!(result, Err(ArchiveError::UnsafePath(_))), "{name}");
        }
        assert!(!dir.path().join("evil").exists());
    }
}
