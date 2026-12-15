//! Where alerts go: ntfy, e-mail (SMTP) and a generic webhook.
//!
//! Channel settings hold secrets (an ntfy token, the SMTP password, the
//! webhook's signing secret). They stay in the database: the API returns only
//! whether each is set, exports leave them out and errors never contain them
//! (reqwest errors are stripped of the URL, which may embed a token).

use std::time::Duration;

use hmac::{Hmac, KeyInit, Mac};
use lettre::message::Mailbox;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message as Email, Tokio1Executor};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Sha256;
use sqlx::SqlitePool;

use super::rules::Severity;

/// How a channel connects to an SMTP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// TLS from the start (usually port 465).
    Tls,
    /// Plain connection upgraded with STARTTLS (usually port 587).
    Starttls,
    /// No encryption: only for a mail server on this machine.
    None,
}

/// A channel's settings, including its secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum ChannelConfig {
    Ntfy {
        /// Like `https://ntfy.sh`.
        server: String,
        topic: String,
        #[serde(default)]
        token: Option<String>,
    },
    Email {
        host: String,
        port: u16,
        security: Security,
        #[serde(default)]
        username: Option<String>,
        #[serde(default)]
        password: Option<String>,
        from: String,
        /// One or more addresses, separated by commas.
        to: String,
    },
    Webhook {
        url: String,
        /// Signs each body: `X-Mirian-Signature: sha256=<HMAC-SHA256 hex>`.
        #[serde(default)]
        secret: Option<String>,
    },
}

/// Fields that hold secrets.
const SECRETS: [&str; 3] = ["token", "password", "secret"];

impl ChannelConfig {
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Ntfy { .. } => "ntfy",
            Self::Email { .. } => "email",
            Self::Webhook { .. } => "webhook",
        }
    }

    /// The settings without secrets; `<field>_set` says whether each is set.
    #[must_use]
    pub fn public(&self) -> serde_json::Value {
        let mut value = serde_json::to_value(self).unwrap_or_default();
        if let Some(map) = value.as_object_mut() {
            for field in SECRETS {
                if let Some(secret) = map.remove(field) {
                    let set = secret.as_str().is_some_and(|s| !s.is_empty());
                    map.insert(format!("{field}_set"), json!(set));
                }
            }
        }
        value
    }

    /// The settings without secrets, for an export.
    #[must_use]
    pub fn without_secrets(&self) -> Self {
        let mut copy = self.clone();
        match &mut copy {
            Self::Ntfy { token, .. } => *token = None,
            Self::Email { password, .. } => *password = None,
            Self::Webhook { secret, .. } => *secret = None,
        }
        copy
    }

    /// Takes over secrets from `old` that this edit left out (the form never
    /// sees them); an empty string removes a secret.
    pub fn keep_secrets(&mut self, old: &Self) {
        fn merge(new: &mut Option<String>, old: Option<&String>) {
            match new {
                None => *new = old.cloned(),
                Some(s) if s.is_empty() => *new = None,
                Some(_) => {}
            }
        }
        match (self, old) {
            (Self::Ntfy { token, .. }, Self::Ntfy { token: old, .. }) => merge(token, old.as_ref()),
            (Self::Email { password, .. }, Self::Email { password: old, .. }) => {
                merge(password, old.as_ref());
            }
            (Self::Webhook { secret, .. }, Self::Webhook { secret: old, .. }) => {
                merge(secret, old.as_ref());
            }
            _ => {}
        }
    }

    /// Checks the settings.
    ///
    /// # Errors
    /// Returns a message that names the problem.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Ntfy { server, topic, .. } => {
                check_url(server)?;
                if topic.is_empty()
                    || topic.len() > 64
                    || !topic
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    return Err("The topic may use letters, digits, '-' and '_' (up to 64).".into());
                }
            }
            Self::Email {
                host,
                port,
                security,
                from,
                to,
                username,
                password,
            } => {
                if host.is_empty() || host.len() > 253 || host.contains(['/', ' ', ':']) {
                    return Err("Enter the mail server's host name.".into());
                }
                if *port == 0 {
                    return Err("Enter the mail server's port.".into());
                }
                if *security == Security::None
                    && !matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1")
                {
                    return Err(
                        "Without encryption the password would cross the network in clear text; \
                         use TLS or STARTTLS (plain SMTP is allowed only on this machine)."
                            .into(),
                    );
                }
                if password.as_deref().is_some_and(|p| !p.is_empty())
                    && username.as_deref().is_none_or(str::is_empty)
                {
                    return Err("A password needs a user name.".into());
                }
                from.parse::<Mailbox>()
                    .map_err(|_| "The sender is not a valid e-mail address.".to_owned())?;
                recipients(to)?;
            }
            Self::Webhook { url, .. } => check_url(url)?,
        }
        Ok(())
    }
}

