//! Metric history in SQLite with averaging of older data.
//!
//! Every sample goes into three resolutions at once: 1 minute (kept 2 days), 10 minutes
//! (kept 8 days) and 1 hour (kept 400 days). A bucket stores a sum and a count, so its value
//! is the average of the samples that fell into it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

/// Resolutions in seconds and how long each is kept.
const LEVELS: [(i64, i64); 3] = [(60, 2 * 86_400), (600, 8 * 86_400), (3_600, 400 * 86_400)];

/// Series names the collector records.
pub const SERIES: &[&str] = &[
    "blocks",
    "headers",
    "progress",
    "peers_in",
    "peers_out",
    "mempool_txs",
    "mempool_bytes",
    "mempool_min_fee",
    "fee_fast",
    "fee_medium",
    "fee_slow",
    "electrs_height",
    "electrs_clients",
    "cpu",
    "memory_used",
    "disk_used",
    "temperature",
];

/// Time range shown in charts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum Range {
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
}

impl Range {
    /// Resolution and length in seconds.
    fn window(self) -> (i64, i64) {
        match self {
            Self::Day => (60, 86_400),
            Self::Week => (600, 7 * 86_400),
            Self::Month => (3_600, 30 * 86_400),
        }
    }
}

/// Aligned series for a chart: one timestamp column and one value column per series.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct History {
    pub resolution: i64,
    pub timestamps: Vec<i64>,
    pub series: BTreeMap<String, Vec<Option<f64>>>,
}

/// Records one sample per series at time `at` (Unix seconds).
///
/// # Errors
/// Fails on database errors.
pub async fn record(db: &SqlitePool, at: i64, samples: &[(&str, f64)]) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    for (series, value) in samples.iter().filter(|(_, v)| v.is_finite()) {
        for (resolution, _) in LEVELS {
            sqlx::query(
                "INSERT INTO metric_samples (series, resolution, bucket, sum, count) \
                 VALUES (?, ?, ?, ?, 1) \
                 ON CONFLICT (series, resolution, bucket) \
                 DO UPDATE SET sum = sum + excluded.sum, count = count + 1",
            )
            .bind(series)
            .bind(resolution)
            .bind(at - at.rem_euclid(resolution))
            .bind(value)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await
}

/// Deletes buckets older than each resolution's retention.
///
/// # Errors
/// Fails on database errors.
pub async fn prune(db: &SqlitePool, now: i64) -> sqlx::Result<u64> {
    let mut removed = 0;
    for (resolution, keep) in LEVELS {
        removed += sqlx::query("DELETE FROM metric_samples WHERE resolution = ? AND bucket < ?")
            .bind(resolution)
            .bind(now - keep)
            .execute(db)
            .await?
            .rows_affected();
    }
    Ok(removed)
}

/// Loads `series` for `range` ending at `now`.
///
/// # Errors
/// Fails on database errors.
pub async fn load(
    db: &SqlitePool,
    range: Range,
    series: &[&str],
    now: i64,
) -> sqlx::Result<History> {
    let (resolution, length) = range.window();
    let since = now - length;
    let mut by_series: BTreeMap<String, BTreeMap<i64, f64>> = BTreeMap::new();
    let mut buckets = std::collections::BTreeSet::new();
    for name in series {
        let rows: Vec<(i64, f64, i64)> = sqlx::query_as(
            "SELECT bucket, sum, count FROM metric_samples \
             WHERE series = ? AND resolution = ? AND bucket >= ? ORDER BY bucket",
        )
        .bind(name)
        .bind(resolution)
        .bind(since)
        .fetch_all(db)
        .await?;
        let values = by_series.entry((*name).to_owned()).or_default();
        for (bucket, sum, count) in rows {
            if count > 0 {
                #[allow(clippy::cast_precision_loss, reason = "sample counts are small")]
                values.insert(bucket, sum / count as f64);
                buckets.insert(bucket);
            }
        }
    }
    let timestamps: Vec<i64> = buckets.into_iter().collect();
    let series = by_series
        .into_iter()
        .map(|(name, values)| {
            let column = timestamps.iter().map(|t| values.get(t).copied()).collect();
            (name, column)
        })
        .collect();
    Ok(History {
        resolution,
        timestamps,
        series,
    })
}

/// Seconds until `available` bytes run out, from the growth of `disk_used` over the past week.
///
/// # Errors
/// Fails on database errors.
pub async fn disk_full_in(db: &SqlitePool, available: u64, now: i64) -> sqlx::Result<Option<u64>> {
    let history = load(db, Range::Week, &["disk_used"], now).await?;
    let points: Vec<(f64, f64)> = history
        .timestamps
        .iter()
        .zip(history.series.get("disk_used").into_iter().flatten())
        .filter_map(|(t, v)| {
            #[allow(clippy::cast_precision_loss, reason = "timestamps fit in f64")]
            v.map(|v| (*t as f64, v))
        })
        .collect();
    Ok(slope(&points).and_then(|bytes_per_second| {
        #[allow(clippy::cast_precision_loss, reason = "estimate only")]
        let seconds = available as f64 / bytes_per_second;
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked range"
        )]
        (bytes_per_second > 0.0 && seconds.is_finite() && seconds < 1e10).then_some(seconds as u64)
    }))
}

