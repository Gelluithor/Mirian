//! Checks the rules every half minute and sends what changed.
//!
//! An alert fires once when its condition has held long enough, is stored as
//! an open event and sends a "resolved" notice when the condition clears.
//! Open events survive a restart of the panel, so nothing is sent twice.

use std::collections::HashMap;
use std::time::Duration;

use sqlx::SqlitePool;

use super::channels::{self, Notice};
use super::rules::{self, Condition, Inputs, Language, Rules, Severity};
use crate::AppState;
use crate::control::Service;
use crate::control::services;
use crate::node::Connection;

/// How often the rules are checked.
const INTERVAL: Duration = Duration::from_secs(30);

/// State between checks.
#[derive(Debug, Default)]
pub struct Engine {
    /// Conditions seen but not held long enough yet: key → first seen.
    pending: HashMap<String, i64>,
    /// Open events: key → event id.
    open: HashMap<String, i64>,
    client: reqwest::Client,
}

impl Engine {
    /// Picks up the events that were open when the panel stopped.
    ///
    /// # Errors
    /// Fails when the database does.
    pub async fn load(db: &SqlitePool) -> sqlx::Result<Self> {
        let open: Vec<(String, i64)> =
            sqlx::query_as("SELECT key, id FROM alert_events WHERE resolved_at IS NULL")
                .fetch_all(db)
                .await?;
        Ok(Self {
            pending: HashMap::new(),
            open: open.into_iter().collect(),
            client: channels::client(),
        })
    }

    /// Gathers the inputs and applies the rules once.
    pub async fn check(&mut self, state: &AppState) {
        let rules = match Rules::load(&state.db).await {
            Ok(rules) => rules,
            Err(e) => {
                tracing::warn!(error = %e, "alert rules could not be read");
                return;
            }
        };
        let snapshot = state.monitor.current();
        let mut statuses = Vec::new();
        if snapshot.configured && rules.service_down {
            let electrs = Connection::load(&state.db)
                .await
                .ok()
                .flatten()
                .is_some_and(|c| c.electrs_addr.is_some());
            statuses.push(services::status(&state.tools, Service::Bitcoind).await);
            if electrs {
                statuses.push(services::status(&state.tools, Service::Electrs).await);
            }
        }
        let updates = if snapshot.configured && rules.new_version {
            Some(crate::install::updates::collect(state, false).await)
        } else {
            None
        };
        let now = crate::db::now();
        let inputs = Inputs {
            snapshot: &snapshot,
            services: &statuses,
            updates: updates.as_ref(),
            now,
        };
        let conditions = rules::evaluate(&rules, &inputs);
        self.apply(&state.db, &conditions, rules.language, now)
            .await;
    }

    /// Fires conditions that held long enough and resolves those that cleared.
    pub async fn apply(
        &mut self,
        db: &SqlitePool,
        conditions: &[Condition],
        language: Language,
        now: i64,
    ) {
        for condition in conditions {
            if self.open.contains_key(&condition.key) {
                continue;
            }
            let since = *self.pending.entry(condition.key.clone()).or_insert(now);
            let held = u64::try_from(now - since).unwrap_or(0);
            if held >= condition.hold.as_secs() {
                self.pending.remove(&condition.key);
                if let Some(id) = self.fire(db, condition, now).await {
                    self.open.insert(condition.key.clone(), id);
                }
            }
        }
        self.pending
            .retain(|key, _| conditions.iter().any(|c| &c.key == key));
        let cleared: Vec<(String, i64)> = self
            .open
            .iter()
            .filter(|(key, _)| !conditions.iter().any(|c| &c.key == *key))
            .map(|(key, id)| (key.clone(), *id))
            .collect();
        for (key, id) in cleared {
            self.resolve(db, id, language, now).await;
            self.open.remove(&key);
        }
    }

    async fn fire(&self, db: &SqlitePool, condition: &Condition, now: i64) -> Option<i64> {
        let id: i64 = match sqlx::query_scalar(
            "INSERT INTO alert_events (key, rule, severity, title, body, started_at) \
             VALUES (?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(&condition.key)
        .bind(condition.rule)
        .bind(condition.severity.as_str())
        .bind(&condition.title)
        .bind(&condition.body)
        .bind(now)
        .fetch_one(db)
        .await
        {
            Ok(id) => id,
            Err(e) => {
                tracing::warn!(error = %e, "alert could not be stored");
                return None;
            }
        };
        tracing::info!(key = %condition.key, "alert fired");
        let notice = Notice {
            event: "firing",
            rule: condition.rule.to_owned(),
            severity: condition.severity,
            title: condition.title.clone(),
            body: condition.body.clone(),
            at: now,
        };
        let delivery = channels::deliver(db, &self.client, &notice).await;
        let _ = sqlx::query("UPDATE alert_events SET delivery = ? WHERE id = ?")
            .bind(delivery)
            .bind(id)
            .execute(db)
            .await;
        Some(id)
    }

    async fn resolve(&self, db: &SqlitePool, id: i64, language: Language, now: i64) {
        let row: Option<(String, String, String)> =
            sqlx::query_as("SELECT rule, severity, title FROM alert_events WHERE id = ?")
                .bind(id)
                .fetch_optional(db)
                .await
                .ok()
                .flatten();
        let _ = sqlx::query("UPDATE alert_events SET resolved_at = ? WHERE id = ?")
            .bind(now)
            .bind(id)
            .execute(db)
            .await;
        let Some((rule, severity, title)) = row else {
            return;
        };
        tracing::info!(rule, "alert resolved");
        let severity = Severity::parse(&severity);
        // A new release is news, not a problem: nothing to resolve out loud.
        if severity == Severity::Info {
            return;
        }
        let (prefix, body) = match language {
            Language::En => ("Resolved", "The problem has cleared."),
            Language::Cs => ("Vyřešeno", "Problém pominul."),
        };
        let notice = Notice {
            event: "resolved",
            rule,
            severity,
            title: format!("{prefix}: {title}"),
            body: body.to_owned(),
            at: now,
        };
        channels::deliver(db, &self.client, &notice).await;
    }
}

/// Runs the checks in the background.
pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        let mut engine = match Engine::load(&state.db).await {
            Ok(engine) => engine,
            Err(e) => {
                tracing::error!(error = %e, "alerts are off: the database could not be read");
                return;
            }
        };
        let mut ticks = tokio::time::interval(INTERVAL);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Give the monitor time for a first snapshot.
        ticks.tick().await;
        loop {
            ticks.tick().await;
            engine.check(&state).await;
        }
    });
}
