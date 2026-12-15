//! HTTP handlers for setup, login, logout and password tools.

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::header::USER_AGENT;
use axum::routing::{get, post};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};

use super::password::{self, Strength};
use super::session::{self, ClientIp, CurrentUser, MaybeUser};
use crate::AppState;
use crate::audit;
use crate::db;
use crate::error::ApiError;

/// Header carrying the token returned by `POST /api/setup/verify`.
pub const SETUP_TOKEN_HEADER: &str = "x-mirian-setup-token";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/auth/state", get(auth_state))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/logout-all", post(logout_all))
        .route("/auth/reauth", post(reauth))
        .route("/setup/verify", post(setup_verify))
        .route("/setup/complete", post(setup_complete))
        .route("/password/strength", post(strength))
        .route("/password/generate", post(generate))
}

#[derive(Debug, Serialize)]
pub struct UserInfo {
    username: String,
    /// Unix seconds when the password was last entered in this session.
    authenticated_at: i64,
}

impl UserInfo {
    pub(super) fn new(username: String, authenticated_at: i64) -> Self {
        Self {
            username,
            authenticated_at,
        }
    }
}

impl From<&CurrentUser> for UserInfo {
    fn from(user: &CurrentUser) -> Self {
        Self {
            username: user.username.clone(),
            authenticated_at: user.authenticated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct AuthState {
    setup_required: bool,
    user: Option<UserInfo>,
    /// SHA-256 fingerprint of the panel's TLS certificate, for the user to compare.
    tls_fingerprint: Option<String>,
    /// Ways in from outside the local network that are on (signed-in users only).
    remote_access: Vec<&'static str>,
}

/// `GET /api/auth/state`: what the UI should show (setup, login or the app).
async fn auth_state(State(state): State<AppState>, MaybeUser(user): MaybeUser) -> Json<AuthState> {
    Json(AuthState {
        setup_required: state.setup.required(),
        user: user.as_ref().map(UserInfo::from),
        tls_fingerprint: state.tls_fingerprint.as_deref().map(str::to_owned),
        remote_access: if user.is_some() {
            state.remote.active()
        } else {
            Vec::new()
        },
    })
}

fn ip_key(ip: Option<std::net::IpAddr>) -> String {
    format!(
        "ip:{}",
        ip.map_or_else(|| "unknown".to_owned(), |ip| ip.to_string())
    )
}

pub(super) fn limiter_keys(ip: Option<std::net::IpAddr>, username: &str) -> Vec<String> {
    vec![
        ip_key(ip),
        format!("user:{}", username.trim().to_lowercase()),
    ]
}

pub(super) fn throttle(state: &AppState, keys: &[String]) -> Result<(), ApiError> {
    state
        .limiter
        .check(keys)
        .map_err(|retry_after| ApiError::TooManyAttempts { retry_after })
}

pub(super) fn user_agent(headers: &HeaderMap) -> Option<&str> {
    headers.get(USER_AGENT).and_then(|v| v.to_str().ok())
}

// ---------------------------------------------------------------- setup

#[derive(Debug, Deserialize)]
struct VerifyRequest {
    code: String,
}

#[derive(Debug, Serialize)]
struct VerifyResponse {
    setup_token: String,
}

/// `POST /api/setup/verify`: checks the one-time code and returns a setup token.
async fn setup_verify(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(body): Json<VerifyRequest>,
) -> Result<Json<VerifyResponse>, ApiError> {
    let keys = vec![format!("setup:{}", ip_key(ip))];
    throttle(&state, &keys)?;
    match state.setup.verify_code(&body.code) {
        None => Err(ApiError::Conflict {
            code: "setup_finished",
            message: "The panel is already set up. Please sign in.",
        }),
        Some(false) => {
            state.limiter.failure(&keys);
            audit::record(&state.db, None, "setup.code_rejected", None, ip).await;
            Err(ApiError::bad_request(
                "invalid_setup_code",
                "The setup code is not correct.",
            ))
        }
        Some(true) => {
            state.limiter.success(&keys);
            Ok(Json(VerifyResponse {
                setup_token: state.setup.issue_token()?,
            }))
        }
    }
}

#[derive(Debug, Deserialize)]
struct CompleteRequest {
    username: String,
    password: String,
    /// The language the account was created in; alerts are sent in it.
    #[serde(default)]
    locale: Option<crate::alerts::rules::Language>,
}

/// Usernames: 1–32 characters, letters, digits, `.`, `_` and `-`.
fn validate_username(username: &str) -> Result<&str, ApiError> {
    let name = username.trim();
    let valid = (1..=32).contains(&name.chars().count())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if valid {
        Ok(name)
    } else {
        Err(ApiError::bad_request(
            "invalid_username",
            "Use 1–32 letters, digits, dots, dashes or underscores.",
        ))
    }
}

fn require_acceptable(strength: &Strength) -> Result<(), ApiError> {
    if strength.acceptable {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "weak_password",
            "The password is too weak. Use at least 12 characters, ideally several words.",
        ))
    }
}

/// `POST /api/setup/complete`: creates the first account and signs it in.
async fn setup_complete(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    Json(body): Json<CompleteRequest>,
) -> Result<(CookieJar, Json<UserInfo>), ApiError> {
    let token = headers
        .get(SETUP_TOKEN_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if !state.setup.check_token(token) {
        return Err(ApiError::Forbidden {
            code: "setup_token_invalid",
            message: "Enter the setup code again.",
        });
    }
    let username = validate_username(&body.username)?.to_owned();
    require_acceptable(&password::assess(&body.password, &username))?;
    let hash = password::hash(body.password).await?;

    let now = db::now();
    let mut tx = state.db.begin().await?;
    let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&mut *tx)
        .await?;
    if users > 0 {
        return Err(ApiError::Conflict {
            code: "setup_finished",
            message: "The panel is already set up. Please sign in.",
        });
    }
    let user_id: i64 = sqlx::query_scalar(
        "INSERT INTO users (username, password_hash, created_at, password_changed_at)
         VALUES (?, ?, ?, ?) RETURNING id",
    )
    .bind(&username)
    .bind(&hash)
    .bind(now)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    state.setup.finish();
    if let Some(language) = body.locale {
        let mut rules = crate::alerts::rules::Rules::load(&state.db).await?;
        rules.language = language;
        rules.save(&state.db).await?;
    }

    let token = session::create(&state.db, user_id, ip, user_agent(&headers)).await?;
    audit::record(&state.db, Some(&username), "setup.completed", None, ip).await;
    super::devices::signed_in(&state, user_id, &username, ip, user_agent(&headers)).await;
    tracing::info!(
        username,
        "first account created; setup code is no longer valid"
    );
    Ok((
        jar.add(session::cookie(token)),
        Json(UserInfo {
            username,
            authenticated_at: now,
        }),
    ))
}

// ---------------------------------------------------------------- login

#[derive(Debug, Deserialize)]
struct LoginRequest {
    username: String,
    password: String,
}

/// A session, or the request for the second factor.
#[derive(Debug, Serialize)]
#[serde(untagged)]
enum LoginResponse {
    User(UserInfo),
    Totp {
        totp_required: bool,
        challenge: String,
    },
}

#[derive(sqlx::FromRow)]
struct UserRow {
    id: i64,
    username: String,
    password_hash: String,
}

/// `POST /api/auth/login`.
async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    Json(body): Json<LoginRequest>,
) -> Result<(CookieJar, Json<LoginResponse>), ApiError> {
    let keys = limiter_keys(ip, &body.username);
    throttle(&state, &keys)?;
    if body.password.len() > password::MAX_BYTES {
        return Err(ApiError::InvalidCredentials);
    }

    let user: Option<UserRow> =
        sqlx::query_as("SELECT id, username, password_hash FROM users WHERE username = ?")
            .bind(body.username.trim())
            .fetch_optional(&state.db)
            .await?;
    let valid = if let Some(user) = &user {
        password::verify(body.password, user.password_hash.clone()).await?
    } else {
        // Spend the same time as a real check so timing doesn't reveal usernames.
        if let Some(dummy) = password::DUMMY_HASH.as_ref() {
            password::verify(body.password, dummy.clone()).await?;
        }
        false
    };

    let Some(user) = user.filter(|_| valid) else {
        state.limiter.failure(&keys);
        audit::record(
            &state.db,
            Some(body.username.trim()),
            "login.failed",
            None,
            ip,
        )
        .await;
        return Err(ApiError::InvalidCredentials);
    };

    state.limiter.success(&keys);
    if super::totp::enabled(&state.db, user.id).await? {
        let challenge = super::totp::challenge(&state.db, user.id).await?;
        return Ok((
            jar,
            Json(LoginResponse::Totp {
                totp_required: true,
                challenge,
            }),
        ));
    }
    let token = session::create(&state.db, user.id, ip, user_agent(&headers)).await?;
    audit::record(&state.db, Some(&user.username), "login.succeeded", None, ip).await;
    super::devices::signed_in(&state, user.id, &user.username, ip, user_agent(&headers)).await;
    Ok((
        jar.add(session::cookie(token)),
        Json(LoginResponse::User(UserInfo {
            username: user.username,
            authenticated_at: db::now(),
        })),
    ))
}

