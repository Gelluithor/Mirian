//! Two-factor authentication: TOTP (RFC 6238 with SHA-1, 6 digits, 30-second steps, the
//! format every authenticator app understands) and ten one-time backup codes.
//!
//! The login first checks the password and, when TOTP is on, returns a short-lived
//! challenge instead of a session; the session is created only after a valid code.

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum_extra::extract::CookieJar;
use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use super::handlers::{UserInfo, limiter_keys, throttle, user_agent};
use super::session::{self, ClientIp, CurrentUser};
use crate::AppState;
use crate::audit;
use crate::db;
use crate::error::ApiError;
use crate::random;

/// Seconds per code.
const STEP: i64 = 30;
/// Codes one step before or after are accepted too (clock drift).
const DRIFT: i64 = 1;
/// How long the second step of a login may take.
const CHALLENGE_SECS: i64 = 300;
/// Wrong codes per challenge before the password must be entered again.
const CHALLENGE_ATTEMPTS: i64 = 5;
const BACKUP_CODES: usize = 10;
/// Letters and digits that cannot be confused when typed from paper (no 0/o, 1/l/i).
const BACKUP_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/auth/totp", get(status))
        .route("/auth/totp/setup", post(setup))
        .route("/auth/totp/enable", post(enable))
        .route("/auth/totp/disable", post(disable))
        .route("/auth/totp/backup-codes", post(regenerate))
        .route("/auth/login/totp", post(login_second_step))
}

// ---------------------------------------------------------------- the algorithm

/// A new random 160-bit secret, base32 without padding.
///
/// # Errors
/// Fails only if the OS random source is unavailable.
pub fn new_secret() -> anyhow::Result<String> {
    Ok(BASE32_NOPAD.encode(&random::bytes::<20>()?))
}

/// The six-digit code for one time step (RFC 4226 dynamic truncation).
fn code_at(key: &[u8], step: i64) -> Option<String> {
    let mut mac = Hmac::<Sha1>::new_from_slice(key).ok()?;
    mac.update(&step.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest.last()? & 0x0f);
    let part: [u8; 4] = digest.get(offset..offset + 4)?.try_into().ok()?;
    let number = u32::from_be_bytes(part) & 0x7fff_ffff;
    Some(format!("{:06}", number % 1_000_000))
}

/// The code an authenticator app shows for `secret` at `now`.
#[must_use]
pub fn code(secret: &str, now: i64) -> Option<String> {
    code_at(
        &BASE32_NOPAD.decode(secret.as_bytes()).ok()?,
        now.div_euclid(STEP),
    )
}

/// The time step a code was valid in, if `code` matches `secret` around `now`.
#[must_use]
pub fn verify(secret: &str, code: &str, now: i64) -> Option<i64> {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let key = BASE32_NOPAD.decode(secret.as_bytes()).ok()?;
    let current = now.div_euclid(STEP);
    (current - DRIFT..=current + DRIFT).find(|step| {
        code_at(&key, *step).is_some_and(|expected| {
            subtle::ConstantTimeEq::ct_eq(expected.as_bytes(), code.as_bytes()).into()
        })
    })
}

/// The `otpauth://` link that authenticator apps read from the QR code.
#[must_use]
pub fn uri(secret: &str, username: &str) -> String {
    let label: String = format!("Mirian:{username}")
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b':' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!(
        "otpauth://totp/{label}?secret={secret}&issuer=Mirian&algorithm=SHA1&digits=6&period=30"
    )
}

fn backup_hash(code: &str) -> Vec<u8> {
    let normalized: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    Sha256::digest(normalized.as_bytes()).to_vec()
}

/// Ten new codes like `k7pmx-3qaht` (about 49 bits each).
fn new_backup_codes() -> anyhow::Result<Vec<String>> {
    (0..BACKUP_CODES)
        .map(|_| {
            let chars = (0..10)
                .map(|_| {
                    random::index(BACKUP_ALPHABET.len())
                        .map(|i| char::from(BACKUP_ALPHABET.get(i).copied().unwrap_or(b'a')))
                })
                .collect::<anyhow::Result<String>>()?;
            Ok(format!("{}-{}", &chars[..5], &chars[5..]))
        })
        .collect()
}

// ---------------------------------------------------------------- storage

