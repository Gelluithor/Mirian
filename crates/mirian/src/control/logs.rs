//! Log lines from journald or from Bitcoin Core's `debug.log`, followed live.

use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

use super::{Service, Tools};

/// Longest message kept; longer ones are cut.
const MAX_MESSAGE: usize = 4096;
/// How much of a log file is read to find the last lines.
const TAIL_BYTES: u64 = 1024 * 1024;
/// Most lines sent in one batch.
const BATCH: usize = 250;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Error,
    Warning,
    Info,
    Debug,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogLine {
    /// Unix time in milliseconds, when known.
    pub at: Option<i64>,
    pub level: Level,
    pub message: String,
}

/// Where a service's log comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Journal(Service),
    File(PathBuf),
}

impl Source {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Journal(_) => "journal",
            Self::File(_) => "file",
        }
    }
}

/// What a log stream sends: batches of lines, then possibly a reason why it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Lines(Vec<LogLine>),
    End(&'static str),
}

/// Starts following a log: the last `lines` lines first, then new ones as they come.
/// The stream stops when the receiver is dropped.
pub fn follow(tools: &Tools, source: Source, lines: usize) -> mpsc::Receiver<Message> {
    let (tx, rx) = mpsc::channel(16);
    let tools = tools.clone();
    tokio::spawn(async move {
        let end = match source {
            Source::Journal(service) => follow_journal(&tools, service, lines, &tx).await,
            Source::File(path) => follow_file(&path, lines, &tx).await,
        };
        if let Some(reason) = end {
            let _ = tx.send(Message::End(reason)).await;
        }
    });
    rx
}

async fn follow_journal(
    tools: &Tools,
    service: Service,
    lines: usize,
    tx: &mpsc::Sender<Message>,
) -> Option<&'static str> {
    let Ok(mut child) = Command::new(&tools.journalctl)
        .args([
            &format!("--unit={}", service.unit()),
            "--output=json",
            &format!("--lines={lines}"),
            "--follow",
            "--no-pager",
            "--quiet",
        ])
        .env("SYSTEMD_PAGER", "")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
    else {
        return Some("journal_unavailable");
    };
    let Some(stdout) = child.stdout.take() else {
        return Some("journal_unavailable");
    };
    let mut reader = BufReader::new(stdout).lines();
    let mut batch = Vec::new();
    loop {
        let next = if batch.is_empty() {
            tokio::select! {
                line = reader.next_line() => Some(line),
                () = tx.closed() => return None,
            }
        } else {
            // Gather what arrives within a moment into one batch.
            tokio::time::timeout(Duration::from_millis(150), reader.next_line())
                .await
                .ok()
        };
        match next {
            Some(Ok(Some(line))) => {
                if let Some(parsed) = parse_journal(&line) {
                    batch.push(parsed);
                }
                if batch.len() < BATCH {
                    continue;
                }
            }
            Some(Ok(None) | Err(_)) => {
                if !batch.is_empty() {
                    let _ = tx.send(Message::Lines(std::mem::take(&mut batch))).await;
                }
                let status = child.wait().await.ok();
                return Some(if status.is_some_and(|s| s.success()) {
                    "ended"
                } else {
                    "journal_failed"
                });
            }
            None => {}
        }
        if !batch.is_empty()
            && tx
                .send(Message::Lines(std::mem::take(&mut batch)))
                .await
                .is_err()
        {
            return None;
        }
    }
}

