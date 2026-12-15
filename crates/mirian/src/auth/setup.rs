//! First run: a one-time setup code is required before the first account can be created.
//!
//! Without it, anyone on the network who opens the panel first could create the admin
//! account. The code is written to the service log (journald) and to a file in the data
//! directory that only the service user and root can read.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Context;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use subtle::ConstantTimeEq;

use crate::random;

/// Crockford base32 without I, L, O, U: easy to read and type.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_CHARS: usize = 12;
/// After entering the code, the browser has this long to create the account.
const TOKEN_TTL: Duration = Duration::from_mins(30);
pub const CODE_FILE: &str = "setup-code";

#[derive(Debug)]
struct Pending {
    code: String,
    file: Option<PathBuf>,
    tokens: Vec<([u8; 32], Instant)>,
}

/// Setup state shared by the request handlers.
#[derive(Debug, Default)]
pub struct SetupState {
    pending: Mutex<Option<Pending>>,
}

impl SetupState {
    /// No setup needed (an account exists).
    pub fn done() -> Self {
        Self::default()
    }

    /// Setup is pending with the given code.
    pub fn pending(code: String, file: Option<PathBuf>) -> Self {
        Self {
            pending: Mutex::new(Some(Pending {
                code,
                file,
                tokens: Vec::new(),
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Pending>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn required(&self) -> bool {
        self.lock().is_some()
    }

    /// Checks the code in constant time. `None` when setup is already finished.
    pub fn verify_code(&self, input: &str) -> Option<bool> {
        let guard = self.lock();
        let pending = guard.as_ref()?;
        let given = normalize(input);
        Some(
            given.len() == pending.code.len()
                && bool::from(given.as_bytes().ct_eq(pending.code.as_bytes())),
        )
    }

    /// Issues a short-lived token proving the code was entered.
    ///
    /// # Errors
    /// Fails if setup is finished or randomness is unavailable.
    pub fn issue_token(&self) -> anyhow::Result<String> {
        let token = random::token()?;
        let mut guard = self.lock();
        let pending = guard.as_mut().context("setup is already finished")?;
        let now = Instant::now();
        pending.tokens.retain(|(_, expires)| *expires > now);
        pending
            .tokens
            .push((Sha256::digest(token.as_bytes()).into(), now + TOKEN_TTL));
        Ok(token)
    }

    pub fn check_token(&self, token: &str) -> bool {
        let guard = self.lock();
        let Some(pending) = guard.as_ref() else {
            return false;
        };
        let hash: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let now = Instant::now();
        pending
            .tokens
            .iter()
            .any(|(h, expires)| *expires > now && bool::from(h.ct_eq(&hash)))
    }

    /// Ends setup: the code and all tokens stop working and the code file is deleted.
    pub fn finish(&self) {
        if let Some(pending) = self.lock().take()
            && let Some(file) = pending.file
            && let Err(err) = std::fs::remove_file(&file)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(error = %err, file = %file.display(), "cannot delete setup code file");
        }
    }
}

/// Uppercases, drops separators and maps look-alike characters (O→0, I/L→1).
fn normalize(input: &str) -> String {
    input
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect()
}

/// Generates a 12-character code (60 bits).
///
/// # Errors
/// Fails only if the OS random source is unavailable.
pub fn generate_code() -> anyhow::Result<String> {
    let bytes = random::bytes::<CODE_CHARS>()?;
    Ok(bytes
        .iter()
        .map(|b| char::from(ALPHABET[usize::from(b & 31)]))
        .collect())
}

/// Formats a code for display: `ABCD-EFGH-JKMN`.
pub fn display(code: &str) -> String {
    code.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

/// Prepares setup at startup: when no account exists, creates a code, logs it and writes
/// it to `<data_dir>/setup-code` with mode 0600.
///
/// # Errors
/// Fails on database or file errors.
pub async fn init(db: &SqlitePool, data_dir: &Path) -> anyhow::Result<SetupState> {
    let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(db)
        .await?;
    let file = data_dir.join(CODE_FILE);
    if users > 0 {
        if let Err(err) = std::fs::remove_file(&file)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(error = %err, "cannot delete stale setup code file");
        }
        return Ok(SetupState::done());
    }
    let code = generate_code()?;
    write_private(&file, &format!("{}\n", display(&code)))
        .with_context(|| format!("cannot write {}", file.display()))?;
    tracing::warn!(
        "No account exists yet. Open the panel and enter this one-time setup code: {} \
         (also stored in {})",
        display(&code),
        file.display()
    );
    Ok(SetupState::pending(code, Some(file)))
}

/// Writes a file readable only by its owner.
///
/// # Errors
/// Fails on file system errors.
pub fn write_private(path: &Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(contents.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_twelve_unambiguous_chars() {
        let code = generate_code().unwrap();
        assert_eq!(code.len(), 12);
        assert!(code.bytes().all(|b| ALPHABET.contains(&b)));
        assert_eq!(display("ABCDEFGHJKMN"), "ABCD-EFGH-JKMN");
    }

    #[test]
    fn verification_is_forgiving_about_format() {
        let state = SetupState::pending("AB01CDEFGH1K".into(), None);
        assert_eq!(state.verify_code("ab01-cdef-gh1k"), Some(true));
        assert_eq!(state.verify_code("ABO1 CDEF GHIK"), Some(true));
        assert_eq!(state.verify_code("AB01CDEFGH1X"), Some(false));
        assert_eq!(state.verify_code(""), Some(false));
    }

    #[test]
    fn tokens_work_until_finished() {
        let state = SetupState::pending("AB01CDEFGH1K".into(), None);
        let token = state.issue_token().unwrap();
        assert!(state.check_token(&token));
        assert!(!state.check_token("forged"));
        state.finish();
        assert!(!state.required());
        assert!(!state.check_token(&token));
        assert_eq!(state.verify_code("AB01CDEFGH1K"), None);
    }

    #[cfg(unix)]
    #[test]
    fn code_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CODE_FILE);
        write_private(&path, "x").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
