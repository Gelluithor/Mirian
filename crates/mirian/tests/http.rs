//! HTTP-level tests of the router (no network): static assets, security headers and the
//! whole authentication flow against an in-memory database.
#![allow(clippy::unwrap_used, reason = "tests fail loudly on unexpected errors")]

use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use http_body_util::BodyExt;
use mirian::auth::setup::SetupState;
use mirian::monitor::Monitor;
use mirian::{AppState, db, router};
use serde_json::{Value, json};
use tower::ServiceExt;

const CODE: &str = "ABCD2345EFGH";
const PASSWORD: &str = "velvet-quarry-otter-lantern";

struct TestApp {
    app: Router,
}

impl TestApp {
    async fn new() -> Self {
        Self::with_setup(SetupState::pending(CODE.into(), None)).await
    }

    async fn with_setup(setup: SetupState) -> Self {
        let pool = db::open_in_memory().await.unwrap();
        let monitor = Monitor::spawn(
            pool.clone(),
            std::env::temp_dir(),
            mirian::control::Tools::default(),
        );
        let state = AppState::new(
            pool,
            setup,
            Some("AA:BB".into()),
            monitor,
            mirian::control::Tools::default(),
            offline_installer(),
        );
        let app = router(state).layer(MockConnectInfo(SocketAddr::from(([192, 0, 2, 7], 50000))));
        Self { app }
    }

    async fn send(&self, request: Request<Body>) -> Response {
        self.app.clone().oneshot(request).await.unwrap()
    }

    async fn get(&self, path: &str, cookie: Option<&str>) -> Response {
        let mut req = Request::get(path);
        if let Some(c) = cookie {
            req = req.header(header::COOKIE, c);
        }
        self.send(req.body(Body::empty()).unwrap()).await
    }

    async fn post(
        &self,
        path: &str,
        body: &Value,
        cookie: Option<&str>,
        extra: &[(&str, &str)],
    ) -> Response {
        let mut req = Request::post(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-mirian-csrf", "1");
        if let Some(c) = cookie {
            req = req.header(header::COOKIE, c);
        }
        for (k, v) in extra {
            req = req.header(*k, *v);
        }
        self.send(req.body(Body::from(body.to_string())).unwrap())
            .await
    }

    /// Runs the first-run setup and returns the session cookie (`name=value`).
    async fn setup_account(&self) -> String {
        let res = self
            .post("/api/setup/verify", &json!({ "code": CODE }), None, &[])
            .await;
        assert_eq!(res.status(), StatusCode::OK);
        let token = json_body(res).await["setup_token"]
            .as_str()
            .unwrap()
            .to_owned();
        let res = self
            .post(
                "/api/setup/complete",
                &json!({ "username": "satoshi", "password": PASSWORD }),
                None,
                &[("x-mirian-setup-token", &token)],
            )
            .await;
        assert_eq!(res.status(), StatusCode::OK);
        session_cookie(&res).unwrap()
    }

    async fn login(&self, username: &str, password: &str) -> Response {
        self.post(
            "/api/auth/login",
            &json!({ "username": username, "password": password }),
            None,
            &[],
        )
        .await
    }
}

async fn json_body(response: Response) -> Value {
    let body = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&body).unwrap()
}

fn set_cookie(response: &Response) -> Option<String> {
    response
        .headers()
        .get(header::SET_COOKIE)
        .map(|v| v.to_str().unwrap().to_owned())
}

/// `name=value` of the session cookie, if the response sets a non-empty one.
fn session_cookie(response: &Response) -> Option<String> {
    let raw = set_cookie(response)?;
    let pair = raw.split(';').next()?.to_owned();
    (!pair.ends_with('=')).then_some(pair)
}

// ------------------------------------------------------------ static assets and headers

#[tokio::test]
async fn health_reports_version() {
    let app = TestApp::new().await;
    let response = app.get("/api/health", None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let json = json_body(response).await;
    assert_eq!(json["status"], "ok");
    assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
}

#[tokio::test]
async fn unknown_api_route_is_json_404() {
    let app = TestApp::new().await;
    let response = app.get("/api/does-not-exist", None).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_body(response).await["error"]["code"], "not_found");
}

