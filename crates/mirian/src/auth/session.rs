//! Sessions: random 256-bit tokens in an `HttpOnly` cookie, stored only as SHA-256 hashes.

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use super::{REAUTH_WINDOW, SESSION_TTL};
use crate::AppState;
use crate::db;
use crate::error::ApiError;
use crate::random;

/// `__Host-` prefix: the browser only accepts it with `Secure`, `Path=/` and no `Domain`.
pub const COOKIE_NAME: &str = "__Host-mirian_session";
/// Expiry is extended (and the cookie re-issued) at most this often.
const REFRESH_AFTER_SECS: i64 = 3600;

fn ttl_secs() -> i64 {
    i64::try_from(SESSION_TTL.as_secs()).unwrap_or(i64::MAX)
}

fn token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// Builds the session cookie.
pub fn cookie(token: String) -> Cookie<'static> {
    Cookie::build((COOKIE_NAME, token))
        .http_only(true)
        .secure(true)
        .same_site(SameSite::Strict)
        .path("/")
        .max_age(time::Duration::seconds(ttl_secs()))
        .build()
}

/// A cookie that deletes the session cookie in the browser.
pub fn removal_cookie() -> Cookie<'static> {
    let mut c = cookie(String::new());
    c.make_removal();
    c
}

/// Creates a session and returns its token (to be put into the cookie).
///
/// # Errors
/// Fails on database or randomness errors.
pub async fn create(
    db: &SqlitePool,
    user_id: i64,
    ip: Option<IpAddr>,
    user_agent: Option<&str>,
) -> anyhow::Result<String> {
    let token = random::token()?;
    let now = db::now();
    sqlx::query(
        "INSERT INTO sessions
         (token_hash, user_id, created_at, last_seen_at, expires_at, authenticated_at, ip, user_agent)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(token_hash(&token))
    .bind(user_id)
    .bind(now)
    .bind(now)
    .bind(now + ttl_secs())
    .bind(now)
    .bind(ip.map(|ip| ip.to_string()))
    .bind(user_agent.map(|ua| ua.chars().take(200).collect::<String>()))
    .execute(db)
    .await?;
    Ok(token)
}

/// Deletes expired sessions.
///
/// # Errors
/// Fails on database errors.
pub async fn purge_expired(db: &SqlitePool) -> anyhow::Result<u64> {
    let result = sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
        .bind(db::now())
        .execute(db)
        .await?;
    Ok(result.rows_affected())
}

/// Whether a session still exists and has not expired (for long-lived streams).
pub async fn is_active(db: &SqlitePool, session_id: i64) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT 1 FROM sessions WHERE id = ? AND expires_at > ?")
        .bind(session_id)
        .bind(db::now())
        .fetch_optional(db)
        .await
        .is_ok_and(|row| row.is_some())
}

/// The signed-in user, extracted from the session cookie. Rejects with 401 otherwise.
#[derive(Debug, Clone)]
pub struct CurrentUser {
    pub user_id: i64,
    pub username: String,
    pub session_id: i64,
    /// When the password was last entered in this session (login or confirmation).
    pub authenticated_at: i64,
}

impl CurrentUser {
    /// Dangerous actions call this: it fails unless the password was entered recently.
    ///
    /// # Errors
    /// [`ApiError::ReauthRequired`] if the last confirmation is older than 10 minutes.
    pub fn require_recent_auth(&self) -> Result<(), ApiError> {
        let window = i64::try_from(REAUTH_WINDOW.as_secs()).unwrap_or(i64::MAX);
        if db::now() - self.authenticated_at <= window {
            Ok(())
        } else {
            Err(ApiError::ReauthRequired)
        }
    }
}

#[derive(sqlx::FromRow)]
struct SessionRow {
    session_id: i64,
    user_id: i64,
    username: String,
    authenticated_at: i64,
    last_seen_at: i64,
}