type FactorRow = (Option<String>, Option<String>, Option<i64>);

struct Factor {
    secret: Option<String>,
    pending: Option<String>,
    last_step: Option<i64>,
}

async fn factor(db: &SqlitePool, user_id: i64) -> sqlx::Result<Factor> {
    let (secret, pending, last_step): FactorRow =
        sqlx::query_as("SELECT totp_secret, totp_pending, totp_last_step FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_one(db)
            .await?;
    Ok(Factor {
        secret,
        pending,
        last_step,
    })
}

/// Whether the user signs in with a second factor.
///
/// # Errors
/// Fails when the database does.
pub async fn enabled(db: &SqlitePool, user_id: i64) -> sqlx::Result<bool> {
    Ok(factor(db, user_id).await?.secret.is_some())
}

async fn store_backup_codes(db: &SqlitePool, user_id: i64) -> Result<Vec<String>, ApiError> {
    let codes = new_backup_codes()?;
    let mut tx = db.begin().await?;
    sqlx::query("DELETE FROM backup_codes WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    for code in &codes {
        sqlx::query("INSERT INTO backup_codes (user_id, code_hash) VALUES (?, ?)")
            .bind(user_id)
            .bind(backup_hash(code))
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(codes)
}

/// How a second factor was proven.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Proof {
    Code,
    BackupCode,
}

/// Checks an authenticator code (once per time step) or an unused backup code.
async fn check(db: &SqlitePool, user_id: i64, code: &str) -> Result<Option<Proof>, ApiError> {
    let factor = factor(db, user_id).await?;
    let Some(secret) = factor.secret else {
        return Ok(None);
    };
    if let Some(step) = verify(&secret, code, db::now()) {
        if factor.last_step.is_some_and(|last| step <= last) {
            return Ok(None);
        }
        sqlx::query("UPDATE users SET totp_last_step = ? WHERE id = ?")
            .bind(step)
            .bind(user_id)
            .execute(db)
            .await?;
        return Ok(Some(Proof::Code));
    }
    let used = sqlx::query(
        "UPDATE backup_codes SET used_at = ? \
         WHERE user_id = ? AND code_hash = ? AND used_at IS NULL",
    )
    .bind(db::now())
    .bind(user_id)
    .bind(backup_hash(code))
    .execute(db)
    .await?;
    Ok((used.rows_affected() == 1).then_some(Proof::BackupCode))
}

async fn backup_codes_left(db: &SqlitePool, user_id: i64) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COUNT(*) FROM backup_codes WHERE user_id = ? AND used_at IS NULL")
        .bind(user_id)
        .fetch_one(db)
        .await
}

/// Starts the second step of a login and returns the challenge token.
///
/// # Errors
/// Fails on database or randomness errors.
pub async fn challenge(db: &SqlitePool, user_id: i64) -> anyhow::Result<String> {
    let token = random::token()?;
    sqlx::query("DELETE FROM login_challenges WHERE expires_at < ?")
        .bind(db::now())
        .execute(db)
        .await?;
    sqlx::query("INSERT INTO login_challenges (token_hash, user_id, expires_at) VALUES (?, ?, ?)")
        .bind(Sha256::digest(token.as_bytes()).to_vec())
        .bind(user_id)
        .bind(db::now() + CHALLENGE_SECS)
        .execute(db)
        .await?;
    Ok(token)
}

