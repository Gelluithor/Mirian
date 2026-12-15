-- Where alerts are sent. `config` is JSON and holds secrets (tokens, passwords),
-- which the API never returns and an export never contains.
CREATE TABLE alert_channels (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,          -- 'ntfy', 'email' or 'webhook'
    enabled INTEGER NOT NULL DEFAULT 1,
    config TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_sent_at INTEGER,
    last_error TEXT
);

-- Alerts that fired; open while resolved_at is NULL.
CREATE TABLE alert_events (
    id INTEGER PRIMARY KEY,
    key TEXT NOT NULL,           -- rule and subject, like 'service_down:bitcoind'
    rule TEXT NOT NULL,
    severity TEXT NOT NULL,      -- 'critical', 'warning' or 'info'
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    resolved_at INTEGER,
    delivery TEXT                -- per channel: sent, or why not
);

CREATE INDEX alert_events_open ON alert_events (resolved_at, key);
CREATE INDEX alert_events_started ON alert_events (started_at);
