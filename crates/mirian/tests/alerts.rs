//! The alert engine against local receivers: a webhook, an ntfy server and a
//! minimal SMTP server, all on 127.0.0.1.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::post;
use mirian::alerts::channels::{self, ChannelConfig, Security};
use mirian::alerts::engine::Engine;
use mirian::alerts::rules::{Condition, Language, Severity};
use mirian::db;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// A request's signature header and body.
type Request = (Option<String>, Vec<u8>);

#[derive(Clone, Default)]
struct Received(Arc<Mutex<Vec<Request>>>);

impl Received {
    fn take(&self) -> Vec<Request> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

async fn record(State(received): State<Received>, headers: HeaderMap, body: Bytes) {
    let signature = headers
        .get("x-mirian-signature")
        .map(|v| v.to_str().unwrap().to_owned());
    received.0.lock().unwrap().push((signature, body.to_vec()));
}

async fn receiver() -> (String, Received) {
    let received = Received::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/", post(record))
        .route("/hook", post(record))
        .with_state(received.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (format!("http://{addr}"), received)
}

/// Accepts mail without authentication and keeps each message's data.
async fn smtp_server() -> (u16, Arc<Mutex<Vec<String>>>) {
    let messages = Arc::new(Mutex::new(Vec::new()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let store = messages.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let store = store.clone();
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut lines = BufReader::new(read).lines();
                write.write_all(b"220 localhost ESMTP\r\n").await.unwrap();
                let mut data: Option<String> = None;
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Some(text) = data.as_mut() {
                        if line == "." {
                            store.lock().unwrap().push(std::mem::take(text));
                            data = None;
                            write.write_all(b"250 OK\r\n").await.unwrap();
                        } else {
                            text.push_str(&line);
                            text.push('\n');
                        }
                        continue;
                    }
                    let command = line.to_ascii_uppercase();
                    let reply: &[u8] = if command.starts_with("EHLO") {
                        b"250 localhost\r\n"
                    } else if command.starts_with("DATA") {
                        data = Some(String::new());
                        b"354 go ahead\r\n"
                    } else if command.starts_with("QUIT") {
                        write.write_all(b"221 bye\r\n").await.unwrap();
                        return;
                    } else {
                        b"250 OK\r\n"
                    };
                    write.write_all(reply).await.unwrap();
                }
            });
        }
    });
    (port, messages)
}

fn condition(key: &str, severity: Severity, hold: u64) -> Condition {
    Condition {
        key: key.to_owned(),
        rule: "service_down",
        severity,
        hold: Duration::from_secs(hold),
        title: "Bitcoin Core is down".to_owned(),
        body: "The service stopped.".to_owned(),
    }
}

fn json(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap()
}

#[tokio::test]
async fn fires_once_resolves_and_survives_a_restart() {
    let pool = db::open_in_memory().await.unwrap();
    let (url, received) = receiver().await;
    let secret = "test-secret";
    channels::insert(
        &pool,
        "Hook",
        true,
        &ChannelConfig::Webhook {
            url: format!("{url}/hook"),
            secret: Some(secret.to_owned()),
        },
    )
    .await
    .unwrap();
    // A disabled channel never sends.
    channels::insert(
        &pool,
        "Off",
        false,
        &ChannelConfig::Webhook {
            url: format!("{url}/hook"),
            secret: None,
        },
    )
    .await
    .unwrap();

    let down = [condition("service_down:bitcoind", Severity::Critical, 60)];
    let mut engine = Engine::load(&pool).await.unwrap();

    // Not held long enough yet.
    engine.apply(&pool, &down, Language::En, 1000).await;
    engine.apply(&pool, &down, Language::En, 1030).await;
    assert_eq!(received.take().len(), 0);

    // Held for a minute: fires, with a valid signature.
    engine.apply(&pool, &down, Language::En, 1060).await;
    let sent = received.take();
    assert_eq!(sent.len(), 1);
    let (signature, body) = &sent[0];
    assert_eq!(
        signature.as_deref(),
        Some(channels::signature(secret, body).as_str())
    );
    let notice = json(body);
    assert_eq!(notice["event"], "firing");
    assert_eq!(notice["severity"], "critical");
    assert_eq!(notice["title"], "Bitcoin Core is down");
    assert_eq!(notice["at"], 1060);

    // Still down: nothing more.
    engine.apply(&pool, &down, Language::En, 1090).await;
    assert_eq!(received.take().len(), 0);

    // The panel restarts while the alert is open: no second message.
    let mut engine = Engine::load(&pool).await.unwrap();
    engine.apply(&pool, &down, Language::En, 1200).await;
    assert_eq!(received.take().len(), 0);

    // Cleared: one resolved notice, in the chosen language.
    engine.apply(&pool, &[], Language::Cs, 1300).await;
    let sent = received.take();
    assert_eq!(sent.len(), 1);
    let notice = json(&sent[0].1);
    assert_eq!(notice["event"], "resolved");
    assert_eq!(notice["title"], "Vyřešeno: Bitcoin Core is down");

    let events: Vec<(String, i64, Option<i64>, Option<String>)> = sqlx::query_as(
        "SELECT key, started_at, resolved_at, delivery FROM alert_events ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        events,
        vec![(
            "service_down:bitcoind".to_owned(),
            1060,
            Some(1300),
            Some("Hook: sent".to_owned())
        )]
    );
    let hook = channels::list(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.name == "Hook")
        .unwrap();
    assert!(hook.last_sent_at.is_some());
    assert_eq!(hook.last_error, None);
}

