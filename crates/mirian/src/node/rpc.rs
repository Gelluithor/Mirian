//! Thin Bitcoin Core JSON-RPC client with cookie authentication.
//!
//! The cookie is read on every call because Bitcoin Core rewrites it on each start. Its
//! contents never appear in logs or errors.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Default timeout of one RPC call.
const TIMEOUT: Duration = Duration::from_secs(10);
/// Bitcoin Core's "still starting" error code.
const RPC_IN_WARMUP: i64 = -28;

/// Why an RPC call failed, in terms a user can act on.
#[derive(Debug, thiserror::Error)]
pub enum RpcError {
    #[error("cannot read the cookie file {}: {source}", path.display())]
    Cookie {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the cookie file {} has an unexpected format", .0.display())]
    CookieFormat(PathBuf),
    #[error("Bitcoin Core does not respond on {0}")]
    Unreachable(SocketAddr),
    #[error(
        "Bitcoin Core rejected the cookie (was the node restarted with another data directory?)"
    )]
    Unauthorized,
    #[error("Bitcoin Core is starting: {0}")]
    Warmup(String),
    #[error("Bitcoin Core returned error {code}: {message}")]
    Rpc { code: i64, message: String },
    #[error("unexpected response from Bitcoin Core: {0}")]
    Invalid(String),
}

impl RpcError {
    /// Short machine-readable state for the UI.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Cookie { .. } | Self::CookieFormat(_) => "cookie_unreadable",
            Self::Unreachable(_) => "unreachable",
            Self::Unauthorized => "unauthorized",
            Self::Warmup(_) => "starting",
            Self::Rpc { .. } | Self::Invalid(_) => "error",
        }
    }
}

/// JSON-RPC client for one Bitcoin Core instance on loopback.
#[derive(Debug, Clone)]
pub struct RpcClient {
    http: reqwest::Client,
    addr: SocketAddr,
    url: String,
    cookie: PathBuf,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Deserialize)]
struct Response {
    #[serde(default)]
    result: Value,
    #[serde(default)]
    error: Option<ErrorObject>,
}

#[derive(Debug, Deserialize)]
struct ErrorObject {
    code: i64,
    message: String,
}

impl RpcClient {
    /// Creates a client.
    ///
    /// # Errors
    /// Fails when the HTTP client cannot be built.
    pub fn new(addr: SocketAddr, cookie: PathBuf) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(TIMEOUT)
            .connect_timeout(Duration::from_secs(3))
            .build()?;
        Ok(Self {
            http,
            addr,
            url: format!("http://{addr}/"),
            cookie,
        })
    }

    /// Cookie file this client authenticates with.
    pub fn cookie_path(&self) -> &Path {
        &self.cookie
    }

    async fn credentials(&self) -> Result<(String, String), RpcError> {
        let text = tokio::fs::read_to_string(&self.cookie)
            .await
            .map_err(|source| RpcError::Cookie {
                path: self.cookie.clone(),
                source,
            })?;
        let (user, pass) = text
            .trim()
            .split_once(':')
            .ok_or_else(|| RpcError::CookieFormat(self.cookie.clone()))?;
        Ok((user.to_owned(), pass.to_owned()))
    }

    /// Calls `method` and deserializes the result.
    ///
    /// # Errors
    /// See [`RpcError`].
    pub async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> Result<T, RpcError> {
        let (user, pass) = self.credentials().await?;
        let body = json!({
            "jsonrpc": "1.0",
            "id": NEXT_ID.fetch_add(1, Ordering::Relaxed),
            "method": method,
            "params": params,
        });
        let response = self
            .http
            .post(&self.url)
            .basic_auth(user, Some(pass))
            .json(&body)
            .send()
            .await
            .map_err(|_| RpcError::Unreachable(self.addr))?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(RpcError::Unauthorized);
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|_| RpcError::Unreachable(self.addr))?;
        let parsed: Response = serde_json::from_slice(&bytes)
            .map_err(|_| RpcError::Invalid(format!("HTTP {status} without a JSON-RPC body")))?;
        if let Some(err) = parsed.error {
            return Err(if err.code == RPC_IN_WARMUP {
                RpcError::Warmup(err.message)
            } else {
                RpcError::Rpc {
                    code: err.code,
                    message: err.message,
                }
            });
        }
        serde_json::from_value(parsed.result)
            .map_err(|e| RpcError::Invalid(format!("{method}: {e}")))
    }

    /// `getblockchaininfo`.
    ///
    /// # Errors
    /// See [`RpcError`].
    pub async fn blockchain_info(&self) -> Result<BlockchainInfo, RpcError> {
        self.call("getblockchaininfo", json!([])).await
    }

    /// `getnetworkinfo`.
    ///
    /// # Errors
    /// See [`RpcError`].
    pub async fn network_info(&self) -> Result<NetworkInfo, RpcError> {
        self.call("getnetworkinfo", json!([])).await
    }

    /// `getmempoolinfo`.
    ///
    /// # Errors
    /// See [`RpcError`].
    pub async fn mempool_info(&self) -> Result<MempoolInfo, RpcError> {
        self.call("getmempoolinfo", json!([])).await
    }

    /// `getpeerinfo`.
    ///
    /// # Errors
    /// See [`RpcError`].
    pub async fn peer_info(&self) -> Result<Vec<PeerInfo>, RpcError> {
        self.call("getpeerinfo", json!([])).await
    }

    /// `estimatesmartfee <blocks>`; the fee rate is in BTC/kvB.
    ///
    /// # Errors
    /// See [`RpcError`].
    pub async fn estimate_smart_fee(&self, blocks: u16) -> Result<SmartFee, RpcError> {
        self.call("estimatesmartfee", json!([blocks])).await
    }

    /// `uptime` in seconds.
    ///
    /// # Errors
    /// See [`RpcError`].
    pub async fn uptime(&self) -> Result<u64, RpcError> {
        self.call("uptime", json!([])).await
    }
}