/// Least-squares slope; needs at least a day of data so short spikes do not mislead.
fn slope(points: &[(f64, f64)]) -> Option<f64> {
    let (first, last) = (points.first()?, points.last()?);
    if points.len() < 3 || last.0 - first.0 < 86_400.0 {
        return None;
    }
    #[allow(clippy::cast_precision_loss, reason = "few points")]
    let n = points.len() as f64;
    let mean_x = points.iter().map(|p| p.0).sum::<f64>() / n;
    let mean_y = points.iter().map(|p| p.1).sum::<f64>() / n;
    let cov: f64 = points.iter().map(|p| (p.0 - mean_x) * (p.1 - mean_y)).sum();
    let var: f64 = points.iter().map(|p| (p.0 - mean_x).powi(2)).sum();
    (var > 0.0).then(|| cov / var)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn averages_into_buckets_and_aligns_series() {
        let db = crate::db::open_in_memory().await.unwrap();
        let t0 = 1_700_000_040; // multiple of 60
        record(&db, t0, &[("cpu", 10.0), ("blocks", 100.0)])
            .await
            .unwrap();
        record(&db, t0 + 30, &[("cpu", 20.0)]).await.unwrap();
        record(
            &db,
            t0 + 60,
            &[("cpu", 40.0), ("blocks", 101.0), ("bad", f64::NAN)],
        )
        .await
        .unwrap();

        let day = load(&db, Range::Day, &["cpu", "blocks"], t0 + 120)
            .await
            .unwrap();
        assert_eq!(day.resolution, 60);
        assert_eq!(day.timestamps, vec![t0, t0 + 60]);
        assert_eq!(day.series["cpu"], vec![Some(15.0), Some(40.0)]);
        assert_eq!(day.series["blocks"], vec![Some(100.0), Some(101.0)]);

        let month = load(&db, Range::Month, &["cpu"], t0 + 120).await.unwrap();
        assert_eq!(month.timestamps.len(), 1);
        let avg = month.series["cpu"][0].unwrap();
        assert!((avg - 70.0 / 3.0).abs() < 1e-9);

        // Two days later the minute buckets are gone, the hourly one stays.
        prune(&db, t0 + 3 * 86_400).await.unwrap();
        let day = load(&db, Range::Day, &["cpu"], t0 + 120).await.unwrap();
        assert_eq!(day.timestamps, Vec::<i64>::new());
        let month = load(&db, Range::Month, &["cpu"], t0 + 3 * 86_400)
            .await
            .unwrap();
        assert_eq!(month.timestamps.len(), 1);
    }

    #[tokio::test]
    async fn estimates_when_the_disk_fills() {
        let db = crate::db::open_in_memory().await.unwrap();
        let start = 1_700_000_000 - 1_700_000_000 % 600;
        // 1 GB per day.
        for i in 0..=(3 * 144) {
            let t = start + i * 600;
            #[allow(clippy::cast_precision_loss)]
            let used = 500e9 + (i as f64) * 1e9 / 144.0;
            record(&db, t, &[("disk_used", used)]).await.unwrap();
        }
        let now = start + 3 * 86_400;
        let left = disk_full_in(&db, 10_000_000_000, now)
            .await
            .unwrap()
            .unwrap();
        // About 10 days.
        assert!((9 * 86_400..11 * 86_400).contains(&left), "{left}");
        assert_eq!(slope(&[(0.0, 1.0), (10.0, 2.0)]), None);
    }
}
