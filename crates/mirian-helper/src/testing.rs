//! Fake signed releases for tests: generated keys and archives laid out the
//! way the panel downloads them. Never compiled into release binaries.

#![allow(
    clippy::missing_panics_doc,
    clippy::expect_used,
    reason = "test support"
)]

use std::fs;
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;
use pgp::composed::{
    ArmorOptions, DetachedSignature, KeyType, SecretKeyParamsBuilder, SignedSecretKey,
};
use pgp::crypto::hash::HashAlgorithm;
use pgp::types::Password;
use sha2::{Digest, Sha256};

use crate::verify::to_hex;

/// A throwaway signing key, generated fresh for each test run.
#[derive(Debug)]
pub struct TestSigner {
    name: String,
    key: SignedSecretKey,
}

impl TestSigner {
    #[must_use]
    pub fn new(name: &str) -> Self {
        let mut params = SecretKeyParamsBuilder::default();
        params
            .key_type(KeyType::Ed25519Legacy)
            .can_certify(true)
            .can_sign(true)
            .primary_user_id(format!("{name} <{name}@example.invalid>"));
        let key = params
            .build()
            .expect("key parameters")
            .generate(rand::thread_rng())
            .expect("key generation");
        Self {
            name: name.to_owned(),
            key,
        }
    }

    /// The public key, armored and preceded by a `# file:` name line.
    #[must_use]
    pub fn public_armored(&self) -> String {
        let public = self.key.to_public_key();
        let armored = public
            .to_armored_string(ArmorOptions::default())
            .expect("armor");
        format!("# file: {}.gpg\n{armored}\n", self.name)
    }

    /// An armored detached signature over `data`.
    #[must_use]
    pub fn sign(&self, data: &[u8]) -> String {
        DetachedSignature::sign_binary_data(
            rand::thread_rng(),
            &self.key.primary_key,
            &Password::empty(),
            HashAlgorithm::Sha256,
            data,
        )
        .expect("sign")
        .to_armored_string(ArmorOptions::default())
        .expect("armor")
    }
}

/// A keyring file holding the public keys of `signers`.
pub fn write_keyring(path: &Path, signers: &[&TestSigner]) {
    let text: String = signers.iter().map(|s| s.public_armored()).collect();
    fs::write(path, text).expect("write keyring");
}

/// A `.tar.gz` with the given (path, contents) regular files.
pub fn tar_gz(path: &Path, files: &[(&str, &[u8])]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("mkdir");
    }
    let file = fs::File::create(path).expect("create archive");
    let mut builder = tar::Builder::new(GzEncoder::new(file, Compression::fast()));
    for (name, data) in files {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o755);
        header.set_size(data.len() as u64);
        builder
            .append_data(&mut header, name, *data)
            .expect("append");
    }
    builder
        .into_inner()
        .expect("finish")
        .finish()
        .expect("gzip");
}

fn sha256_hex(path: &Path) -> String {
    to_hex(&Sha256::digest(fs::read(path).expect("read")))
}

/// Writes `downloads/bitcoin-core-<version>/` like bitcoincore.org serves it:
/// an archive with `bin/bitcoind` and `bin/bitcoin-cli`, `SHA256SUMS` and
/// `SHA256SUMS.asc` signed by `signers`. Returns the release directory.
pub fn bitcoin_release(
    downloads: &Path,
    version: &str,
    bitcoind: &[u8],
    signers: &[&TestSigner],
) -> PathBuf {
    let dir = downloads.join(format!("bitcoin-core-{version}"));
    let archive_name = crate::install::bitcoin_archive(version).expect("supported machine");
    let archive = dir.join(&archive_name);
    let prefix = format!("bitcoin-{version}");
    tar_gz(
        &archive,
        &[
            (&format!("{prefix}/bin/bitcoind"), bitcoind),
            (
                &format!("{prefix}/bin/bitcoin-cli"),
                b"#!/bin/sh\necho cli\n",
            ),
            (&format!("{prefix}/README.md"), b"readme"),
        ],
    );
    let sums = format!(
        "{}  {archive_name}\n{}  bitcoin-{version}-riscv64-linux-gnu.tar.gz\n",
        sha256_hex(&archive),
        "0".repeat(64)
    );
    fs::write(dir.join("SHA256SUMS"), &sums).expect("write sums");
    let signatures: String = signers.iter().map(|s| s.sign(sums.as_bytes())).collect();
    fs::write(dir.join("SHA256SUMS.asc"), signatures).expect("write signatures");
    dir
}

/// Writes `downloads/mirian-<version>/` like a GitHub release: the archive for
/// this machine (binaries `mirian` and `mirian-helper` with the given content,
/// units and the polkit rule), `SHA256SUMS` and `SHA256SUMS.asc` by `signer`.
pub fn mirian_release(downloads: &Path, version: &str, signer: &TestSigner) -> PathBuf {
    let dir = crate::upgrade::download_dir(downloads, version);
    let name = crate::upgrade::Layout::Archive {
        bin_dir: PathBuf::from("/usr/local/bin"),
    }
    .artifact(version)
    .expect("supported machine");
    let prefix = name.trim_end_matches(".tar.gz");
    let archive = dir.join(&name);
    let marker = format!("#!/bin/sh\necho {version}\n");
    tar_gz(
        &archive,
        &[
            (&format!("{prefix}/mirian"), marker.as_bytes()),
            (&format!("{prefix}/mirian-helper"), marker.as_bytes()),
            (
                &format!("{prefix}/packaging/helper.toml"),
                b"panel_user = \"mirian\"\n",
            ),
            (
                &format!("{prefix}/packaging/systemd/mirian.service"),
                b"[Unit]\n",
            ),
            (
                &format!("{prefix}/packaging/systemd/mirian-helper.service"),
                b"[Unit]\n",
            ),
            (
                &format!("{prefix}/packaging/polkit/50-mirian.rules"),
                b"// rule\n",
            ),
        ],
    );
    let sums = format!("{}  {name}\n", sha256_hex(&archive));
    fs::write(dir.join("SHA256SUMS"), &sums).expect("write sums");
    fs::write(dir.join("SHA256SUMS.asc"), signer.sign(sums.as_bytes())).expect("write signature");
    dir
}

/// Writes `downloads/rust-<version>/` with signed component archives whose
/// `bin/cargo` is `cargo_script`.
pub fn rust_release(downloads: &Path, version: &str, cargo_script: &[u8], signer: &TestSigner) {
    let dir = downloads.join(format!("rust-{version}"));
    for component in crate::install::RUST_COMPONENTS {
        let name = crate::install::rust_archive(component, version).expect("supported machine");
        let root = name.trim_end_matches(".tar.gz");
        let inner = if component == "cargo" {
            (format!("{root}/cargo/bin/cargo"), cargo_script)
        } else {
            (
                format!("{root}/{component}/lib/{component}.txt"),
                &b"lib"[..],
            )
        };
        let archive = dir.join(&name);
        tar_gz(
            &archive,
            &[(&inner.0, inner.1), (&format!("{root}/components"), b"x")],
        );
        let signature = signer.sign(&fs::read(&archive).expect("read"));
        fs::write(dir.join(format!("{name}.asc")), signature).expect("write signature");
    }
}
