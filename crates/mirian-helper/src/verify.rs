//! Signature and checksum verification for downloaded releases.
//!
//! Bitcoin Core publishes `SHA256SUMS` and `SHA256SUMS.asc`, a file of
//! detached `OpenPGP` signatures by independent builders. A release is trusted
//! only when enough distinct builders from a pinned keyring signed the sums
//! and the archive matches its listed hash. The Rust toolchain used to build
//! electrs is checked the same way against the Rust project's signing key.

use std::fmt::Write as _;
use std::io::Read;
use std::path::Path;

use pgp::composed::{Deserializable, DetachedSignature, SignedPublicKey};
use pgp::types::KeyDetails;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Bitcoin Core builder keys from `bitcoin-core/guix.sigs` (see
/// `scripts/update-builder-keys.sh`).
const BITCOIN_BUILDERS: &str = include_str!("../keys/bitcoin-builders.asc");

/// The Rust project's release signing key, from
/// <https://static.rust-lang.org/rust-key.gpg.ascii>.
const RUST_KEY: &str = include_str!("../keys/rust.asc");

/// Fingerprint the bundled Rust key must have.
pub const RUST_KEY_FINGERPRINT: &str = "108f66205eaeb0aaa8dd5e1c85ab96e6fa1be5fe";

/// The key that signs Mirian's own releases (`SHA256SUMS.asc`).
const MIRIAN_KEY: &str = include_str!("../keys/mirian-release.asc");

/// Fingerprint the bundled Mirian key must have.
pub const MIRIAN_KEY_FINGERPRINT: &str = "94b97b3badf113327339dc80cb3cc9eee352fb7c";

/// Most signature blocks read from one file; guix.sigs has a few dozen builders.
const MAX_SIGNATURES: usize = 200;

#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    #[error("the keyring contains no usable keys")]
    EmptyKeyring,
    #[error("a bundled release key has an unexpected fingerprint")]
    WrongKey,
    #[error("the checksum list is malformed on line {0}")]
    MalformedSums(usize),
    #[error("{0} is not listed in the checksum list")]
    NotListed(String),
    #[error("{file} does not match its checksum")]
    HashMismatch { file: String },
    #[error("only {found} of the required {required} signatures are valid")]
    NotEnoughSignatures { found: usize, required: usize },
    #[error("could not read {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
}

/// A key that produced a valid signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signer {
    /// Builder name, taken from the key's file name in guix.sigs.
    pub name: String,
    /// Primary key fingerprint, lower-case hex.
    pub fingerprint: String,
}

#[derive(Debug)]
struct NamedKey {
    name: String,
    key: SignedPublicKey,
}

/// A set of trusted public keys.
#[derive(Debug)]
pub struct Keyring {
    keys: Vec<NamedKey>,
}

impl Keyring {
    /// Parses armored keys. A `# file: <name>` line names the keys after it;
    /// keys that cannot be parsed (unsupported algorithms) are skipped.
    pub fn parse(text: &str) -> Result<Self, VerifyError> {
        let mut keys = Vec::new();
        for (name, block) in armored_blocks(text, "PUBLIC KEY BLOCK") {
            let Ok((key, _)) = SignedPublicKey::from_armor_single(block.as_bytes()) else {
                continue;
            };
            let name = name.map_or_else(|| key.fingerprint().to_string(), str::to_owned);
            keys.push(NamedKey { name, key });
        }
        if keys.is_empty() {
            return Err(VerifyError::EmptyKeyring);
        }
        Ok(Self { keys })
    }

    /// The bundled Bitcoin Core builder keys.
    pub fn bitcoin_builders() -> Result<Self, VerifyError> {
        Self::parse(BITCOIN_BUILDERS)
    }

    /// The bundled Rust release key, checked against its known fingerprint.
    pub fn rust() -> Result<Self, VerifyError> {
        let keyring = Self::parse(RUST_KEY)?;
        let pinned = keyring
            .keys
            .iter()
            .all(|k| k.key.fingerprint().to_string() == RUST_KEY_FINGERPRINT);
        if pinned {
            Ok(keyring)
        } else {
            Err(VerifyError::WrongKey)
        }
    }

    /// The bundled Mirian release key, checked against its known fingerprint.
    pub fn mirian() -> Result<Self, VerifyError> {
        let keyring = Self::parse(MIRIAN_KEY)?;
        if keyring
            .keys
            .iter()
            .all(|k| k.key.fingerprint().to_string() == MIRIAN_KEY_FINGERPRINT)
        {
            Ok(keyring)
        } else {
            Err(VerifyError::WrongKey)
        }
    }

