//! Downloads for the wizard: release listings, archives and signatures.
//!
//! Files land in the panel's own downloads directory, laid out the way
//! mirian-helper expects them. Nothing here is trusted: the helper
//! verifies signatures and checksums after copying the files.

use std::path::{Path, PathBuf};

use tokio::io::AsyncWriteExt;

use super::requirements::{ChainSize, FALLBACK_MAINNET, parse_chain_size};

/// Where releases come from. Tests point these at a local server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sources {
    /// Bitcoin Core releases (`<base>/bin/bitcoin-core-<version>/`).
    pub bitcoin: String,
    /// Rust toolchain releases (`<base>/dist/`).
    pub rust: String,
    /// Chart with the current blockchain size; `None` uses the built-in figure.
    pub chain_size: Option<String>,
    /// crates.io, for the latest electrs release; `None` never checks.
    pub crates: Option<String>,
    /// Mirian's GitHub releases (`<base>/latest`, `<base>/download/v<version>/`);
    /// `None` never checks.
    pub mirian: Option<String>,
}

impl Default for Sources {
    fn default() -> Self {
        Self {
            bitcoin: "https://bitcoincore.org".to_owned(),
            rust: "https://static.rust-lang.org".to_owned(),
            chain_size: Some(
                "https://api.blockchain.info/charts/blocks-size?timespan=2weeks&format=json&sampled=true"
                    .to_owned(),
            ),
            crates: Some("https://crates.io".to_owned()),
            mirian: Some(MIRIAN_RELEASES.to_owned()),
        }
    }
}

/// Where Mirian's own releases are published.
pub const MIRIAN_RELEASES: &str = "https://github.com/Gelluithor/Mirian/releases";

/// Largest file the panel downloads (the Rust compiler is about 150 MB).
const MAX_DOWNLOAD: u64 = 1024 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("{url}: {message}")]
    Http { url: String, message: String },
    #[error("{0} is larger than expected")]
    TooLarge(String),
    #[error("no Bitcoin Core release was found")]
    NoRelease,
    #[error("could not save {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

fn http(url: &str, e: impl std::fmt::Display) -> DownloadError {
    DownloadError::Http {
        url: url.to_owned(),
        message: e.to_string(),
    }
}

/// An HTTP client for downloads, with a user agent that names no one.
pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("mirian/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(20))
        .read_timeout(std::time::Duration::from_secs(60))
        .build()
        .unwrap_or_default()
}

/// Release versions in a `bitcoin-core-<version>/` directory listing,
/// newest first. Release candidates live inside these directories, so
/// every listed version still needs its `SHA256SUMS` checked.
#[must_use]
pub fn parse_versions(listing: &str) -> Vec<String> {
    let mut versions: Vec<(Vec<u32>, String)> = listing
        .split("bitcoin-core-")
        .skip(1)
        .filter_map(|rest| {
            let version = rest.split('/').next()?;
            let parts: Option<Vec<u32>> = version.split('.').map(|p| p.parse().ok()).collect();
            let parts = parts?;
            (2..=3)
                .contains(&parts.len())
                .then(|| (parts, version.to_owned()))
        })
        .collect();
    versions.sort();
    versions.dedup();
    versions.into_iter().rev().map(|(_, v)| v).collect()
}

/// The newest Bitcoin Core release with published checksums.
///
/// # Errors
/// Fails when the release server cannot be reached or lists no release.
pub async fn latest_bitcoin(
    client: &reqwest::Client,
    sources: &Sources,
) -> Result<String, DownloadError> {
    let url = format!("{}/bin/", sources.bitcoin);
    let listing = client
        .get(&url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| http(&url, e))?
        .text()
        .await
        .map_err(|e| http(&url, e))?;
    for version in parse_versions(&listing).into_iter().take(4) {
        let sums = format!("{}/bin/bitcoin-core-{version}/SHA256SUMS", sources.bitcoin);
        let found = client
            .head(&sums)
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
        if found {
            return Ok(version);
        }
    }
    Err(DownloadError::NoRelease)
}

/// The newest stable electrs release on crates.io.
///
/// # Errors
/// Fails when crates.io cannot be reached or answers unexpectedly.
pub async fn latest_electrs(
    client: &reqwest::Client,
    sources: &Sources,
) -> Result<String, DownloadError> {
    #[derive(serde::Deserialize)]
    struct Answer {
        #[serde(rename = "crate")]
        krate: Crate,
    }
    #[derive(serde::Deserialize)]
    struct Crate {
        max_stable_version: String,
    }
    let Some(base) = &sources.crates else {
        return Err(DownloadError::NoRelease);
    };
    let url = format!("{base}/api/v1/crates/electrs");
    let answer: Answer = client
        .get(&url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| http(&url, e))?
        .json()
        .await
        .map_err(|e| http(&url, e))?;
    let version = answer.krate.max_stable_version;
    if is_release(&version) {
        Ok(version)
    } else {
        Err(DownloadError::NoRelease)
    }
}

/// A plain release version: two or three dot-separated numbers.
#[must_use]
pub fn is_release(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    (2..=3).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 4 && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether release `candidate` is newer than `current` (`32.1` = `32.1.0`).
#[must_use]
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let key = |v: &str| {
        let mut parts: Vec<u32> = v.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        parts.resize(3, 0);
        parts
    };
    key(candidate) > key(current)
}