async fn follow_file(
    path: &Path,
    lines: usize,
    tx: &mpsc::Sender<Message>,
) -> Option<&'static str> {
    let Ok(mut file) = tokio::fs::File::open(path).await else {
        return Some("file_unreadable");
    };
    let Ok(len) = file.metadata().await.map(|m| m.len()) else {
        return Some("file_unreadable");
    };
    let start = len.saturating_sub(TAIL_BYTES);
    if file.seek(SeekFrom::Start(start)).await.is_err() {
        return Some("file_unreadable");
    }
    let mut buffer = Vec::new();
    if file.read_to_end(&mut buffer).await.is_err() {
        return Some("file_unreadable");
    }
    let mut position = start + buffer.len() as u64;
    let mut pending;
    {
        let text = String::from_utf8_lossy(&buffer);
        let mut all: Vec<&str> = text.split('\n').collect();
        pending = all.pop().unwrap_or_default().to_owned();
        // Skip a partial first line when reading from the middle of the file.
        if start > 0 && !all.is_empty() {
            all.remove(0);
        }
        let first = all.len().saturating_sub(lines);
        let parsed: Vec<LogLine> = all[first..]
            .iter()
            .filter_map(|l| parse_debug_log(l))
            .collect();
        for chunk in parsed.chunks(BATCH) {
            if tx.send(Message::Lines(chunk.to_vec())).await.is_err() {
                return None;
            }
        }
    }

    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            () = tx.closed() => return None,
        }
        let Ok(meta) = tokio::fs::metadata(path).await else {
            continue;
        };
        if meta.len() < position {
            // The file was rotated or truncated: start again from its beginning.
            match tokio::fs::File::open(path).await {
                Ok(f) => file = f,
                Err(_) => continue,
            }
            position = 0;
            pending.clear();
        }
        if meta.len() == position {
            continue;
        }
        let mut chunk = Vec::new();
        if file.seek(SeekFrom::Start(position)).await.is_err()
            || file.read_to_end(&mut chunk).await.is_err()
        {
            return Some("file_unreadable");
        }
        position += chunk.len() as u64;
        pending.push_str(&String::from_utf8_lossy(&chunk));
        let Some(end) = pending.rfind('\n') else {
            continue;
        };
        let complete: String = pending.drain(..=end).collect();
        let batch: Vec<LogLine> = complete.lines().filter_map(parse_debug_log).collect();
        if !batch.is_empty() && tx.send(Message::Lines(batch)).await.is_err() {
            return None;
        }
    }
}

/// Parses one line of `journalctl --output=json`.
pub fn parse_journal(line: &str) -> Option<LogLine> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let message = match value.get("MESSAGE")? {
        serde_json::Value::String(s) => s.clone(),
        // Non-UTF-8 messages come as an array of bytes.
        serde_json::Value::Array(bytes) => {
            let bytes: Vec<u8> = bytes
                .iter()
                .filter_map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok()))
                .collect();
            String::from_utf8_lossy(&bytes).into_owned()
        }
        _ => return None,
    };
    let at = value
        .get("__REALTIME_TIMESTAMP")
        .and_then(|v| v.as_str())
        .and_then(|v| v.parse::<i64>().ok())
        .map(|micros| micros / 1000);
    let priority = value
        .get("PRIORITY")
        .and_then(|v| v.as_str())
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(6);
    let level = level_in_message(&message).unwrap_or(match priority {
        0..=3 => Level::Error,
        4 => Level::Warning,
        5 | 6 => Level::Info,
        _ => Level::Debug,
    });
    Some(LogLine {
        at,
        level,
        message: truncate(message.trim_end()),
    })
}

/// Parses one line of Bitcoin Core's `debug.log`, such as
/// `2026-12-14T22:00:01Z [net:warning] message`.
pub fn parse_debug_log(line: &str) -> Option<LogLine> {
    let line = line.trim_end();
    if line.trim().is_empty() {
        return None;
    }
    let (at, rest) = match line.split_once(' ') {
        Some((stamp, rest)) => match parse_timestamp(stamp) {
            Some(at) => (Some(at), rest),
            None => (None, line),
        },
        None => (None, line),
    };
    let mut level = Level::Info;
    let mut message = rest;
    // Skip "[thread]" or "[category:level]" tags; a level in one of them decides it.
    while let Some((inside, after)) = message.strip_prefix('[').and_then(|m| m.split_once("] ")) {
        let name = inside.rsplit(':').next().unwrap_or(inside);
        match name {
            "error" => level = Level::Error,
            "warning" => level = Level::Warning,
            "debug" | "trace" => level = Level::Debug,
            _ => {}
        }
        message = after;
    }
    let lower = message.to_ascii_lowercase();
    if lower.starts_with("error") {
        level = Level::Error;
    } else if lower.starts_with("warning") && level > Level::Warning {
        level = Level::Warning;
    }
    Some(LogLine {
        at,
        level,
        message: truncate(rest),
    })
}

/// `env_logger` style prefixes (electrs): `[2026-12-14T22:00:01.123Z WARN  electrs::db] ...`.
fn level_in_message(message: &str) -> Option<Level> {
    let inside = message.strip_prefix('[')?.split(']').next()?;
    inside.split_whitespace().find_map(|word| match word {
        "ERROR" => Some(Level::Error),
        "WARN" => Some(Level::Warning),
        "INFO" => Some(Level::Info),
        "DEBUG" | "TRACE" => Some(Level::Debug),
        _ => None,
    })
}