#[tokio::test]
async fn a_condition_that_clears_before_its_hold_is_forgotten() {
    let pool = db::open_in_memory().await.unwrap();
    let (url, received) = receiver().await;
    channels::insert(
        &pool,
        "Hook",
        true,
        &ChannelConfig::Webhook { url, secret: None },
    )
    .await
    .unwrap();
    let behind = [condition("node_behind", Severity::Warning, 600)];
    let mut engine = Engine::load(&pool).await.unwrap();
    engine.apply(&pool, &behind, Language::En, 0).await;
    engine.apply(&pool, &[], Language::En, 300).await;
    // Back again: the hold starts over.
    engine.apply(&pool, &behind, Language::En, 400).await;
    engine.apply(&pool, &behind, Language::En, 900).await;
    assert_eq!(received.take().len(), 0);
    engine.apply(&pool, &behind, Language::En, 1000).await;
    let sent = received.take();
    assert_eq!(sent.len(), 1);
    // No signature without a secret.
    assert_eq!(sent[0].0, None);
}

#[tokio::test]
async fn new_versions_are_not_resolved_out_loud() {
    let pool = db::open_in_memory().await.unwrap();
    let (url, received) = receiver().await;
    channels::insert(
        &pool,
        "ntfy",
        true,
        &ChannelConfig::Ntfy {
            server: url,
            topic: "node".to_owned(),
            token: Some("tk_secret".to_owned()),
        },
    )
    .await
    .unwrap();
    let release = [condition("new_version:bitcoin:32.2", Severity::Info, 0)];
    let mut engine = Engine::load(&pool).await.unwrap();
    engine.apply(&pool, &release, Language::En, 10).await;
    let sent = received.take();
    assert_eq!(sent.len(), 1);
    let message = json(&sent[0].1);
    assert_eq!(message["topic"], "node");
    assert_eq!(message["priority"], 3);
    engine.apply(&pool, &[], Language::En, 20).await;
    assert_eq!(received.take().len(), 0);
}

#[tokio::test]
async fn failures_are_recorded_without_secrets() {
    let pool = db::open_in_memory().await.unwrap();
    // Nothing listens on this port.
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let id = channels::insert(
        &pool,
        "Broken",
        true,
        &ChannelConfig::Ntfy {
            server: format!("http://user:pa55word@127.0.0.1:{closed}"),
            topic: "node".to_owned(),
            token: Some("tk_secret".to_owned()),
        },
    )
    .await
    .unwrap();
    let channel = channels::get(&pool, id).await.unwrap().unwrap();
    let error = channels::test(&pool, &channels::client(), &channel, false)
        .await
        .unwrap_err();
    assert_eq!(error, "could not connect");
    let channel = channels::get(&pool, id).await.unwrap().unwrap();
    let recorded = channel.last_error.unwrap();
    assert!(!recorded.contains("pa55word") && !recorded.contains("tk_secret"));
}

#[tokio::test]
async fn sends_e_mail_through_smtp() {
    let pool = db::open_in_memory().await.unwrap();
    let (port, messages) = smtp_server().await;
    let id = channels::insert(
        &pool,
        "Mail",
        true,
        &ChannelConfig::Email {
            host: "127.0.0.1".to_owned(),
            port,
            security: Security::None,
            username: None,
            password: None,
            from: "Mirian <node@example.org>".to_owned(),
            to: "me@example.org, you@example.org".to_owned(),
        },
    )
    .await
    .unwrap();
    let channel = channels::get(&pool, id).await.unwrap().unwrap();
    channels::test(&pool, &channels::client(), &channel, true)
        .await
        .unwrap();
    let messages = messages.lock().unwrap().clone();
    assert_eq!(messages.len(), 1);
    let message = &messages[0];
    assert!(message.contains("From: Mirian <node@example.org>"));
    assert!(message.contains("To: me@example.org, you@example.org"));
    assert!(message.contains("Subject: "));
}