/// `POST /api/auth/logout`: ends this session.
async fn logout(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    MaybeUser(user): MaybeUser,
    jar: CookieJar,
) -> Result<CookieJar, ApiError> {
    if let Some(user) = user {
        sqlx::query("DELETE FROM sessions WHERE id = ?")
            .bind(user.session_id)
            .execute(&state.db)
            .await?;
        audit::record(&state.db, Some(&user.username), "logout", None, ip).await;
    }
    Ok(jar.add(session::removal_cookie()))
}

#[derive(Debug, Serialize)]
struct LogoutAllResponse {
    sessions_ended: u64,
}

/// `POST /api/auth/logout-all`: ends every session of the user, including this one.
async fn logout_all(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    user: CurrentUser,
    jar: CookieJar,
) -> Result<(CookieJar, Json<LogoutAllResponse>), ApiError> {
    let result = sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(user.user_id)
        .execute(&state.db)
        .await?;
    let ended = result.rows_affected();
    audit::record(
        &state.db,
        Some(&user.username),
        "logout.all_devices",
        Some(&format!("{ended} sessions ended")),
        ip,
    )
    .await;
    Ok((
        jar.add(session::removal_cookie()),
        Json(LogoutAllResponse {
            sessions_ended: ended,
        }),
    ))
}

