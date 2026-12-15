//! Remembers which devices signed in and alerts on a sign-in from a new one.
//!
//! A device is an IP address with a browser (user agent). The very first sign-in of an
//! account is not reported; every later one from an unknown pair is, through the alert
//! channels, when the "new sign-in" rule is on.

use std::net::IpAddr;

use sqlx::SqlitePool;

use crate::AppState;
use crate::alerts::channels::{self, Notice};
use crate::alerts::rules::{self, Rules, Severity};
use crate::db;

/// `Firefox on Linux` and the like, for people rather than parsers.
#[must_use]
pub fn describe(user_agent: &str) -> String {
    let browser = [
        ("Edg/", "Edge"),
        ("Firefox/", "Firefox"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
        ("curl/", "curl"),
    ]
    .iter()
    .find(|(token, _)| user_agent.contains(token))
    .map_or("Unknown browser", |(_, name)| name);
    let system = [
        ("Android", "Android"),
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Windows", "Windows"),
        ("Mac OS X", "macOS"),
        ("Linux", "Linux"),
    ]
    .iter()
    .find(|(token, _)| user_agent.contains(token))
    .map(|(_, name)| *name);
    match system {
        Some(system) => format!("{browser} on {system}"),
        None => browser.to_owned(),
    }
}

/// Stores the device and tells whether it is new for an account that signed in before.
async fn remember(db: &SqlitePool, user_id: i64, ip: &str, agent: &str) -> sqlx::Result<bool> {
    let now = db::now();
    let known = sqlx::query(
        "UPDATE known_logins SET last_seen = ? WHERE user_id = ? AND ip = ? AND user_agent = ?",
    )
    .bind(now)
    .bind(user_id)
    .bind(ip)
    .bind(agent)
    .execute(db)
    .await?;
    if known.rows_affected() > 0 {
        return Ok(false);
    }
    let earlier: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM known_logins WHERE user_id = ?")
        .bind(user_id)
        .fetch_one(db)
        .await?;
    sqlx::query(
        "INSERT OR IGNORE INTO known_logins (user_id, ip, user_agent, first_seen, last_seen) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(user_id)
    .bind(ip)
    .bind(agent)
    .bind(now)
    .bind(now)
    .execute(db)
    .await?;
    Ok(earlier > 0)
}

/// Called after every successful sign-in (and the first-run setup).
pub async fn signed_in(
    state: &AppState,
    user_id: i64,
    username: &str,
    ip: Option<IpAddr>,
    agent: Option<&str>,
) {
    let ip = ip.map_or_else(|| "unknown".to_owned(), |ip| ip.to_string());
    let agent: String = agent.unwrap_or("").chars().take(200).collect();
    match remember(&state.db, user_id, &ip, &agent).await {
        Ok(true) => {}
        Ok(false) => return,
        Err(e) => {
            tracing::warn!(error = %e, "sign-in device could not be stored");
            return;
        }
    }
    let rules = Rules::load(&state.db).await.unwrap_or_default();
    if !rules.new_login {
        return;
    }
    let device = describe(&agent);
    let notice = Notice {
        event: "login",
        rule: "new_login".to_owned(),
        severity: Severity::Warning,
        title: rules::pick(
            rules.language,
            "New sign-in to Mirian".to_owned(),
            "Nové přihlášení do Mirianu".to_owned(),
        ),
        body: rules::pick(
            rules.language,
            format!(
                "{username} signed in from {ip} ({device}). If this was not you, sign out all \
                 devices and change the password."
            ),
            format!(
                "{username} se přihlásil z {ip} ({device}). Pokud jsi to nebyl ty, odhlas všechna \
                 zařízení a změň heslo."
            ),
        ),
        at: db::now(),
    };
    let db = state.db.clone();
    // Delivery may take seconds; the sign-in does not wait for it.
    tokio::spawn(async move {
        let delivery = channels::deliver(&db, &channels::client(), &notice).await;
        let stored = sqlx::query(
            "INSERT INTO alert_events \
             (key, rule, severity, title, body, started_at, resolved_at, delivery) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(format!("new_login:{}", notice.at))
        .bind("new_login")
        .bind(notice.severity.as_str())
        .bind(&notice.title)
        .bind(&notice.body)
        .bind(notice.at)
        .bind(notice.at)
        .bind(delivery)
        .execute(&db)
        .await;
        if let Err(e) = stored {
            tracing::warn!(error = %e, "sign-in alert could not be stored");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::describe;

    #[test]
    fn names_common_browsers() {
        assert_eq!(
            describe("Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0"),
            "Firefox on Linux"
        );
        assert_eq!(
            describe(
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 \
                 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1"
            ),
            "Safari on iPhone"
        );
        assert_eq!(
            describe(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like \
                 Gecko) Chrome/140.0.0.0 Safari/537.36 Edg/140.0.0.0"
            ),
            "Edge on Windows"
        );
        assert_eq!(describe(""), "Unknown browser");
    }
}