async fn lookup(db: &SqlitePool, token: &str) -> Result<Option<SessionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id AS session_id, s.user_id, u.username, s.authenticated_at, s.last_seen_at
         FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = ? AND s.expires_at > ?",
    )
    .bind(token_hash(token))
    .bind(db::now())
    .fetch_optional(db)
    .await
}

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        if let Some(user) = parts.extensions.get::<Self>() {
            return Ok(user.clone());
        }
        let jar = CookieJar::from_headers(&parts.headers);
        let token = jar.get(COOKIE_NAME).ok_or(ApiError::Unauthorized)?;
        let row = lookup(&state.db, token.value())
            .await?
            .ok_or(ApiError::Unauthorized)?;
        let user = Self {
            user_id: row.user_id,
            username: row.username,
            session_id: row.session_id,
            authenticated_at: row.authenticated_at,
        };
        parts.extensions.insert(user.clone());
        Ok(user)
    }
}

/// Optional variant: `None` when nobody is signed in.
#[derive(Debug, Clone)]
pub struct MaybeUser(pub Option<CurrentUser>);

impl FromRequestParts<AppState> for MaybeUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        match CurrentUser::from_request_parts(parts, state).await {
            Ok(user) => Ok(Self(Some(user))),
            Err(ApiError::Unauthorized) => Ok(Self(None)),
            Err(err) => Err(err),
        }
    }
}

/// Client IP address from the TCP connection.
#[derive(Debug, Clone, Copy)]
pub struct ClientIp(pub Option<IpAddr>);

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        // The `ConnectInfo` extractor also honours `MockConnectInfo` (used in tests).
        let info = ConnectInfo::<SocketAddr>::from_request_parts(parts, state).await;
        let peer = info.ok().map(|ci| ci.0.ip().to_canonical());
        // Tailscale serve and a local reverse proxy connect from loopback and name the
        // real client in the last `X-Forwarded-For` entry. Nobody else is believed.
        let forwarded = peer
            .filter(IpAddr::is_loopback)
            .and_then(|_| forwarded_for(&parts.headers));
        Ok(Self(forwarded.or(peer)))
    }
}

/// The last address in `X-Forwarded-For`: the one the nearest proxy added.
fn forwarded_for(headers: &axum::http::HeaderMap) -> Option<IpAddr> {
    let value = headers.get_all("x-forwarded-for").into_iter().next_back()?;
    let last = value.to_str().ok()?.rsplit(',').next()?.trim();
    last.parse::<IpAddr>().ok().map(|ip| ip.to_canonical())
}

/// Middleware: slides the session expiry on activity (7 days from the last request) and
/// re-issues the cookie with a fresh `Max-Age`. Runs at most once an hour per session.
pub async fn refresh(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let token = CookieJar::from_headers(request.headers())
        .get(COOKIE_NAME)
        .map(|c| c.value().to_owned());
    let response = next.run(request).await;
    let Some(token) = token else {
        return response;
    };
    // Don't overwrite a cookie the handler itself set or removed (login, logout).
    if response
        .headers()
        .contains_key(axum::http::header::SET_COOKIE)
    {
        return response;
    }

    let now = db::now();
    let row = match lookup(&state.db, &token).await {
        Ok(Some(row)) if now - row.last_seen_at >= REFRESH_AFTER_SECS => row,
        Ok(_) => return response,
        Err(err) => {
            tracing::warn!(error = %err, "cannot refresh session");
            return response;
        }
    };
    let updated = sqlx::query("UPDATE sessions SET last_seen_at = ?, expires_at = ? WHERE id = ?")
        .bind(now)
        .bind(now + ttl_secs())
        .bind(row.session_id)
        .execute(&state.db)
        .await;
    if let Err(err) = updated {
        tracing::warn!(error = %err, "cannot refresh session");
        return response;
    }
    (CookieJar::new().add(cookie(token)), response).into_response()
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderMap;

    use super::*;

    #[test]
    fn the_nearest_proxy_names_the_client() {
        let mut headers = HeaderMap::new();
        assert_eq!(forwarded_for(&headers), None);
        headers.insert(
            "x-forwarded-for",
            "10.0.0.1, 100.101.102.103".parse().unwrap(),
        );
        assert_eq!(
            forwarded_for(&headers),
            Some(IpAddr::from([100, 101, 102, 103]))
        );
        headers.insert("x-forwarded-for", "::ffff:198.51.100.4".parse().unwrap());
        assert_eq!(
            forwarded_for(&headers),
            Some(IpAddr::from([198, 51, 100, 4]))
        );
        headers.insert("x-forwarded-for", "nonsense".parse().unwrap());
        assert_eq!(forwarded_for(&headers), None);
    }
}
