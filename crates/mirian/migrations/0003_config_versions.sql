-- Earlier versions of configuration files saved from the panel, for restoring.
CREATE TABLE config_versions (
    id INTEGER PRIMARY KEY,
    file TEXT NOT NULL,          -- 'bitcoin' or 'electrs'
    path TEXT NOT NULL,
    content TEXT NOT NULL,       -- the file as it was before the save
    saved_at INTEGER NOT NULL,   -- unix seconds
    actor TEXT
);

CREATE INDEX config_versions_file ON config_versions (file, id);
