//! Minimal Electrum protocol client: server version and the tip electrs serves.

use std::net::SocketAddr;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(8);
/// Longest response line accepted (a header subscription is ~200 bytes).
const MAX_LINE: u64 = 64 * 1024;
/// Electrum protocol version the panel speaks.
const PROTOCOL: &str = "1.4";

/// What electrs reports about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ElectrumStatus {
    /// e.g. `electrs/0.12.1`.
    pub server_version: String,
    pub protocol: String,
    /// Height of the newest block electrs has indexed and serves.
    pub height: u64,
}

/// Why electrs could not be queried.
#[derive(Debug, thiserror::Error)]
pub enum ElectrumError {
    #[error("electrs does not accept connections on {0}")]
    Unreachable(SocketAddr),
    #[error("electrs on {0} did not answer in time")]
    Timeout(SocketAddr),
    #[error("unexpected answer from electrs: {0}")]
    Protocol(String),
}

impl ElectrumError {
    /// Short machine-readable state for the UI.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unreachable(_) => "unreachable",
            Self::Timeout(_) => "timeout",
            Self::Protocol(_) => "error",
        }
    }
}

/// Asks electrs for its version and current tip.
///
/// # Errors
/// See [`ElectrumError`].
pub async fn query(addr: SocketAddr) -> Result<ElectrumStatus, ElectrumError> {
    tokio::time::timeout(TOTAL_TIMEOUT, query_inner(addr))
        .await
        .map_err(|_| ElectrumError::Timeout(addr))?
}

async fn query_inner(addr: SocketAddr) -> Result<ElectrumStatus, ElectrumError> {
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr))
        .await
        .map_err(|_| ElectrumError::Timeout(addr))?
        .map_err(|_| ElectrumError::Unreachable(addr))?;
    stream.set_nodelay(true).ok();
    let (read, mut write) = stream.into_split();

    let client = concat!("mirian/", env!("CARGO_PKG_VERSION"));
    let requests = format!(
        "{}\n{}\n",
        json!({"jsonrpc": "2.0", "id": 0, "method": "server.version", "params": [client, PROTOCOL]}),
        json!({"jsonrpc": "2.0", "id": 1, "method": "blockchain.headers.subscribe", "params": []}),
    );
    write
        .write_all(requests.as_bytes())
        .await
        .map_err(|_| ElectrumError::Unreachable(addr))?;

    let mut reader = BufReader::new(read);
    let mut version: Option<(String, String)> = None;
    let mut height: Option<u64> = None;
    // A few extra lines tolerate notifications arriving in between.
    for _ in 0..8 {
        if let (Some((server_version, protocol)), Some(height)) = (&version, height) {
            return Ok(ElectrumStatus {
                server_version: server_version.clone(),
                protocol: protocol.clone(),
                height,
            });
        }
        let mut line = String::new();
        let n = (&mut reader)
            .take(MAX_LINE)
            .read_line(&mut line)
            .await
            .map_err(|e| ElectrumError::Protocol(e.to_string()))?;
        if n == 0 {
            return Err(ElectrumError::Protocol("connection closed".into()));
        }
        if !line.ends_with('\n') {
            return Err(ElectrumError::Protocol("response line too long".into()));
        }
        let msg: Value =
            serde_json::from_str(&line).map_err(|_| ElectrumError::Protocol("not JSON".into()))?;
        if let Some(err) = msg.get("error").filter(|e| !e.is_null()) {
            let text = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("error")
                .to_owned();
            return Err(ElectrumError::Protocol(text));
        }
        match msg.get("id").and_then(Value::as_u64) {
            Some(0) => version = Some(parse_version(&msg["result"])?),
            Some(1) => height = Some(parse_height(&msg["result"])?),
            _ => {}
        }
    }
    Err(ElectrumError::Protocol("no answer to the requests".into()))
}

fn parse_version(result: &Value) -> Result<(String, String), ElectrumError> {
    let pair = result
        .as_array()
        .filter(|a| a.len() == 2)
        .ok_or_else(|| ElectrumError::Protocol("bad server.version".into()))?;
    let text = |v: &Value| v.as_str().unwrap_or_default().chars().take(64).collect();
    Ok((text(&pair[0]), text(&pair[1])))
}

fn parse_height(result: &Value) -> Result<u64, ElectrumError> {
    result
        .get("height")
        .and_then(Value::as_u64)
        .ok_or_else(|| ElectrumError::Protocol("bad blockchain.headers.subscribe".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    async fn fake_server(answer: &'static str) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut lines = BufReader::new(read).lines();
            // Wait for both requests, then answer.
            lines.next_line().await.ok();
            lines.next_line().await.ok();
            write.write_all(answer.as_bytes()).await.ok();
        });
        addr
    }

    #[tokio::test]
    async fn reads_version_and_height_in_any_order() {
        let addr = fake_server(concat!(
            r#"{"jsonrpc":"2.0","id":1,"result":{"height":150,"hex":"00"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"blockchain.headers.subscribe","params":[]}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":0,"result":["electrs/0.12.1","1.4"]}"#,
            "\n"
        ))
        .await;
        let status = query(addr).await.unwrap();
        assert_eq!(status.server_version, "electrs/0.12.1");
        assert_eq!(status.protocol, "1.4");
        assert_eq!(status.height, 150);
    }

    #[tokio::test]
    async fn reports_errors() {
        let addr = fake_server(concat!(
            r#"{"jsonrpc":"2.0","id":0,"error":{"code":1,"message":"unsupported"}}"#,
            "\n"
        ))
        .await;
        let err = query(addr).await.unwrap_err();
        assert!(matches!(err, ElectrumError::Protocol(ref m) if m == "unsupported"));

        let addr = fake_server("").await;
        assert_eq!(query(addr).await.unwrap_err().code(), "error");

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed = listener.local_addr().unwrap();
        drop(listener);
        assert_eq!(query(closed).await.unwrap_err().code(), "unreachable");
    }
}