/// Part of `getblockchaininfo`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlockchainInfo {
    pub chain: String,
    pub blocks: u64,
    pub headers: u64,
    pub bestblockhash: String,
    pub difficulty: f64,
    /// Timestamp of the best block (Bitcoin Core 23+).
    pub time: Option<i64>,
    pub mediantime: i64,
    pub verificationprogress: f64,
    pub initialblockdownload: bool,
    pub size_on_disk: u64,
    pub pruned: bool,
    #[serde(skip_serializing)]
    pub warnings: Value,
}

/// Part of `getnetworkinfo`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkInfo {
    pub version: u64,
    pub subversion: String,
    pub connections: u32,
    pub connections_in: u32,
    pub connections_out: u32,
    pub networkactive: bool,
    pub relayfee: f64,
    #[serde(skip_serializing)]
    pub warnings: Value,
}

/// Part of `getmempoolinfo`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MempoolInfo {
    pub loaded: bool,
    pub size: u64,
    pub bytes: u64,
    pub usage: u64,
    pub maxmempool: u64,
    /// BTC/kvB.
    pub mempoolminfee: f64,
}

/// Part of one `getpeerinfo` entry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PeerInfo {
    pub id: i64,
    pub addr: String,
    /// `ipv4`, `ipv6`, `onion`, `i2p`, `cjdns` or `not_publicly_routable`.
    pub network: String,
    pub inbound: bool,
    pub connection_type: String,
    pub subver: String,
    pub version: u64,
    pub conntime: i64,
    pub pingtime: Option<f64>,
    pub bytessent: u64,
    pub bytesrecv: u64,
    pub synced_blocks: i64,
}

/// `estimatesmartfee` result.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SmartFee {
    /// BTC/kvB; missing while the node lacks data.
    pub feerate: Option<f64>,
    pub blocks: u32,
}

/// Bitcoin Core `warnings` is a string before v28 and a list since.
pub fn warnings(value: &Value) -> Vec<String> {
    match value {
        Value::String(s) if !s.is_empty() => vec![s.clone()],
        Value::Array(items) => items
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// Human version from `getnetworkinfo.version`, e.g. `320100` → `32.1.0`.
pub fn version_string(version: u64) -> String {
    let major = version / 10_000;
    let minor = version / 100 % 100;
    let patch = version % 100;
    format!("{major}.{minor}.{patch}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Json;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::post;
    use base64::Engine;

    async fn fake_node(headers: HeaderMap, Json(req): Json<Value>) -> (StatusCode, String) {
        let expected = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("__cookie__:secret")
        );
        if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(expected.as_str()) {
            return (StatusCode::UNAUTHORIZED, String::new());
        }
        let id = req["id"].clone();
        match req["method"].as_str() {
            Some("getblockchaininfo") => (
                StatusCode::OK,
                json!({"result": {"chain": "regtest", "blocks": 101, "headers": 101,
                    "verificationprogress": 1.0, "warnings": ["careful"], "extra": true},
                    "error": null, "id": id})
                .to_string(),
            ),
            Some("uptime") => (
                StatusCode::SERVICE_UNAVAILABLE,
                json!({"result": null, "error": {"code": -28, "message": "Loading block index…"}, "id": id})
                    .to_string(),
            ),
            _ => (
                StatusCode::NOT_FOUND,
                json!({"result": null, "error": {"code": -32601, "message": "Method not found"}, "id": id})
                    .to_string(),
            ),
        }
    }

    async fn start() -> (SocketAddr, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = axum::Router::new().route("/", post(fake_node));
        tokio::spawn(async move { axum::serve(listener, app).await });
        (addr, dir)
    }

    #[tokio::test]
    async fn reads_cookie_and_maps_errors() {
        let (addr, dir) = start().await;
        let cookie = dir.path().join(".cookie");
        let client = RpcClient::new(addr, cookie.clone()).unwrap();

        let missing = client.blockchain_info().await;
        assert!(matches!(missing, Err(RpcError::Cookie { .. })));

        std::fs::write(&cookie, "__cookie__:wrong\n").unwrap();
        assert!(matches!(
            client.blockchain_info().await,
            Err(RpcError::Unauthorized)
        ));

        std::fs::write(&cookie, "__cookie__:secret\n").unwrap();
        let info = client.blockchain_info().await.unwrap();
        assert_eq!(info.chain, "regtest");
        assert_eq!(info.blocks, 101);
        assert_eq!(warnings(&info.warnings), vec!["careful".to_owned()]);

        assert!(matches!(client.uptime().await, Err(RpcError::Warmup(_))));
        let err = client.peer_info().await;
        assert!(matches!(err, Err(RpcError::Rpc { code: -32601, .. })));
        // The secret never shows up in error messages.
        assert!(!format!("{err:?}").contains("secret"));
    }

    #[tokio::test]
    async fn unreachable_node() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let dir = tempfile::tempdir().unwrap();
        let cookie = dir.path().join(".cookie");
        std::fs::write(&cookie, "a:b").unwrap();
        let client = RpcClient::new(addr, cookie).unwrap();
        let err = client.uptime().await;
        assert_eq!(err.map_err(|e| e.code()).err(), Some("unreachable"));
    }

    #[test]
    fn helpers() {
        assert_eq!(version_string(320_100), "32.1.0");
        assert_eq!(warnings(&json!("")), Vec::<String>::new());
        assert_eq!(warnings(&json!("x")), vec!["x".to_owned()]);
    }
}