/// Parses `YYYY-MM-DDTHH:MM:SS[.ffffff]Z` into Unix milliseconds.
fn parse_timestamp(stamp: &str) -> Option<i64> {
    let stamp = stamp.strip_suffix('Z')?;
    let (date, clock) = stamp.split_once('T')?;
    let mut date = date.split('-').map(str::parse::<u16>);
    let (year, month, day) = (date.next()?.ok()?, date.next()?.ok()?, date.next()?.ok()?);
    let (clock, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let mut clock = clock.split(':').map(str::parse::<u8>);
    let (hour, minute, second) = (
        clock.next()?.ok()?,
        clock.next()?.ok()?,
        clock.next()?.ok()?,
    );
    let month = time::Month::try_from(u8::try_from(month).ok()?).ok()?;
    let date =
        time::Date::from_calendar_date(i32::from(year), month, u8::try_from(day).ok()?).ok()?;
    let clock = time::Time::from_hms(hour, minute, second).ok()?;
    let digits: String = fraction.chars().take(3).collect();
    let millis: i64 = if digits.is_empty() {
        0
    } else {
        format!("{digits:0<3}").parse().ok()?
    };
    let seconds = time::PrimitiveDateTime::new(date, clock)
        .assume_utc()
        .unix_timestamp();
    Some(seconds * 1000 + millis)
}

fn truncate(message: &str) -> String {
    if message.len() <= MAX_MESSAGE {
        return message.to_owned();
    }
    let mut end = MAX_MESSAGE;
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &message[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_debug_log_lines() {
        let line =
            parse_debug_log("2026-12-14T22:00:01Z UpdateTip: new best=00ab height=120").unwrap();
        assert_eq!(line.at, Some(1_797_285_601_000));
        assert_eq!(line.level, Level::Info);
        assert_eq!(line.message, "UpdateTip: new best=00ab height=120");

        let warning =
            parse_debug_log("2026-12-14T22:00:01.250000Z [net:warning] peer misbehaving").unwrap();
        assert_eq!(warning.level, Level::Warning);
        assert_eq!(warning.at, Some(1_797_285_601_250));
        assert_eq!(warning.message, "[net:warning] peer misbehaving");

        let error = parse_debug_log("2026-12-14T22:00:01Z [msghand] Error: disk full").unwrap();
        assert_eq!(error.level, Level::Error);
        assert_eq!(parse_debug_log("no timestamp here").unwrap().at, None);
        assert_eq!(parse_debug_log("   "), None);
    }

    #[test]
    fn parses_journal_json() {
        let line =
            r#"{"__REALTIME_TIMESTAMP":"1797285601123456","PRIORITY":"4","MESSAGE":"low disk"}"#;
        let parsed = parse_journal(line).unwrap();
        assert_eq!(parsed.at, Some(1_797_285_601_123));
        assert_eq!(parsed.level, Level::Warning);
        assert_eq!(parsed.message, "low disk");

        let electrs = r#"{"PRIORITY":"6","MESSAGE":"[2026-12-14T22:00:01.123Z ERROR electrs::server] failed"}"#;
        assert_eq!(parse_journal(electrs).unwrap().level, Level::Error);

        let bytes = r#"{"PRIORITY":"6","MESSAGE":[104,105,255]}"#;
        assert_eq!(parse_journal(bytes).unwrap().message, "hi\u{fffd}");
        assert_eq!(parse_journal("not json"), None);
    }

    #[test]
    fn truncates_long_messages_on_char_boundaries() {
        let long = "ž".repeat(MAX_MESSAGE);
        let cut = truncate(&long);
        assert!(cut.len() <= MAX_MESSAGE + '…'.len_utf8());
        assert!(cut.ends_with('…'));
    }

    #[tokio::test]
    async fn follows_a_growing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("debug.log");
        std::fs::write(
            &path,
            "2026-12-14T22:00:00Z one\n2026-12-14T22:00:01Z two\n",
        )
        .unwrap();
        let mut rx = follow(&Tools::default(), Source::File(path.clone()), 1);
        let Some(Message::Lines(first)) = rx.recv().await else {
            panic!("expected lines");
        };
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].message, "two");

        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        std::io::Write::write_all(&mut file, b"2026-12-14T22:00:02Z three\n").unwrap();
        let next = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap();
        let Some(Message::Lines(next)) = next else {
            panic!("expected lines");
        };
        assert_eq!(next[0].message, "three");
    }

    #[tokio::test]
    async fn missing_files_end_the_stream() {
        let mut rx = follow(
            &Tools::default(),
            Source::File("/nonexistent/debug.log".into()),
            10,
        );
        assert_eq!(rx.recv().await, Some(Message::End("file_unreadable")));
    }
}