fn check_url(url: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "Enter a full URL.".to_owned())?;
    if !matches!(parsed.scheme(), "https" | "http") || parsed.host_str().is_none() {
        return Err("The URL must start with https:// (or http://).".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Put credentials in the token or secret field, not in the URL.".into());
    }
    Ok(())
}

fn recipients(to: &str) -> Result<Vec<Mailbox>, String> {
    let list: Vec<&str> = to
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if list.is_empty() || list.len() > 10 {
        return Err("Enter one to ten recipients, separated by commas.".into());
    }
    list.iter()
        .map(|r| {
            r.parse::<Mailbox>()
                .map_err(|_| format!("{r} is not a valid e-mail address."))
        })
        .collect()
}

/// A saved channel.
#[derive(Debug, Clone)]
pub struct Channel {
    pub id: i64,
    pub name: String,
    pub enabled: bool,
    pub config: ChannelConfig,
    pub created_at: i64,
    pub last_sent_at: Option<i64>,
    pub last_error: Option<String>,
}

impl Channel {
    /// What the API shows: everything except secrets.
    #[must_use]
    pub fn public(&self) -> serde_json::Value {
        json!({
            "id": self.id,
            "name": self.name,
            "enabled": self.enabled,
            "kind": self.config.kind(),
            "config": self.config.public(),
            "created_at": self.created_at,
            "last_sent_at": self.last_sent_at,
            "last_error": self.last_error,
        })
    }
}

type Row = (i64, String, bool, String, i64, Option<i64>, Option<String>);

fn from_row(row: Row) -> Option<Channel> {
    let (id, name, enabled, config, created_at, last_sent_at, last_error) = row;
    Some(Channel {
        id,
        name,
        enabled,
        config: serde_json::from_str(&config).ok()?,
        created_at,
        last_sent_at,
        last_error,
    })
}

/// Every channel, oldest first.
///
/// # Errors
/// Fails when the database does.
pub async fn list(db: &SqlitePool) -> sqlx::Result<Vec<Channel>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, name, enabled, config, created_at, last_sent_at, last_error \
         FROM alert_channels ORDER BY id",
    )
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().filter_map(from_row).collect())
}

/// One channel.
///
/// # Errors
/// Fails when the database does.
pub async fn get(db: &SqlitePool, id: i64) -> sqlx::Result<Option<Channel>> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT id, name, enabled, config, created_at, last_sent_at, last_error \
         FROM alert_channels WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(row.and_then(from_row))
}

/// Adds a channel and returns its id.
///
/// # Errors
/// Fails when the database does.
pub async fn insert(
    db: &SqlitePool,
    name: &str,
    enabled: bool,
    config: &ChannelConfig,
) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "INSERT INTO alert_channels (name, kind, enabled, config, created_at) \
         VALUES (?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(name)
    .bind(config.kind())
    .bind(enabled)
    .bind(serde_json::to_string(config).unwrap_or_default())
    .bind(crate::db::now())
    .fetch_one(db)
    .await
}