/// The current blockchain size, or the built-in figure when offline.
pub async fn chain_size(client: &reqwest::Client, sources: &Sources) -> ChainSize {
    let Some(url) = &sources.chain_size else {
        return FALLBACK_MAINNET;
    };
    let fetched = async {
        let text = client
            .get(url)
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .text()
            .await
            .ok()?;
        parse_chain_size(&text)
    };
    fetched.await.unwrap_or(FALLBACK_MAINNET)
}

/// One file to download: its URL and where it goes below the downloads directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub url: String,
    pub path: PathBuf,
}

/// The Bitcoin Core files for this machine.
///
/// # Errors
/// Fails on machines Bitcoin Core publishes no binaries for.
pub fn bitcoin_items(sources: &Sources, version: &str) -> Result<Vec<Item>, String> {
    let archive = mirian_helper::install::bitcoin_archive(version).map_err(|e| e.message)?;
    let dir = format!("bitcoin-core-{version}");
    Ok(["SHA256SUMS", "SHA256SUMS.asc", archive.as_str()]
        .iter()
        .map(|name| Item {
            url: format!("{}/bin/{dir}/{name}", sources.bitcoin),
            path: Path::new(&dir).join(name),
        })
        .collect())
}

/// The Rust toolchain files (archives and signatures) for this machine.
///
/// # Errors
/// Fails on machines the toolchain is not built for here.
pub fn rust_items(sources: &Sources, version: &str) -> Result<Vec<Item>, String> {
    let dir = format!("rust-{version}");
    let mut items = Vec::new();
    for component in mirian_helper::install::RUST_COMPONENTS {
        let archive =
            mirian_helper::install::rust_archive(component, version).map_err(|e| e.message)?;
        for name in [archive.clone(), format!("{archive}.asc")] {
            items.push(Item {
                url: format!("{}/dist/{name}", sources.rust),
                path: Path::new(&dir).join(&name),
            });
        }
    }
    Ok(items)
}

/// Total size of `items`, from HEAD requests; `None` if any is unknown.
pub async fn total_size(client: &reqwest::Client, items: &[Item]) -> Option<u64> {
    let mut total = 0;
    for item in items {
        let response = client.head(&item.url).send().await.ok()?;
        // `content_length()` reflects the (empty) body of a HEAD response, so
        // read the header itself.
        let length = response
            .error_for_status()
            .ok()?
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)?
            .to_str()
            .ok()?
            .parse::<u64>()
            .ok()?;
        total += length;
    }
    Some(total)
}

/// Downloads `url` to `dest` (through a `.part` file), calling `progress`
/// with the bytes received so far.
///
/// # Errors
/// Fails on HTTP errors, files over 1 GiB and write errors.
pub async fn fetch(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    mut progress: impl FnMut(u64),
) -> Result<u64, DownloadError> {
    let io = |source| DownloadError::Io {
        path: dest.to_owned(),
        source,
    };
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(io)?;
    }
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| http(url, e))?;
    if response.content_length().is_some_and(|l| l > MAX_DOWNLOAD) {
        return Err(DownloadError::TooLarge(url.to_owned()));
    }
    let partial = dest.with_extension("part");
    let mut file = tokio::fs::File::create(&partial).await.map_err(io)?;
    let mut received = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(|e| http(url, e))? {
        received += chunk.len() as u64;
        if received > MAX_DOWNLOAD {
            return Err(DownloadError::TooLarge(url.to_owned()));
        }
        file.write_all(&chunk).await.map_err(io)?;
        progress(received);
    }
    file.flush().await.map_err(io)?;
    file.sync_all().await.map_err(io)?;
    drop(file);
    tokio::fs::rename(&partial, dest).await.map_err(io)?;
    Ok(received)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_versions_in_a_listing() {
        let listing = r#"<a href="bitcoin-core-0.9.0/">bitcoin-core-0.9.0/</a>
            <a href="bitcoin-core-31.3/">x</a> <a href="bitcoin-core-32.2/">x</a>
            <a href="bitcoin-core-32.1/">x</a> <a href="bitcoin-core-29.0rc1/">x</a>
            <a href="bitcoin-core-32.10/">x</a> <a href="../">..</a>"#;
        assert_eq!(
            parse_versions(listing),
            vec!["32.10", "32.2", "32.1", "31.3", "0.9.0"]
        );
        assert_eq!(parse_versions("nothing here"), Vec::<String>::new());
    }

    #[test]
    fn items_follow_the_helper_layout() {
        let sources = Sources::default();
        let Ok(items) = bitcoin_items(&sources, "32.1") else {
            return; // Unsupported machine.
        };
        assert_eq!(items.len(), 3);
        assert_eq!(
            items[0].url,
            "https://bitcoincore.org/bin/bitcoin-core-32.1/SHA256SUMS"
        );
        assert_eq!(items[1].path, Path::new("bitcoin-core-32.1/SHA256SUMS.asc"));
        let rust = rust_items(&sources, "1.99.1").expect("rust items");
        assert_eq!(rust.len(), 6);
        assert!(
            rust[1]
                .url
                .starts_with("https://static.rust-lang.org/dist/rustc-1.99.1-")
        );
        assert!(rust[1].url.ends_with(".tar.gz.asc"));
    }
}