    /// Number of usable keys.
    #[must_use]
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// Whether the keyring is empty (never true for a parsed keyring).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Returns the distinct keys whose signatures over `data` are valid.
    /// Invalid, unknown or unparsable signatures are ignored; a key counts
    /// once no matter how many of its signatures appear.
    #[must_use]
    pub fn signers(&self, data: &[u8], signatures: &str) -> Vec<Signer> {
        let mut found: Vec<Signer> = Vec::new();
        for (_, block) in armored_blocks(signatures, "SIGNATURE").take(MAX_SIGNATURES) {
            let Ok((signature, _)) = DetachedSignature::from_armor_single(block.as_bytes()) else {
                continue;
            };
            let Some(key) = self
                .keys
                .iter()
                .find(|k| signed_by(&signature, &k.key, data))
            else {
                continue;
            };
            let fingerprint = key.key.fingerprint().to_string();
            if !found.iter().any(|s| s.fingerprint == fingerprint) {
                found.push(Signer {
                    name: key.name.clone(),
                    fingerprint,
                });
            }
        }
        found
    }

    /// Like [`Keyring::signers`], but fails unless at least `required` keys signed.
    pub fn require(
        &self,
        data: &[u8],
        signatures: &str,
        required: usize,
    ) -> Result<Vec<Signer>, VerifyError> {
        let signers = self.signers(data, signatures);
        if signers.len() >= required.max(1) {
            Ok(signers)
        } else {
            Err(VerifyError::NotEnoughSignatures {
                found: signers.len(),
                required: required.max(1),
            })
        }
    }
}

/// Whether `signature` is a valid signature over `data` by the primary key or
/// by a subkey properly bound to it.
fn signed_by(signature: &DetachedSignature, key: &SignedPublicKey, data: &[u8]) -> bool {
    if signature.verify(&key.primary_key, data).is_ok() {
        return true;
    }
    key.public_subkeys.iter().any(|subkey| {
        subkey.verify_bindings(&key.primary_key).is_ok()
            && signature.verify(&subkey.key, data).is_ok()
    })
}

/// Splits armored text into `-----BEGIN PGP <kind>-----` blocks, each with the
/// name from the closest preceding `# file: <name>` line.
fn armored_blocks<'a>(
    text: &'a str,
    kind: &str,
) -> impl Iterator<Item = (Option<&'a str>, String)> + 'a {
    let begin = format!("-----BEGIN PGP {kind}-----");
    let end = format!("-----END PGP {kind}-----");
    let mut name = None;
    let mut current: Option<String> = None;
    let mut blocks = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_end();
        if let Some(rest) = current.as_mut() {
            rest.push_str(trimmed);
            rest.push('\n');
            if trimmed == end
                && let Some(block) = current.take()
            {
                blocks.push((name, block));
            }
        } else if let Some(file) = trimmed.strip_prefix("# file: ") {
            name = Some(file.trim().trim_end_matches(".gpg"));
        } else if trimmed == begin {
            current = Some(format!("{trimmed}\n"));
        }
    }
    blocks.into_iter()
}

/// One line of a `SHA256SUMS` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SumEntry {
    pub sha256: [u8; 32],
    pub file: String,
}

/// Parses `sha256sum` output: `<64 hex digits>  <file name>` per line.
pub fn parse_sums(text: &str) -> Result<Vec<SumEntry>, VerifyError> {
    let mut entries = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let malformed = || VerifyError::MalformedSums(index + 1);
        let (hash, file) = line.split_once(' ').ok_or_else(malformed)?;
        let file = file.trim_start_matches([' ', '*']);
        let mut sha256 = [0u8; 32];
        hex::decode_to_slice(hash, &mut sha256).map_err(|_| malformed())?;
        if file.is_empty() {
            return Err(malformed());
        }
        entries.push(SumEntry {
            sha256,
            file: file.to_owned(),
        });
    }
    Ok(entries)
}

/// The hash listed for `file`.
pub fn listed_hash(entries: &[SumEntry], file: &str) -> Result<[u8; 32], VerifyError> {
    entries
        .iter()
        .find(|e| e.file == file)
        .map(|e| e.sha256)
        .ok_or_else(|| VerifyError::NotListed(file.to_owned()))
}

/// SHA-256 of a file, read in chunks.
pub fn sha256_file(path: &Path) -> Result<[u8; 32], VerifyError> {
    let io = |source| VerifyError::Io {
        path: path.display().to_string(),
        source,
    };
    let mut file = std::fs::File::open(path).map_err(io)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let read = file.read(&mut buffer).map_err(io)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().into())
}