/// Replaces a channel's name, switch and settings.
///
/// # Errors
/// Fails when the database does.
pub async fn update(
    db: &SqlitePool,
    id: i64,
    name: &str,
    enabled: bool,
    config: &ChannelConfig,
) -> sqlx::Result<bool> {
    let done = sqlx::query(
        "UPDATE alert_channels SET name = ?, kind = ?, enabled = ?, config = ?, last_error = NULL \
         WHERE id = ?",
    )
    .bind(name)
    .bind(config.kind())
    .bind(enabled)
    .bind(serde_json::to_string(config).unwrap_or_default())
    .bind(id)
    .execute(db)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Removes a channel.
///
/// # Errors
/// Fails when the database does.
pub async fn delete(db: &SqlitePool, id: i64) -> sqlx::Result<bool> {
    let done = sqlx::query("DELETE FROM alert_channels WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(done.rows_affected() == 1)
}

/// Remembers how the last delivery went.
async fn record_delivery(db: &SqlitePool, id: i64, result: &Result<(), String>) {
    let outcome = match result {
        Ok(()) => sqlx::query(
            "UPDATE alert_channels SET last_sent_at = ?, last_error = NULL WHERE id = ?",
        )
        .bind(crate::db::now())
        .bind(id),
        Err(error) => sqlx::query("UPDATE alert_channels SET last_error = ? WHERE id = ?")
            .bind(error)
            .bind(id),
    }
    .execute(db)
    .await;
    if let Err(e) = outcome {
        tracing::warn!(error = %e, "could not record an alert delivery");
    }
}

/// What a notification says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// `firing`, `resolved` or `test`.
    pub event: &'static str,
    pub rule: String,
    pub severity: Severity,
    pub title: String,
    pub body: String,
    /// Unix seconds.
    pub at: i64,
}

/// HTTP client for ntfy and webhooks.
#[must_use]
pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("mirian/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_default()
}

/// A reqwest error without its URL (which may embed a token).
fn http_error(e: &reqwest::Error) -> String {
    let mut text = if e.is_timeout() {
        "no answer within 20 seconds".to_owned()
    } else if e.is_connect() {
        "could not connect".to_owned()
    } else {
        "the request failed".to_owned()
    };
    if let Some(status) = e.status() {
        text = format!("the server answered {status}");
    }
    text
}

fn check_status(response: &reqwest::Response) -> Result<(), String> {
    if response.status().is_success() {
        Ok(())
    } else {
        Err(format!("the server answered {}", response.status()))
    }
}

/// Sends `notice` through one channel.
///
/// # Errors
/// Returns why it failed, without secrets.
pub async fn send(
    client: &reqwest::Client,
    config: &ChannelConfig,
    notice: &Notice,
) -> Result<(), String> {
    match config {
        ChannelConfig::Ntfy {
            server,
            topic,
            token,
        } => {
            let (priority, tag) = match (notice.event, notice.severity) {
                ("resolved", _) => (3, "white_check_mark"),
                (_, Severity::Critical) => (5, "rotating_light"),
                (_, Severity::Warning) => (4, "warning"),
                (_, Severity::Info) => (3, "information_source"),
            };
            // JSON publishing carries UTF-8 titles, unlike headers.
            let body = json!({
                "topic": topic,
                "title": notice.title,
                "message": notice.body,
                "priority": priority,
                "tags": [tag],
            });
            let mut request = client.post(server.trim_end_matches('/')).json(&body);
            if let Some(token) = token.as_deref().filter(|t| !t.is_empty()) {
                request = request.bearer_auth(token);
            }
            let response = request.send().await.map_err(|e| http_error(&e))?;
            check_status(&response)
        }
        ChannelConfig::Webhook { url, secret } => {
            let body = serde_json::to_vec(&json!({
                "source": "mirian",
                "event": notice.event,
                "rule": notice.rule,
                "severity": notice.severity.as_str(),
                "title": notice.title,
                "message": notice.body,
                "at": notice.at,
            }))
            .map_err(|e| e.to_string())?;
            let mut request = client
                .post(url)
                .header(reqwest::header::CONTENT_TYPE, "application/json");
            if let Some(secret) = secret.as_deref().filter(|s| !s.is_empty()) {
                request = request.header("x-mirian-signature", signature(secret, &body));
            }
            let response = request
                .body(body)
                .send()
                .await
                .map_err(|e| http_error(&e))?;
            check_status(&response)
        }
        ChannelConfig::Email { .. } => send_email(config, notice).await,
    }
}

/// `sha256=<hex>` of the HMAC-SHA256 of `body` with `secret`.
#[must_use]
pub fn signature(secret: &str, body: &[u8]) -> String {
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return String::new();
    };
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

async fn send_email(config: &ChannelConfig, notice: &Notice) -> Result<(), String> {
    let ChannelConfig::Email {
        host,
        port,
        security,
        username,
        password,
        from,
        to,
    } = config
    else {
        return Err("not an e-mail channel".into());
    };
    let mut message = Email::builder()
        .from(
            from.parse::<Mailbox>()
                .map_err(|_| "invalid sender".to_owned())?,
        )
        .subject(&notice.title);
    for recipient in recipients(to)? {
        message = message.to(recipient);
    }
    let text = format!(
        "{}\n\n-- \nMirian ({})",
        notice.body,
        hostname().unwrap_or_else(|| "your node".to_owned())
    );
    let message = message
        .body(text)
        .map_err(|e| format!("could not build the message: {e}"))?;
    let builder = match security {
        Security::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(host),
        Security::Starttls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host),
        Security::None => Ok(AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(
            host,
        )),
    }
    .map_err(|e| format!("mail server: {e}"))?;
    let mut builder = builder.port(*port).timeout(Some(Duration::from_secs(20)));
    if let Some(user) = username.as_deref().filter(|u| !u.is_empty()) {
        builder = builder.credentials(Credentials::new(
            user.to_owned(),
            password.clone().unwrap_or_default(),
        ));
    }
    builder
        .build()
        .send(message)
        .await
        .map(drop)
        .map_err(|e| format!("mail server: {e}"))
}

fn hostname() -> Option<String> {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
}