/// Removes the second factor and its backup codes.
///
/// # Errors
/// Fails when the database does.
pub async fn turn_off(db: &SqlitePool, user_id: i64) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query(
        "UPDATE users SET totp_secret = NULL, totp_pending = NULL, totp_last_step = NULL \
         WHERE id = ?",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM backup_codes WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

// ---------------------------------------------------------------- handlers

#[derive(Debug, Serialize)]
struct Status {
    enabled: bool,
    backup_codes_left: i64,
}

async fn status(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<Status>, ApiError> {
    Ok(Json(Status {
        enabled: enabled(&state.db, user.user_id).await?,
        backup_codes_left: backup_codes_left(&state.db, user.user_id).await?,
    }))
}

#[derive(Debug, Serialize)]
struct SetupResponse {
    secret: String,
    uri: String,
}

/// A new secret to scan; it takes effect only after `enable` confirms a code from it.
async fn setup(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<SetupResponse>, ApiError> {
    user.require_recent_auth()?;
    if enabled(&state.db, user.user_id).await? {
        return Err(ApiError::Conflict {
            code: "totp_enabled",
            message: "Two-factor authentication is already on.",
        });
    }
    let secret = new_secret()?;
    sqlx::query("UPDATE users SET totp_pending = ? WHERE id = ?")
        .bind(&secret)
        .bind(user.user_id)
        .execute(&state.db)
        .await?;
    Ok(Json(SetupResponse {
        uri: uri(&secret, &user.username),
        secret,
    }))
}

#[derive(Debug, Deserialize)]
struct CodeRequest {
    code: String,
}

#[derive(Debug, Serialize)]
struct BackupCodes {
    backup_codes: Vec<String>,
}

fn wrong_code() -> ApiError {
    ApiError::bad_request("invalid_code", "The code is not correct.")
}

async fn enable(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Json(body): Json<CodeRequest>,
) -> Result<Json<BackupCodes>, ApiError> {
    user.require_recent_auth()?;
    let keys = limiter_keys(ip, &user.username);
    throttle(&state, &keys)?;
    let factor = factor(&state.db, user.user_id).await?;
    let Some(pending) = factor.pending else {
        return Err(ApiError::Conflict {
            code: "totp_not_started",
            message: "Start the setup again.",
        });
    };
    let Some(step) = verify(&pending, &body.code, db::now()) else {
        state.limiter.failure(&keys);
        return Err(wrong_code());
    };
    state.limiter.success(&keys);
    sqlx::query(
        "UPDATE users SET totp_secret = totp_pending, totp_pending = NULL, totp_last_step = ? \
         WHERE id = ?",
    )
    .bind(step)
    .bind(user.user_id)
    .execute(&state.db)
    .await?;
    let backup_codes = store_backup_codes(&state.db, user.user_id).await?;
    // Other devices signed in with the password alone: they must sign in again.
    sqlx::query("DELETE FROM sessions WHERE user_id = ? AND id != ?")
        .bind(user.user_id)
        .bind(user.session_id)
        .execute(&state.db)
        .await?;
    audit::record(&state.db, Some(&user.username), "totp.enabled", None, ip).await;
    Ok(Json(BackupCodes { backup_codes }))
}

/// Turning the second factor off needs the password and a current code.
async fn disable(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
    Json(body): Json<CodeRequest>,
) -> Result<StatusCode, ApiError> {
    user.require_recent_auth()?;
    let keys = limiter_keys(ip, &user.username);
    throttle(&state, &keys)?;
    if check(&state.db, user.user_id, &body.code).await?.is_none() {
        state.limiter.failure(&keys);
        return Err(wrong_code());
    }
    state.limiter.success(&keys);
    turn_off(&state.db, user.user_id).await?;
    audit::record(&state.db, Some(&user.username), "totp.disabled", None, ip).await;
    Ok(StatusCode::NO_CONTENT)
}

async fn regenerate(
    State(state): State<AppState>,
    user: CurrentUser,
    ClientIp(ip): ClientIp,
) -> Result<Json<BackupCodes>, ApiError> {
    user.require_recent_auth()?;
    if !enabled(&state.db, user.user_id).await? {
        return Err(ApiError::Conflict {
            code: "totp_disabled",
            message: "Two-factor authentication is off.",
        });
    }
    let backup_codes = store_backup_codes(&state.db, user.user_id).await?;
    audit::record(
        &state.db,
        Some(&user.username),
        "totp.backup_codes_renewed",
        None,
        ip,
    )
    .await;
    Ok(Json(BackupCodes { backup_codes }))
}

#[derive(Debug, Deserialize)]
struct SecondStep {
    challenge: String,
    code: String,
}

/// `POST /api/auth/login/totp`: the code after the password.
async fn login_second_step(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    Json(body): Json<SecondStep>,
) -> Result<(CookieJar, Json<UserInfo>), ApiError> {
    let hash = Sha256::digest(body.challenge.as_bytes()).to_vec();
    let row: Option<(i64, String, i64)> = sqlx::query_as(
        "SELECT c.user_id, u.username, c.attempts FROM login_challenges c \
         JOIN users u ON u.id = c.user_id WHERE c.token_hash = ? AND c.expires_at >= ?",
    )
    .bind(&hash)
    .bind(db::now())
    .fetch_optional(&state.db)
    .await?;
    let Some((user_id, username, attempts)) = row else {
        return Err(ApiError::Conflict {
            code: "challenge_expired",
            message: "Sign in again.",
        });
    };
    let keys = limiter_keys(ip, &username);
    throttle(&state, &keys)?;
    let Some(proof) = check(&state.db, user_id, &body.code).await? else {
        state.limiter.failure(&keys);
        audit::record(&state.db, Some(&username), "login.code_rejected", None, ip).await;
        if attempts + 1 >= CHALLENGE_ATTEMPTS {
            sqlx::query("DELETE FROM login_challenges WHERE token_hash = ?")
                .bind(&hash)
                .execute(&state.db)
                .await?;
        } else {
            sqlx::query("UPDATE login_challenges SET attempts = attempts + 1 WHERE token_hash = ?")
                .bind(&hash)
                .execute(&state.db)
                .await?;
        }
        return Err(wrong_code());
    };
    state.limiter.success(&keys);
    sqlx::query("DELETE FROM login_challenges WHERE token_hash = ?")
        .bind(&hash)
        .execute(&state.db)
        .await?;
    let agent = user_agent(&headers);
    let token = session::create(&state.db, user_id, ip, agent).await?;
    let detail = (proof == Proof::BackupCode).then_some("with a backup code");
    audit::record(&state.db, Some(&username), "login.succeeded", detail, ip).await;
    super::devices::signed_in(&state, user_id, &username, ip, agent).await;
    Ok((
        jar.add(session::cookie(token)),
        Json(UserInfo::new(username, db::now())),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RFC_KEY: &[u8] = b"12345678901234567890";

    /// RFC 6238 appendix B, SHA-1 (8-digit values; the last six digits are our code).
    #[test]
    fn matches_the_rfc_test_vectors() {
        for (time, expected) in [
            (59, "94287082"),
            (1_111_111_109, "07081804"),
            (1_111_111_111, "14050471"),
            (1_234_567_890, "89005924"),
            (2_000_000_000, "69279037"),
            (20_000_000_000, "65353130"),
        ] {
            assert_eq!(
                code_at(RFC_KEY, time / STEP).unwrap(),
                expected[2..],
                "time {time}"
            );
        }
    }

    #[test]
    fn accepts_one_step_of_drift() {
        let secret = BASE32_NOPAD.encode(RFC_KEY);
        let now = 1_111_111_111;
        let step = now / STEP;
        let code = code_at(RFC_KEY, step).unwrap();
        assert_eq!(verify(&secret, &code, now), Some(step));
        assert_eq!(verify(&secret, &code, now + STEP), Some(step));
        assert_eq!(verify(&secret, &code, now - STEP), Some(step));
        assert_eq!(verify(&secret, &code, now + 2 * STEP), None);
        let spaced = format!("{} {}", &code[..3], &code[3..]);
        assert_eq!(verify(&secret, &spaced, now), Some(step));
        assert_eq!(verify(&secret, "12345", now), None);
        assert_eq!(verify(&secret, "abcdef", now), None);
    }

    #[test]
    fn uri_for_authenticator_apps() {
        assert_eq!(
            uri("JBSWY3DPEHPK3PXP", "satoshi n"),
            "otpauth://totp/Mirian:satoshi%20n?secret=JBSWY3DPEHPK3PXP&issuer=Mirian\
             &algorithm=SHA1&digits=6&period=30"
        );
    }

    #[test]
    fn backup_codes_are_distinct_and_forgiving_when_typed() {
        let codes = new_backup_codes().unwrap();
        assert_eq!(codes.len(), 10);
        let mut unique = codes.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 10);
        assert!(
            codes
                .iter()
                .all(|c| c.len() == 11 && c.as_bytes()[5] == b'-')
        );
        assert_eq!(backup_hash("ABCDE-fghjk"), backup_hash(" abcdefghjk "));
    }

    #[test]
    fn new_secrets_are_160_bits() {
        let secret = new_secret().unwrap();
        assert_eq!(BASE32_NOPAD.decode(secret.as_bytes()).unwrap().len(), 20);
    }
}