#[derive(Debug, Deserialize)]
struct ReauthRequest {
    password: String,
}

/// `POST /api/auth/reauth`: confirms the password for dangerous actions.
async fn reauth(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    user: CurrentUser,
    Json(body): Json<ReauthRequest>,
) -> Result<Json<UserInfo>, ApiError> {
    let keys = limiter_keys(ip, &user.username);
    throttle(&state, &keys)?;
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
        .bind(user.user_id)
        .fetch_one(&state.db)
        .await?;
    if body.password.len() > password::MAX_BYTES || !password::verify(body.password, hash).await? {
        state.limiter.failure(&keys);
        audit::record(&state.db, Some(&user.username), "reauth.failed", None, ip).await;
        return Err(ApiError::InvalidCredentials);
    }
    state.limiter.success(&keys);
    let now = db::now();
    sqlx::query("UPDATE sessions SET authenticated_at = ? WHERE id = ?")
        .bind(now)
        .bind(user.session_id)
        .execute(&state.db)
        .await?;
    audit::record(
        &state.db,
        Some(&user.username),
        "reauth.succeeded",
        None,
        ip,
    )
    .await;
    Ok(Json(UserInfo {
        username: user.username,
        authenticated_at: now,
    }))
}

// ---------------------------------------------------------------- password tools

/// Password tools are available to a signed-in user or during setup (with a setup token).
fn password_tools_allowed(
    state: &AppState,
    headers: &HeaderMap,
    user: Option<&CurrentUser>,
) -> Result<(), ApiError> {
    let setup_ok = headers
        .get(SETUP_TOKEN_HEADER)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| state.setup.check_token(t));
    if user.is_some() || setup_ok {
        Ok(())
    } else {
        Err(ApiError::Unauthorized)
    }
}

#[derive(Debug, Deserialize)]
struct StrengthRequest {
    password: String,
    #[serde(default)]
    username: String,
}

/// `POST /api/password/strength`: zxcvbn score and feedback for the meter.
async fn strength(
    State(state): State<AppState>,
    MaybeUser(user): MaybeUser,
    headers: HeaderMap,
    Json(body): Json<StrengthRequest>,
) -> Result<Json<Strength>, ApiError> {
    password_tools_allowed(&state, &headers, user.as_ref())?;
    let username = user.map_or(body.username, |u| u.username);
    Ok(Json(password::assess(&body.password, &username)))
}

#[derive(Debug, Serialize)]
struct GenerateResponse {
    passphrase: String,
}

/// `POST /api/password/generate`: a random six-word passphrase.
async fn generate(
    State(state): State<AppState>,
    MaybeUser(user): MaybeUser,
    headers: HeaderMap,
) -> Result<Json<GenerateResponse>, ApiError> {
    password_tools_allowed(&state, &headers, user.as_ref())?;
    Ok(Json(GenerateResponse {
        passphrase: password::passphrase()?,
    }))
}

#[cfg(test)]
mod tests {
    use super::validate_username;

    #[test]
    fn usernames() {
        assert_eq!(validate_username("  admin ").unwrap(), "admin");
        assert!(validate_username("alice.b-c_d").is_ok());
        assert!(validate_username("").is_err());
        assert!(validate_username("has space").is_err());
        assert!(validate_username("<script>").is_err());
        assert!(validate_username(&"a".repeat(33)).is_err());
    }
}