#[tokio::test]
async fn security_headers_on_every_response() {
    let app = TestApp::new().await;
    for path in ["/api/health", "/", "/settings", "/api/nope"] {
        let response = app.get(path, None).await;
        let headers = response.headers();
        assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY", "{path}");
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff", "{path}");
        let csp = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(csp.contains("default-src 'none'"), "{path}");
        assert!(!csp.contains("unsafe-inline"), "{path}");
    }
}

#[tokio::test]
async fn missing_asset_is_404_not_spa() {
    let app = TestApp::new().await;
    let response = app.get("/_app/immutable/missing.js", None).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn client_routes_serve_the_app_shell() {
    let app = TestApp::new().await;
    let response = app.get("/settings", None).await;
    if mirian::assets::frontend_present() {
        assert_eq!(response.status(), StatusCode::OK);
        let ct = response.headers()[header::CONTENT_TYPE].to_str().unwrap();
        assert!(ct.starts_with("text/html"), "{ct}");
    } else {
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
}

// ------------------------------------------------------------ first-run setup

#[tokio::test]
async fn fresh_install_requires_setup() {
    let app = TestApp::new().await;
    let json = json_body(app.get("/api/auth/state", None).await).await;
    assert_eq!(json["setup_required"], true);
    assert_eq!(json["user"], Value::Null);
    assert_eq!(json["tls_fingerprint"], "AA:BB");
}

#[tokio::test]
async fn wrong_setup_code_is_rejected_and_throttled() {
    let app = TestApp::new().await;
    for _ in 0..4 {
        let res = app
            .post(
                "/api/setup/verify",
                &json!({ "code": "WRONGCODE000" }),
                None,
                &[],
            )
            .await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        assert_eq!(json_body(res).await["error"]["code"], "invalid_setup_code");
    }
    // Now blocked, even with the right code.
    let res = app
        .post("/api/setup/verify", &json!({ "code": CODE }), None, &[])
        .await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(res.headers().contains_key(header::RETRY_AFTER));
}

#[tokio::test]
async fn setup_requires_token_and_strong_password() {
    let app = TestApp::new().await;
    let body = json!({ "username": "satoshi", "password": PASSWORD });
    let res = app.post("/api/setup/complete", &body, None, &[]).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    let res = app
        .post(
            "/api/setup/verify",
            &json!({ "code": "abcd-2345-efgh" }),
            None,
            &[],
        )
        .await;
    let token = json_body(res).await["setup_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let weak = json!({ "username": "satoshi", "password": "password1234" });
    let res = app
        .post(
            "/api/setup/complete",
            &weak,
            None,
            &[("x-mirian-setup-token", &token)],
        )
        .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json_body(res).await["error"]["code"], "weak_password");
}

#[tokio::test]
async fn setup_creates_account_sets_secure_cookie_and_ends() {
    let app = TestApp::new().await;
    let res = app
        .post("/api/setup/verify", &json!({ "code": CODE }), None, &[])
        .await;
    let token = json_body(res).await["setup_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let res = app
        .post(
            "/api/setup/complete",
            &json!({ "username": "satoshi", "password": PASSWORD }),
            None,
            &[("x-mirian-setup-token", &token)],
        )
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    let raw = set_cookie(&res).unwrap();
    assert!(raw.starts_with("__Host-mirian_session="), "{raw}");
    for attr in [
        "HttpOnly",
        "Secure",
        "SameSite=Strict",
        "Path=/",
        "Max-Age=604800",
    ] {
        assert!(raw.contains(attr), "missing {attr} in {raw}");
    }
    let cookie = session_cookie(&res).unwrap();
    // The token is 256 bits of randomness (43 base64url characters).
    assert_eq!(cookie.split_once('=').unwrap().1.len(), 43);

    let state = json_body(app.get("/api/auth/state", Some(&cookie)).await).await;
    assert_eq!(state["setup_required"], false);
    assert_eq!(state["user"]["username"], "satoshi");

    // The code and the token no longer work.
    let res = app
        .post("/api/setup/verify", &json!({ "code": CODE }), None, &[])
        .await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    let res = app
        .post(
            "/api/setup/complete",
            &json!({ "username": "mallory", "password": PASSWORD }),
            None,
            &[("x-mirian-setup-token", &token)],
        )
        .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn finished_install_has_no_setup() {
    let app = TestApp::with_setup(SetupState::done()).await;
    let json = json_body(app.get("/api/auth/state", None).await).await;
    assert_eq!(json["setup_required"], false);
    let res = app
        .post("/api/setup/verify", &json!({ "code": CODE }), None, &[])
        .await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
}

// ------------------------------------------------------------ CSRF

#[tokio::test]
async fn state_changing_requests_need_csrf_header_and_same_origin() {
    let app = TestApp::new().await;
    let req = Request::post("/api/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "username": "a", "password": "b" }).to_string(),
        ))
        .unwrap();
    let res = app.send(req).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_body(res).await["error"]["code"], "csrf");

    let res = app
        .post(
            "/api/auth/login",
            &json!({ "username": "a", "password": "b" }),
            None,
            &[
                ("origin", "https://evil.example"),
                ("host", "mirian.local:8443"),
            ],
        )
        .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    let res = app
        .post(
            "/api/auth/login",
            &json!({ "username": "a", "password": "b" }),
            None,
            &[
                ("origin", "https://mirian.local:8443"),
                ("host", "mirian.local:8443"),
            ],
        )
        .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn same_origin_check_uses_the_authority_over_http2() {
    // Over HTTP/2 browsers send `:authority` (the request URI) instead of `Host`.
    let app = TestApp::new().await;
    let login = json!({ "username": "a", "password": "b" });
    let url = "https://mirian.local:8443/api/auth/login";

    let res = app
        .post(
            url,
            &login,
            None,
            &[("origin", "https://mirian.local:8443")],
        )
        .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = app
        .post(url, &login, None, &[("origin", "https://evil.example")])
        .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

// ------------------------------------------------------------ login, sessions, audit

#[tokio::test]
async fn login_logout_and_audit_trail() {
    let app = TestApp::new().await;
    app.setup_account().await;

    let res = app.login("satoshi", "wrong password here").await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_body(res).await["error"]["code"], "invalid_credentials");
    let res = app.login("nobody", PASSWORD).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // Usernames are case-insensitive.
    let res = app.login("Satoshi", PASSWORD).await;
    assert_eq!(res.status(), StatusCode::OK);
    let cookie = session_cookie(&res).unwrap();

    let res = app.get("/api/audit", Some(&cookie)).await;
    assert_eq!(res.status(), StatusCode::OK);
    let entries = json_body(res).await["entries"].as_array().unwrap().clone();
    let actions: Vec<&str> = entries
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        [
            "login.succeeded",
            "login.failed",
            "login.failed",
            "setup.completed"
        ]
    );
    assert_eq!(entries[0]["ip"], "192.0.2.7");
    // Secrets never end up in the audit log.
    let dump = serde_json::to_string(&entries).unwrap();
    assert!(!dump.contains(PASSWORD) && !dump.contains("wrong password"));

    let res = app
        .post("/api/auth/logout", &json!({}), Some(&cookie), &[])
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(session_cookie(&res).is_none(), "cookie must be cleared");
    let res = app.get("/api/audit", Some(&cookie)).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn audit_log_requires_login() {
    let app = TestApp::new().await;
    assert_eq!(
        app.get("/api/audit", None).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let forged = "__Host-mirian_session=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    assert_eq!(
        app.get("/api/audit", Some(forged)).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn repeated_failures_are_throttled_per_account() {
    let app = TestApp::new().await;
    app.setup_account().await;
    for _ in 0..4 {
        let res = app.login("satoshi", "not the right one").await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    }
    let res = app.login("satoshi", PASSWORD).await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    let json = json_body(res).await;
    assert_eq!(json["error"]["code"], "too_many_attempts");
    assert!(json["error"]["retry_after"].as_u64().unwrap() >= 1);
}

#[tokio::test]
async fn logout_all_devices_ends_every_session() {
    let app = TestApp::new().await;
    let first = app.setup_account().await;
    let second = session_cookie(&app.login("satoshi", PASSWORD).await).unwrap();
    assert_eq!(
        app.get("/api/audit", Some(&first)).await.status(),
        StatusCode::OK
    );

    let res = app
        .post("/api/auth/logout-all", &json!({}), Some(&second), &[])
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(json_body(res).await["sessions_ended"], 2);
    assert_eq!(
        app.get("/api/audit", Some(&first)).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.get("/api/audit", Some(&second)).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn reauth_checks_the_password() {
    let app = TestApp::new().await;
    let cookie = app.setup_account().await;
    let res = app
        .post(
            "/api/auth/reauth",
            &json!({ "password": "nope nope nope" }),
            Some(&cookie),
            &[],
        )
        .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = app
        .post(
            "/api/auth/reauth",
            &json!({ "password": PASSWORD }),
            Some(&cookie),
            &[],
        )
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(json_body(res).await["authenticated_at"].as_i64().unwrap() > 0);
}

#[tokio::test]
async fn password_tools_need_setup_token_or_session() {
    let app = TestApp::new().await;
    let res = app
        .post("/api/password/generate", &json!({}), None, &[])
        .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let cookie = app.setup_account().await;
    let res = app
        .post("/api/password/generate", &json!({}), Some(&cookie), &[])
        .await;
    let phrase = json_body(res).await["passphrase"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(phrase.split('-').count(), 6);

    let res = app
        .post(
            "/api/password/strength",
            &json!({ "password": "password1234" }),
            Some(&cookie),
            &[],
        )
        .await;
    let json = json_body(res).await;
    assert_eq!(json["acceptable"], false);
    assert!(json["score"].as_u64().unwrap() <= 1);
}

// ------------------------------------------------------------ alerts

#[tokio::test]
async fn alert_channels_hide_secrets_and_survive_export() {
    let app = TestApp::new().await;
    let cookie = app.setup_account().await;
    let channel = json!({
        "name": "Hook",
        "config": { "kind": "webhook", "url": "https://hooks.example.org/x", "secret": "s3cret-value" },
    });
    let res = app
        .post("/api/alerts/channels", &channel, Some(&cookie), &[])
        .await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let created = json_body(res).await;
    assert_eq!(created["config"]["secret_set"], true);
    assert!(!created.to_string().contains("s3cret-value"));

    // Credentials in the URL are refused.
    let bad = json!({
        "name": "Bad",
        "config": { "kind": "ntfy", "server": "https://u:p@ntfy.example.org", "topic": "t" },
    });
    let res = app
        .post("/api/alerts/channels", &bad, Some(&cookie), &[])
        .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // Rules are validated and saved.
    let rules = json!({ "min_peers": 0 });
    let req = Request::put("/api/alerts/rules")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-mirian-csrf", "1")
        .header(header::COOKIE, &cookie);
    let res = app
        .send(req.body(Body::from(rules.to_string())).unwrap())
        .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let rules = json!({ "no_block_minutes": 45, "language": "cs" });
    let req = Request::put("/api/alerts/rules")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-mirian-csrf", "1")
        .header(header::COOKIE, &cookie);
    let res = app
        .send(req.body(Body::from(rules.to_string())).unwrap())
        .await;
    assert_eq!(res.status(), StatusCode::OK);

    // The export carries rules and channels but no secret.
    let res = app.get("/api/settings/export", Some(&cookie)).await;
    let export = json_body(res).await;
    assert_eq!(export["settings"]["alerts.rules"]["no_block_minutes"], 45);
    assert_eq!(export["settings"]["alerts.channels"][0]["name"], "Hook");
    assert!(!export.to_string().contains("s3cret-value"));

    // Importing it back keeps the secret of the channel with the same name.
    let res = app
        .post("/api/settings/import", &export, Some(&cookie), &[])
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    let overview = json_body(app.get("/api/alerts", Some(&cookie)).await).await;
    let channels = overview["channels"].as_array().unwrap();
    assert_eq!(channels.len(), 1);
    assert_eq!(channels[0]["config"]["secret_set"], true);
    assert_eq!(overview["rules"]["language"], "cs");
}

// ------------------------------------------------------------ two-factor authentication

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "one story from setup to switching off"
)]
async fn totp_guards_the_login_and_backup_codes_work_once() {
    use mirian::auth::totp;
    let app = TestApp::new().await;
    let cookie = app.setup_account().await;

    let res = app
        .post("/api/auth/totp/setup", &json!({}), Some(&cookie), &[])
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    let setup = json_body(res).await;
    let secret = setup["secret"].as_str().unwrap().to_owned();
    assert!(
        setup["uri"]
            .as_str()
            .unwrap()
            .starts_with("otpauth://totp/Mirian:satoshi?")
    );

    let res = app
        .post(
            "/api/auth/totp/enable",
            &json!({ "code": "000000" }),
            Some(&cookie),
            &[],
        )
        .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let now = db::now();
    let code = totp::code(&secret, now).unwrap();
    let res = app
        .post(
            "/api/auth/totp/enable",
            &json!({ "code": code }),
            Some(&cookie),
            &[],
        )
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    let codes: Vec<String> =
        serde_json::from_value(json_body(res).await["backup_codes"].clone()).unwrap();
    assert_eq!(codes.len(), 10);

    // The password alone no longer signs in.
    let res = app.login("satoshi", PASSWORD).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(session_cookie(&res).is_none());
    let body = json_body(res).await;
    assert_eq!(body["totp_required"], true);
    let challenge = body["challenge"].as_str().unwrap().to_owned();

    // A code that was already used is refused.
    let second = |challenge: &str, code: &str| json!({ "challenge": challenge, "code": code });
    let res = app
        .post(
            "/api/auth/login/totp",
            &second(&challenge, &code),
            None,
            &[],
        )
        .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // A backup code works once.
    let res = app
        .post(
            "/api/auth/login/totp",
            &second(&challenge, &codes[0].to_uppercase()),
            None,
            &[],
        )
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    let session = session_cookie(&res).unwrap();
    let res = app.login("satoshi", PASSWORD).await;
    let challenge = json_body(res).await["challenge"]
        .as_str()
        .unwrap()
        .to_owned();
    let res = app
        .post(
            "/api/auth/login/totp",
            &second(&challenge, &codes[0]),
            None,
            &[],
        )
        .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    // An unknown challenge is refused.
    let res = app
        .post(
            "/api/auth/login/totp",
            &second("nope", &codes[1]),
            None,
            &[],
        )
        .await;
    assert_eq!(res.status(), StatusCode::CONFLICT);

    let status = json_body(app.get("/api/auth/totp", Some(&session)).await).await;
    assert_eq!(status["enabled"], true);
    assert_eq!(status["backup_codes_left"], 9);

    // Turning it off needs a fresh code.
    let next = totp::code(&secret, now + 30).unwrap();
    let res = app
        .post(
            "/api/auth/totp/disable",
            &json!({ "code": next }),
            Some(&session),
            &[],
        )
        .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let res = app.login("satoshi", PASSWORD).await;
    assert!(session_cookie(&res).is_some());
}

#[tokio::test]
async fn a_sign_in_from_a_new_device_is_reported() {
    use std::sync::{Arc, Mutex};
    let received: Arc<Mutex<Vec<Value>>> = Arc::default();
    let store = received.clone();
    let hook = Router::new().route(
        "/",
        axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
            let store = store.clone();
            async move { store.lock().unwrap().push(body) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, hook).await });

    let app = TestApp::new().await;
    let cookie = app.setup_account().await;
    let channel = json!({ "name": "Hook", "config": { "kind": "webhook", "url": url } });
    let res = app
        .post("/api/alerts/channels", &channel, Some(&cookie), &[])
        .await;
    assert_eq!(res.status(), StatusCode::CREATED);

    let login_with = |agent: &'static str| {
        let body = json!({ "username": "satoshi", "password": PASSWORD });
        let req = Request::post("/api/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-mirian-csrf", "1")
            .header(header::USER_AGENT, agent)
            .body(Body::from(body.to_string()))
            .unwrap();
        app.send(req)
    };
    // The same device as the setup: nothing to report.
    assert_eq!(login_with("").await.status(), StatusCode::OK);
    let phone =
        "Mozilla/5.0 (Linux; Android 16) AppleWebKit/537.36 Chrome/140.0 Mobile Safari/537.36";
    assert_eq!(login_with(phone).await.status(), StatusCode::OK);
    assert_eq!(login_with(phone).await.status(), StatusCode::OK);

    for _ in 0..50 {
        if !received.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let messages = received.lock().unwrap().clone();
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert_eq!(messages[0]["event"], "login");
    assert_eq!(messages[0]["rule"], "new_login");
    let text = messages[0]["message"].as_str().unwrap();
    assert!(
        text.contains("192.0.2.7") && text.contains("Chrome on Android"),
        "{text}"
    );
    let overview = json_body(app.get("/api/alerts", Some(&cookie)).await).await;
    assert_eq!(overview["events"][0]["rule"], "new_login");
}

/// An installer that contacts no one.
fn offline_installer() -> mirian::install::Installer {
    let sources = mirian::install::download::Sources {
        bitcoin: "http://127.0.0.1:9".into(),
        rust: "http://127.0.0.1:9".into(),
        chain_size: None,
        crates: None,
        mirian: None,
    };
    mirian::install::Installer::new(sources, std::env::temp_dir().join("mirian-test-downloads"))
}

// ------------------------------------------------------------ remote access

#[tokio::test]
async fn the_public_proxy_needs_two_factor_and_turns_off_with_one_call() {
    use mirian::auth::totp;
    let app = TestApp::new().await;
    let cookie = app.setup_account().await;
    let put_proxy = |body: Value| {
        Request::put("/api/remote/proxy")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-mirian-csrf", "1")
            .header(header::COOKIE, &cookie)
            .body(Body::from(body.to_string()))
            .unwrap()
    };

    // Nothing is on, and without the helper Tailscale and Tor are unavailable.
    let res = app.get("/api/remote", Some(&cookie)).await;
    assert_eq!(res.status(), StatusCode::OK);
    let view = json_body(res).await;
    assert_eq!(view["helper"], false);
    assert_eq!(view["active"], json!([]));
    assert_eq!(view["proxy"]["enabled"], false);
    let res = app
        .post(
            "/api/remote/tor",
            &json!({ "panel": true, "electrs": false }),
            Some(&cookie),
            &[],
        )
        .await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(res).await["error"]["code"], "helper_unavailable");

    // A bad domain, then no two-factor authentication yet.
    let res = app
        .send(put_proxy(
            json!({ "enabled": false, "domain": "node example" }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let res = app
        .send(put_proxy(
            json!({ "enabled": true, "domain": "Node.Example.org." }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(res).await["error"]["code"], "totp_required");

    let res = app
        .post("/api/auth/totp/setup", &json!({}), Some(&cookie), &[])
        .await;
    let secret = json_body(res).await["secret"].as_str().unwrap().to_owned();
    let code = totp::code(&secret, db::now()).unwrap();
    let res = app
        .post(
            "/api/auth/totp/enable",
            &json!({ "code": code }),
            Some(&cookie),
            &[],
        )
        .await;
    assert_eq!(res.status(), StatusCode::OK);

    let res = app
        .send(put_proxy(
            json!({ "enabled": true, "domain": "Node.Example.org." }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    let view = json_body(res).await;
    assert_eq!(view["proxy"]["domain"], "node.example.org");
    assert_eq!(view["active"], json!(["proxy"]));
    let caddyfile = view["proxy"]["caddyfile"].as_str().unwrap();
    assert!(caddyfile.starts_with("node.example.org {"), "{caddyfile}");

    // The header knows; anonymous visitors don't.
    let state = json_body(app.get("/api/auth/state", Some(&cookie)).await).await;
    assert_eq!(state["remote_access"], json!(["proxy"]));
    let state = json_body(app.get("/api/auth/state", None).await).await;
    assert_eq!(state["remote_access"], json!([]));

    // Public: the second wrong password already blocks.
    assert_eq!(
        app.login("satoshi", "wrong").await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.login("satoshi", "wrong").await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.login("satoshi", "wrong").await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );

    // One call turns everything off.
    let res = app
        .post("/api/remote/off", &json!({}), Some(&cookie), &[])
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    let view = json_body(res).await;
    assert_eq!(view["active"], json!([]));
    assert_eq!(view["proxy"]["enabled"], false);
    assert_eq!(view["proxy"]["domain"], "node.example.org");

    let res = app.get("/api/audit?limit=20", Some(&cookie)).await;
    let audit = json_body(res).await.to_string();
    assert!(audit.contains("remote.enabled") && audit.contains("remote.disabled"));
}

#[tokio::test]
async fn alerts_follow_the_language_the_account_was_created_in() {
    let app = TestApp::new().await;
    let res = app
        .post("/api/setup/verify", &json!({ "code": CODE }), None, &[])
        .await;
    let token = json_body(res).await["setup_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let res = app
        .post(
            "/api/setup/complete",
            &json!({ "username": "satoshi", "password": PASSWORD, "locale": "cs" }),
            None,
            &[("x-mirian-setup-token", &token)],
        )
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    let cookie = session_cookie(&res).unwrap();
    let overview = json_body(app.get("/api/alerts", Some(&cookie)).await).await;
    assert_eq!(overview["rules"]["language"], "cs");
}