/// Checks a file against an expected SHA-256.
pub fn check_hash(path: &Path, expected: &[u8; 32]) -> Result<(), VerifyError> {
    if &sha256_file(path)? == expected {
        Ok(())
    } else {
        Err(VerifyError::HashMismatch {
            file: path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        })
    }
}

/// Lower-case hex of a hash, for messages.
#[must_use]
pub fn to_hex(hash: &[u8]) -> String {
    hash.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUMS: &str = include_str!("../tests/fixtures/bitcoin-core-32.1/SHA256SUMS");
    const SUMS_ASC: &str = include_str!("../tests/fixtures/bitcoin-core-32.1/SHA256SUMS.asc");

    #[test]
    fn bundled_keyrings_load() {
        assert!(Keyring::bitcoin_builders().is_ok_and(|k| k.len() > 30));
        assert_eq!(Keyring::rust().map(|k| k.len()).ok(), Some(1));
    }

    #[test]
    fn real_release_is_signed_by_eight_builders() {
        let keyring = Keyring::bitcoin_builders().expect("keyring");
        let signers = keyring.signers(SUMS.as_bytes(), SUMS_ASC);
        assert_eq!(signers.len(), 8, "{signers:?}");
        assert!(signers.iter().any(|s| s.name == "achow101"));
        assert!(keyring.require(SUMS.as_bytes(), SUMS_ASC, 8).is_ok());
        assert!(matches!(
            keyring.require(SUMS.as_bytes(), SUMS_ASC, 9),
            Err(VerifyError::NotEnoughSignatures {
                found: 8,
                required: 9
            })
        ));
    }

    #[test]
    fn corrupted_signature_does_not_count() {
        let keyring = Keyring::bitcoin_builders().expect("keyring");
        // Flip one character inside the base64 body of the first signature.
        let start = SUMS_ASC.find("\n\n").expect("armor header end") + 10;
        let mut corrupted = SUMS_ASC.as_bytes().to_vec();
        corrupted[start] = if corrupted[start] == b'A' { b'B' } else { b'A' };
        let corrupted = String::from_utf8(corrupted).expect("ascii");
        let signers = keyring.signers(SUMS.as_bytes(), &corrupted);
        assert_eq!(signers.len(), 7);
        assert!(keyring.require(SUMS.as_bytes(), &corrupted, 8).is_err());
    }

    #[test]
    fn modified_sums_have_no_valid_signature() {
        let keyring = Keyring::bitcoin_builders().expect("keyring");
        let tampered = SUMS.replacen('6', "7", 1);
        assert_eq!(keyring.signers(tampered.as_bytes(), SUMS_ASC), Vec::new());
        assert!(keyring.require(tampered.as_bytes(), SUMS_ASC, 1).is_err());
    }

    #[test]
    fn unknown_keys_do_not_count() {
        let rust = Keyring::rust().expect("rust key");
        assert_eq!(rust.signers(SUMS.as_bytes(), SUMS_ASC), Vec::new());
    }

    #[test]
    fn duplicate_signatures_count_once() {
        let keyring = Keyring::bitcoin_builders().expect("keyring");
        let doubled = format!("{SUMS_ASC}\n{SUMS_ASC}");
        assert_eq!(keyring.signers(SUMS.as_bytes(), &doubled).len(), 8);
    }

    #[test]
    fn sums_are_parsed() {
        let entries = parse_sums(SUMS).expect("parse");
        let hash = listed_hash(&entries, "bitcoin-32.1-x86_64-linux-gnu.tar.gz").expect("listed");
        assert_eq!(
            to_hex(&hash),
            "61545c17c3120fb7412f896d248b11993af04ec8817aad3649c55b2afb044963"
        );
        assert!(listed_hash(&entries, "missing.tar.gz").is_err());
        assert!(parse_sums("nothex  file").is_err());
        assert!(parse_sums(&format!("{}  ", "0".repeat(64))).is_err());
    }

    #[test]
    fn hashes_are_checked() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a.txt");
        std::fs::write(&path, b"abc").expect("write");
        let mut expected = [0u8; 32];
        hex::decode_to_slice(
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            &mut expected,
        )
        .expect("hex");
        assert!(check_hash(&path, &expected).is_ok());
        expected[0] ^= 1;
        assert!(matches!(
            check_hash(&path, &expected),
            Err(VerifyError::HashMismatch { .. })
        ));
    }
}
