-- Two-factor authentication with TOTP (RFC 6238) and one-time backup codes.

-- Base32 secret of the active authenticator, and one waiting for confirmation.
ALTER TABLE users ADD COLUMN totp_secret TEXT;
ALTER TABLE users ADD COLUMN totp_pending TEXT;
-- The last time step accepted, so a code cannot be used twice.
ALTER TABLE users ADD COLUMN totp_last_step INTEGER;

-- Only the SHA-256 of each backup code is stored.
CREATE TABLE backup_codes (
    id INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    code_hash BLOB NOT NULL,
    used_at INTEGER
);

CREATE INDEX backup_codes_user_id ON backup_codes (user_id);

-- A password that was right, waiting for the second factor (hash of a random token).
CREATE TABLE login_challenges (
    token_hash BLOB PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    expires_at INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0
);