/// Sends `notice` to every enabled channel and returns a short summary
/// (`ntfy: sent; Mail: could not connect`).
pub async fn deliver(db: &SqlitePool, client: &reqwest::Client, notice: &Notice) -> String {
    let channels = match list(db).await {
        Ok(channels) => channels,
        Err(e) => return format!("channels could not be read: {e}"),
    };
    let mut summary = Vec::new();
    for channel in channels.iter().filter(|c| c.enabled) {
        let result = send(client, &channel.config, notice).await;
        if let Err(error) = &result {
            tracing::warn!(channel = %channel.name, error = %error, "alert not delivered");
        }
        record_delivery(db, channel.id, &result).await;
        summary.push(format!(
            "{}: {}",
            channel.name,
            result.err().unwrap_or_else(|| "sent".to_owned())
        ));
    }
    if summary.is_empty() {
        "no channel is set up".to_owned()
    } else {
        summary.join("; ")
    }
}

/// Sends a test message through one saved channel.
///
/// # Errors
/// Returns why it failed.
pub async fn test(
    db: &SqlitePool,
    client: &reqwest::Client,
    channel: &Channel,
    czech: bool,
) -> Result<(), String> {
    let notice = Notice {
        event: "test",
        rule: "test".into(),
        severity: Severity::Info,
        title: if czech {
            "Testovací zpráva z Mirianu".into()
        } else {
            "Test message from Mirian".into()
        },
        body: if czech {
            format!("Kanál „{}“ funguje.", channel.name)
        } else {
            format!("The channel \"{}\" works.", channel.name)
        },
        at: crate::db::now(),
    };
    let result = send(client, &channel.config, &notice).await;
    record_delivery(db, channel.id, &result).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn webhook() -> ChannelConfig {
        ChannelConfig::Webhook {
            url: "https://example.com/hook".into(),
            secret: Some("s3cret".into()),
        }
    }

    #[test]
    fn secrets_never_leave_through_the_api() {
        let public = webhook().public();
        assert_eq!(public["kind"], "webhook");
        assert_eq!(public["secret_set"], true);
        assert!(public.get("secret").is_none());
        assert!(!public.to_string().contains("s3cret"));
        let ChannelConfig::Webhook { secret, .. } = webhook().without_secrets() else {
            panic!("kind changed");
        };
        assert_eq!(secret, None);
    }

    #[test]
    fn edits_keep_or_clear_secrets() {
        let old = webhook();
        let mut kept = ChannelConfig::Webhook {
            url: "https://example.com/new".into(),
            secret: None,
        };
        kept.keep_secrets(&old);
        assert_eq!(
            kept,
            ChannelConfig::Webhook {
                url: "https://example.com/new".into(),
                secret: Some("s3cret".into())
            }
        );
        let mut cleared = ChannelConfig::Webhook {
            url: "https://example.com/hook".into(),
            secret: Some(String::new()),
        };
        cleared.keep_secrets(&old);
        assert_eq!(cleared.public()["secret_set"], false);
    }

    #[test]
    fn settings_are_checked() {
        assert!(webhook().validate().is_ok());
        let bad = [
            ChannelConfig::Webhook {
                url: "ftp://example.com".into(),
                secret: None,
            },
            ChannelConfig::Webhook {
                url: "https://user:pw@example.com/".into(),
                secret: None,
            },
            ChannelConfig::Ntfy {
                server: "https://ntfy.sh".into(),
                topic: "has space".into(),
                token: None,
            },
            ChannelConfig::Email {
                host: "smtp.example.com".into(),
                port: 25,
                security: Security::None,
                username: None,
                password: None,
                from: "node@example.com".into(),
                to: "me@example.com".into(),
            },
            ChannelConfig::Email {
                host: "smtp.example.com".into(),
                port: 587,
                security: Security::Starttls,
                username: None,
                password: None,
                from: "node@example.com".into(),
                to: "not an address".into(),
            },
        ];
        for config in bad {
            assert!(config.validate().is_err(), "{config:?}");
        }
        let local = ChannelConfig::Email {
            host: "localhost".into(),
            port: 25,
            security: Security::None,
            username: None,
            password: None,
            from: "Node <node@example.com>".into(),
            to: "me@example.com, you@example.com".into(),
        };
        assert!(local.validate().is_ok());
        // Unknown kinds and fields are refused.
        assert!(serde_json::from_str::<ChannelConfig>(r#"{"kind":"sms"}"#).is_err());
        assert!(
            serde_json::from_str::<ChannelConfig>(
                r#"{"kind":"webhook","url":"https://x.y","extra":1}"#
            )
            .is_err()
        );
    }

    #[test]
    fn webhook_bodies_are_signed() {
        // RFC 4231 test case 2.
        assert_eq!(
            signature("Jefe", b"what do ya want for nothing?"),
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
