//! electrs Prometheus metrics (optional; the panel works without them).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Duration;

use serde::Serialize;

/// Largest metrics page accepted.
const MAX_BYTES: usize = 2 * 1024 * 1024;

/// The electrs metrics the panel shows.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ElectrsMetrics {
    /// Transactions electrs sees in the mempool.
    pub mempool_txs: Option<f64>,
    /// Indexed height, exported by electrs up to 0.11 (`electrs_index_height{type="tip"}`).
    pub index_height: Option<f64>,
    /// Electrum requests served since start.
    pub rpc_requests: Option<f64>,
    /// Mean duration of an Electrum request, in seconds.
    pub rpc_mean_seconds: Option<f64>,
    /// Whether electrs has finished its first sync step since it started. electrs 0.12
    /// accepts Electrum connections before that and panics if one asks for the tip, so
    /// the panel waits. Older versions export `index_height` instead and are always safe.
    #[serde(skip)]
    pub serving: bool,
}

/// One sample: metric name, labels and value.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub name: String,
    pub labels: HashMap<String, String>,
    pub value: f64,
}

/// Parses the Prometheus text exposition format, skipping lines it does not understand.
pub fn parse(text: &str) -> Vec<Sample> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(parse_line)
        .collect()
}

fn parse_line(line: &str) -> Option<Sample> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let split_at = if let Some(open) = line.find('{') {
        open + line[open..].find('}')? + 1
    } else {
        line.find(char::is_whitespace)?
    };
    let (series, rest) = line.split_at(split_at);
    let value: f64 = rest.split_whitespace().next()?.parse().ok()?;
    let (name, labels) = match series.split_once('{') {
        Some((name, labels)) => (name, parse_labels(labels.strip_suffix('}')?)),
        None => (series, HashMap::new()),
    };
    Some(Sample {
        name: name.to_owned(),
        labels,
        value,
    })
}

fn parse_labels(text: &str) -> HashMap<String, String> {
    let mut labels = HashMap::new();
    let mut rest = text;
    while let Some(eq) = rest.find('=') {
        let key = rest[..eq].trim().trim_start_matches(',').trim().to_owned();
        let after = &rest[eq + 1..];
        let Some(value_start) = after.strip_prefix('"') else {
            break;
        };
        let mut value = String::new();
        let mut chars = value_start.char_indices();
        let mut end = value_start.len();
        while let Some((i, c)) = chars.next() {
            match c {
                '\\' => {
                    if let Some((_, escaped)) = chars.next() {
                        value.push(if escaped == 'n' { '\n' } else { escaped });
                    }
                }
                '"' => {
                    end = i + 1;
                    break;
                }
                c => value.push(c),
            }
        }
        labels.insert(key, value);
        rest = &value_start[end.min(value_start.len())..];
    }
    labels
}

/// Extracts the panel's metrics from parsed samples.
pub fn summarize(samples: &[Sample]) -> ElectrsMetrics {
    let sum = |name: &str| {
        let mut found = false;
        let total = samples
            .iter()
            .filter(|s| s.name == name)
            .inspect(|_| found = true)
            .map(|s| s.value)
            .sum::<f64>();
        found.then_some(total)
    };
    let index_height = samples
        .iter()
        .find(|s| {
            s.name == "electrs_index_height" && s.labels.get("type").is_none_or(|t| t == "tip")
        })
        .map(|s| s.value);
    let requests = sum("electrs_rpc_duration_count");
    let seconds = sum("electrs_rpc_duration_sum");
    let synced = samples.iter().any(|s| {
        s.name == "electrs_server_loop_duration_count"
            && s.labels.get("step").is_some_and(|t| t == "sync")
            && s.value > 0.0
    });
    ElectrsMetrics {
        serving: synced || index_height.is_some(),
        mempool_txs: sum("electrs_mempool_txs_count"),
        index_height,
        rpc_requests: requests,
        rpc_mean_seconds: match (requests, seconds) {
            (Some(n), Some(s)) if n > 0.0 => Some(s / n),
            _ => None,
        },
    }
}

/// Fetches and summarizes electrs metrics.
///
/// # Errors
/// Fails when electrs does not answer or the page is too large.
pub async fn fetch(http: &reqwest::Client, addr: SocketAddr) -> anyhow::Result<ElectrsMetrics> {
    let response = http
        .get(format!("http://{addr}/metrics"))
        .timeout(Duration::from_secs(5))
        .send()
        .await?
        .error_for_status()?;
    if response
        .content_length()
        .is_some_and(|n| n > MAX_BYTES as u64)
    {
        anyhow::bail!("metrics page too large");
    }
    let bytes = response.bytes().await?;
    anyhow::ensure!(bytes.len() <= MAX_BYTES, "metrics page too large");
    Ok(summarize(&parse(&String::from_utf8_lossy(&bytes))))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"# HELP electrs_mempool_txs_count Total number of mempool transactions
# TYPE electrs_mempool_txs_count gauge
electrs_mempool_txs_count{fee_rate="[                   0,                    1)"} 2
electrs_mempool_txs_count{fee_rate="[                   1,                    2)"} 5
electrs_rpc_duration_count{method="server.version"} 3
electrs_rpc_duration_count{method="blockchain.headers.subscribe"} 1
electrs_rpc_duration_sum{method="server.version"} 0.002
electrs_rpc_duration_sum{method="blockchain.headers.subscribe"} 0.006
electrs_index_height{type="tip"} 840000
weird line without value
escaped{a="x\"y",b="z"} 1e3
"#;

    #[test]
    fn parses_electrs_page() {
        let samples = parse(PAGE);
        let m = summarize(&samples);
        assert_eq!(m.mempool_txs, Some(7.0));
        assert_eq!(m.index_height, Some(840_000.0));
        assert_eq!(m.rpc_requests, Some(4.0));
        assert!(m.rpc_mean_seconds.is_some_and(|s| (s - 0.002).abs() < 1e-9));
        let escaped = samples
            .iter()
            .find(|s| s.name == "escaped")
            .map(|s| s.labels.clone());
        assert_eq!(
            escaped
                .as_ref()
                .and_then(|l| l.get("a"))
                .map(String::as_str),
            Some("x\"y")
        );
        assert_eq!(
            escaped
                .as_ref()
                .and_then(|l| l.get("b"))
                .map(String::as_str),
            Some("z")
        );
    }

    #[test]
    fn missing_metrics_are_none() {
        let m = summarize(&parse("other_metric 1\n"));
        assert_eq!(m, ElectrsMetrics::default());
    }

    #[test]
    fn electrs_serves_only_after_its_first_sync() {
        let starting = "electrs_server_loop_duration_count{step=\"select\"} 0\n";
        assert!(!summarize(&parse(starting)).serving);
        let synced = "electrs_server_loop_duration_count{step=\"sync\"} 1\n";
        assert!(summarize(&parse(synced)).serving);
        // Older versions export the index height and need no waiting.
        assert!(summarize(&parse(PAGE)).serving);
    }
}
