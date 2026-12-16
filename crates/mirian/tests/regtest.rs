//! Integration tests against a real Bitcoin Core and electrs in regtest.
//!
//! Binaries are taken from `MIRIAN_BITCOIND` / `MIRIAN_ELECTRS`, then from
//! `target/tools/bin` and `PATH`. Without them the tests are skipped, unless
//! `MIRIAN_REQUIRE_REGTEST=1` (set in CI) turns that into a failure.
//! Only regtest is ever started; nothing here touches mainnet.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::similar_names,
    reason = "tests fail loudly and read top to bottom"
)]

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use mirian::auth::session;
use mirian::auth::setup::SetupState;
use mirian::monitor::Monitor;
use mirian::node::detect::{self, Environment};
use mirian::node::rpc::RpcClient;
use mirian::{AppState, db, router};
use serde_json::{Value, json};
use tower::ServiceExt;

/// Kills the child process when dropped.
struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A free port for a daemon to bind later. The tests run side by side, and the
/// system can hand a just-freed port out again: a port given to one test is
/// never given to another.
fn free_port() -> u16 {
    static GIVEN: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());
    let mut given = GIVEN.lock().unwrap();
    loop {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        if !given.contains(&port) {
            given.push(port);
            return port;
        }
    }
}

fn find_binary(env: &str, name: &str) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(env) {
        return Some(PathBuf::from(path));
    }
    let tools = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/tools/bin")
        .join(name);
    if tools.is_file() {
        return Some(tools);
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(name))
            .find(|p| p.is_file())
    })
}

fn binaries() -> Option<(PathBuf, PathBuf)> {
    let found =
        find_binary("MIRIAN_BITCOIND", "bitcoind").zip(find_binary("MIRIAN_ELECTRS", "electrs"));
    if found.is_none() {
        assert!(
            std::env::var("MIRIAN_REQUIRE_REGTEST").as_deref() != Ok("1"),
            "bitcoind or electrs not found, but MIRIAN_REQUIRE_REGTEST=1"
        );
        eprintln!("skipping: bitcoind or electrs not found (see tests/regtest.rs)");
    }
    found
}

/// A regtest Bitcoin Core with electrs.
struct Node {
    dir: tempfile::TempDir,
    rpc_port: u16,
    electrum: SocketAddr,
    monitoring: SocketAddr,
    rpc: RpcClient,
    _bitcoind: Daemon,
    _electrs: Daemon,
}

impl Node {
    async fn start(bitcoind: &Path, electrs: &Path) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let datadir = dir.path().join("bitcoin");
        std::fs::create_dir_all(&datadir).unwrap();
        let rpc_port = free_port();
        std::fs::write(
            datadir.join("bitcoin.conf"),
            format!(
                "regtest=1\nserver=1\nrest=1\nlisten=0\nfallbackfee=0.0002\n\
                 [regtest]\nrpcport={rpc_port}\nrpcbind=127.0.0.1\n"
            ),
        )
        .unwrap();
        let bitcoind = Daemon(
            Command::new(bitcoind)
                .arg(format!("-datadir={}", datadir.display()))
                .arg("-printtoconsole=0")
                .stdout(Stdio::null())
                .spawn()
                .expect("start bitcoind"),
        );
        let rpc = RpcClient::new(
            SocketAddr::from(([127, 0, 0, 1], rpc_port)),
            datadir.join("regtest/.cookie"),
        )
        .unwrap();
        wait_for("bitcoind RPC", || async {
            rpc.blockchain_info().await.is_ok()
        })
        .await;
        mine(&rpc, 101).await;

        let electrum = SocketAddr::from(([127, 0, 0, 1], free_port()));
        let monitoring = SocketAddr::from(([127, 0, 0, 1], free_port()));
        // Kept so a test that times out can show why electrs did not come up.
        let electrs_log = dir.path().join("electrs.log");
        let electrs = Daemon(
            Command::new(electrs)
                .args(["--skip-default-conf-files", "--network", "regtest"])
                .arg("--daemon-dir")
                .arg(&datadir)
                .arg("--db-dir")
                .arg(dir.path().join("electrs"))
                .args(["--daemon-rpc-addr", &format!("127.0.0.1:{rpc_port}")])
                .args(["--electrum-rpc-addr", &electrum.to_string()])
                .args(["--monitoring-addr", &monitoring.to_string()])
                .args(["--wait-duration-secs", "1", "--jsonrpc-timeout-secs", "5"])
                .stdout(Stdio::null())
                .stderr(std::fs::File::create(&electrs_log).unwrap())
                .spawn()
                .expect("start electrs"),
        );
        let ready = wait_until(|| async {
            mirian::node::electrum::query(electrum)
                .await
                .is_ok_and(|s| s.height == 101)
        })
        .await;
        if !ready {
            let log = std::fs::read_to_string(&electrs_log).unwrap_or_default();
            let tail: Vec<&str> = log.lines().rev().take(40).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            panic!(
                "timed out waiting for electrs; its log ends with:\n{}",
                tail.join("\n")
            );
        }
        Self {
            dir,
            rpc_port,
            electrum,
            monitoring,
            rpc,
            _bitcoind: bitcoind,
            _electrs: electrs,
        }
    }

    fn datadir(&self) -> PathBuf {
        self.dir.path().join("bitcoin")
    }
}

async fn mine(rpc: &RpcClient, blocks: u32) {
    // Anyone-can-spend output script; no wallet needed.
    let _: Vec<String> = rpc
        .call("generatetodescriptor", json!([blocks, "raw(51)"]))
        .await
        .unwrap();
}

async fn wait_for<F, Fut>(what: &str, check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    assert!(wait_until(check).await, "timed out waiting for {what}");
}

/// Polls `check` for up to 60 seconds; whether it ever held.
async fn wait_until<F, Fut>(mut check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if check().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    false
}

/// The panel with a signed-in user.
struct Panel {
    app: Router,
    cookie: String,
}

impl Panel {
    async fn start() -> Self {
        Self::with_tools(mirian::control::Tools::default()).await
    }

    async fn with_tools(tools: mirian::control::Tools) -> Self {
        let pool = db::open_in_memory().await.unwrap();
        let hash = mirian::auth::password::hash("velvet-quarry-otter-lantern".into())
            .await
            .unwrap();
        let user_id: i64 = sqlx::query_scalar(
            "INSERT INTO users (username, password_hash, created_at, password_changed_at) \
             VALUES ('satoshi', ?, 0, 0) RETURNING id",
        )
        .bind(hash)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = session::create(&pool, user_id, None, None).await.unwrap();
        let monitor = Monitor::spawn(
            pool.clone(),
            std::env::temp_dir(),
            mirian::control::Tools::default(),
        );
        let sources = mirian::install::download::Sources {
            bitcoin: "http://127.0.0.1:9".into(),
            rust: "http://127.0.0.1:9".into(),
            chain_size: None,
            crates: None,
            mirian: None,
        };
        let installer =
            mirian::install::Installer::new(sources, std::env::temp_dir().join("mirian-dl"));
        let state = AppState::new(pool, SetupState::done(), None, monitor, tools, installer);
        Self {
            app: router(state),
            cookie: format!("{}={token}", session::COOKIE_NAME),
        }
    }

    async fn request(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::COOKIE, &self.cookie)
            .header("x-mirian-csrf", "1");
        let body = match body {
            Some(json) => {
                req = req.header(header::CONTENT_TYPE, "application/json");
                Body::from(json.to_string())
            }
            None => Body::empty(),
        };
        let response = self
            .app
            .clone()
            .oneshot(req.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn overview_until(&self, what: &str, check: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let (status, body) = self.request("GET", "/api/overview", None).await;
            assert_eq!(status, StatusCode::OK);
            if check(&body) {
                return body;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {body:#}"
            );
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overview_follows_a_regtest_node() {
    let Some((bitcoind, electrs)) = binaries() else {
        return;
    };
    let node = Node::start(&bitcoind, &electrs).await;
    let panel = Panel::start().await;

    // Not connected yet.
    let (_, overview) = panel.request("GET", "/api/overview", None).await;
    assert_eq!(overview["configured"], false);
    let (status, _) = panel.request("GET", "/api/bitcoin/peers", None).await;
    assert_eq!(status, StatusCode::CONFLICT);

    // A wrong network is refused.
    let mut connection = json!({
        "network": "signet",
        "bitcoin_datadir": node.datadir(),
        "rpc_port": node.rpc_port,
        "electrs_addr": node.electrum,
        "electrs_monitoring_addr": node.monitoring,
    });
    let (status, body) = panel
        .request("PUT", "/api/node/connection", Some(connection.clone()))
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");

    // Test, then save the right one.
    connection["network"] = json!("regtest");
    let (status, test) = panel
        .request("POST", "/api/node/test", Some(connection.clone()))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(test["bitcoin"]["ok"], true, "{test}");
    assert_eq!(test["bitcoin"]["height"], 101);
    assert!(
        test["bitcoin"]["version"]
            .as_str()
            .is_some_and(|v| !v.is_empty())
    );
    assert_eq!(test["electrs"]["ok"], true, "{test}");
    assert_eq!(test["electrs"]["version"], "electrs/0.12.1");

    let (status, _) = panel
        .request("PUT", "/api/node/connection", Some(connection))
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, saved) = panel.request("GET", "/api/node/connection", None).await;
    assert_eq!(saved["connection"]["network"], "regtest");

    let overview = panel
        .overview_until("first snapshot", |o| {
            o["bitcoin"]["state"] == "ok" && o["electrs"]["state"] == "ok"
        })
        .await;
    let bitcoin = &overview["bitcoin"];
    assert_eq!(overview["configured"], true);
    assert_eq!(overview["network"], "regtest");
    assert_eq!(bitcoin["chain"], "regtest");
    assert_eq!(bitcoin["blocks"], 101);
    assert_eq!(bitcoin["headers"], 101);
    assert_eq!(bitcoin["peers"]["total"], 0);
    assert_eq!(bitcoin["mempool"]["transactions"], 0);
    assert!(
        bitcoin["last_block_time"]
            .as_i64()
            .is_some_and(|t| t > 1_600_000_000)
    );
    assert_eq!(bitcoin["config_warnings"], json!([]), "{bitcoin}");
    assert_eq!(overview["electrs"]["height"], 101);
    assert_eq!(overview["electrs"]["lag"], 0);
    assert!(
        overview["electrs"]["metrics"]["mempool_txs"].is_number(),
        "{overview:#}"
    );
    assert!(
        overview["system"]["memory_total"]
            .as_u64()
            .is_some_and(|m| m > 0)
    );

    // New blocks show up in Bitcoin Core and, shortly after, in electrs.
    mine(&node.rpc, 5).await;
    panel
        .overview_until("106 blocks", |o| {
            o["bitcoin"]["blocks"] == 106 && o["electrs"]["height"] == 106
        })
        .await;

    // History was recorded on the first poll.
    let (status, history) = panel
        .request("GET", "/api/history?range=24h&series=blocks,cpu", None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(history["resolution"], 60);
    assert!(
        history["series"]["blocks"][0]
            .as_f64()
            .is_some_and(|b| b >= 101.0),
        "{history}"
    );
    let (status, _) = panel
        .request("GET", "/api/history?range=24h&series=passwords", None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, peers) = panel.request("GET", "/api/bitcoin/peers", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(peers, json!([]));

    // The live stream starts with a snapshot.
    let request = Request::get("/api/live")
        .header(header::COOKIE, &panel.cookie)
        .body(Body::empty())
        .unwrap();
    let response = panel.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    let mut body = response.into_body();
    let frame = tokio::time::timeout(Duration::from_secs(10), body.frame())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(frame.data_ref().unwrap()).into_owned();
    assert!(text.starts_with("event: snapshot\ndata: {"), "{text}");
    assert!(text.contains("\"chain\":\"regtest\""));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detection_finds_the_regtest_node() {
    let Some((bitcoind, electrs)) = binaries() else {
        return;
    };
    let node = Node::start(&bitcoind, &electrs).await;
    let electrs_conf = node.dir.path().join("electrs.toml");
    std::fs::write(
        &electrs_conf,
        format!(
            "network = \"regtest\"\nelectrum_rpc_addr = \"{}\"\nmonitoring_addr = \"{}\"\n",
            node.electrum, node.monitoring
        ),
    )
    .unwrap();
    let env = Environment {
        commands: Vec::new(),
        bitcoin_confs: vec![node.datadir().join("bitcoin.conf")],
        bitcoin_datadirs: Vec::new(),
        electrs_confs: vec![electrs_conf],
    };
    let found = detect::detect(&env).await;
    assert_eq!(found.bitcoin.len(), 1, "{found:#?}");
    let candidate = &found.bitcoin[0];
    assert!(candidate.rpc_ok, "{candidate:#?}");
    assert_eq!(candidate.rpc_port, node.rpc_port);
    assert_eq!(candidate.rest, Some(true));
    assert!(candidate.cookie_readable);
    let e = found
        .electrs
        .iter()
        .find(|e| e.electrum_addr == node.electrum)
        .expect("electrs candidate");
    assert!(e.reachable);
    assert_eq!(e.height, Some(101));
    assert_eq!(e.version.as_deref(), Some("electrs/0.12.1"));
}

/// A stand-in for `systemctl` that records its arguments and reports a running service.
fn fake_systemctl(dir: &Path) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let log = dir.join("systemctl.log");
    let script = dir.join("systemctl");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\nif [ \"$1\" = show ]; then\n\
             printf 'LoadState=loaded\\nActiveState=active\\nSubState=running\\n\
             ActiveEnterTimestamp=@1797290000\\nMainPID=42\\nUnitFileState=enabled\\n'\nfi\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    (script, log)
}

/// Reads server-sent events until one named `name` arrives and returns its data.
async fn next_event(body: &mut Body, name: &str) -> Value {
    let mut text = String::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let frame = tokio::time::timeout_at(deadline.into(), body.frame())
            .await
            .unwrap_or_else(|_| panic!("no {name} event in: {text}"))
            .unwrap()
            .unwrap();
        if let Ok(data) = frame.into_data() {
            text.push_str(&String::from_utf8_lossy(&data));
        }
        let marker = format!("event: {name}\ndata: ");
        if let Some(start) = text.find(&marker) {
            let rest = &text[start + marker.len()..];
            if let Some(end) = rest.find('\n') {
                return serde_json::from_str(&rest[..end]).unwrap();
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn control_operates_a_regtest_node() {
    let Some((bitcoind, electrs)) = binaries() else {
        return;
    };
    let node = Node::start(&bitcoind, &electrs).await;
    let tools_dir = tempfile::tempdir().unwrap();
    let (systemctl, systemctl_log) = fake_systemctl(tools_dir.path());
    let panel = Panel::with_tools(mirian::control::Tools {
        systemctl,
        journalctl: tools_dir.path().join("no-journalctl"),
        helper_socket: tools_dir.path().join("no-helper.sock"),
    })
    .await;
    let connection = json!({
        "network": "regtest",
        "bitcoin_datadir": node.datadir(),
        "rpc_port": node.rpc_port,
        "electrs_addr": node.electrum,
    });
    let (status, _) = panel
        .request("PUT", "/api/node/connection", Some(connection))
        .await;
    assert_eq!(status, StatusCode::OK);

    // Services.
    let (status, services) = panel.request("GET", "/api/services", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(services[0]["unit"], "bitcoind.service");
    assert_eq!(services[0]["state"], "active");
    assert_eq!(services[0]["main_pid"], 42);
    let (status, _) = panel
        .request("POST", "/api/services/electrs/restart", None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = panel.request("POST", "/api/services/sshd/stop", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let calls = std::fs::read_to_string(&systemctl_log).unwrap();
    assert!(
        calls.contains("--no-ask-password restart electrs.service"),
        "{calls}"
    );
    assert!(!calls.contains("sshd"));

    // Configuration editor.
    let conf_path = node.datadir().join("bitcoin.conf");
    let (status, view) = panel.request("GET", "/api/config/bitcoin", None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["writer"], "direct");
    assert_eq!(view["path"], conf_path.display().to_string());
    assert_eq!(view["problems"], json!([]), "{view}");
    let original = view["content"].as_str().unwrap().to_owned();
    let hash = view["hash"].as_str().unwrap().to_owned();

    let bad = format!("{original}rpcpassword=hunter2\n");
    let (_, check) = panel
        .request(
            "POST",
            "/api/config/bitcoin/check",
            Some(json!({ "content": bad })),
        )
        .await;
    assert_eq!(check["problems"][0]["code"], "rpcpassword");
    assert_eq!(
        check["diff"][0].as_array().unwrap().last().unwrap()["kind"],
        "insert"
    );
    let (status, refused) = panel
        .request(
            "PUT",
            "/api/config/bitcoin",
            Some(json!({ "content": bad, "base_hash": hash })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused["error"]["code"], "config_invalid");

    let edited = format!("{original}# edited from the panel\n");
    let (status, saved) = panel
        .request(
            "PUT",
            "/api/config/bitcoin",
            Some(json!({ "content": edited, "base_hash": hash, "restart": true })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["restarted"], true);
    assert_eq!(std::fs::read_to_string(&conf_path).unwrap(), edited);
    let calls = std::fs::read_to_string(&systemctl_log).unwrap();
    assert!(calls.contains("--no-ask-password restart bitcoind.service"));

    let (status, stale) = panel
        .request(
            "PUT",
            "/api/config/bitcoin",
            Some(json!({ "content": original, "base_hash": hash })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{stale}");
    let (_, versions) = panel
        .request("GET", "/api/config/bitcoin/versions", None)
        .await;
    assert_eq!(versions.as_array().unwrap().len(), 1);
    let id = versions[0]["id"].as_i64().unwrap();
    let (_, old) = panel
        .request("GET", &format!("/api/config/bitcoin/versions/{id}"), None)
        .await;
    assert_eq!(old["content"], original);

    // Bans.
    let (status, _) = panel
        .request(
            "POST",
            "/api/bitcoin/bans",
            Some(json!({ "address": "203.0.113.5:8333", "hours": 1 })),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, bans) = panel.request("GET", "/api/bitcoin/bans", None).await;
    assert_eq!(bans[0]["address"], "203.0.113.5/32", "{bans}");
    let (status, _) = panel
        .request(
            "POST",
            "/api/bitcoin/bans/remove",
            Some(json!({ "address": "203.0.113.5/32" })),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, bans) = panel.request("GET", "/api/bitcoin/bans", None).await;
    assert_eq!(bans, json!([]));
    let (status, _) = panel
        .request("POST", "/api/bitcoin/peers/9999/disconnect", None)
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);

    // Logs come from debug.log.
    let response = panel
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/logs/bitcoind?lines=20")
                .header(header::COOKIE, &panel.cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body();
    let info = next_event(&mut body, "info").await;
    assert_eq!(info["source"], "file");
    let lines = next_event(&mut body, "lines").await;
    let lines = lines.as_array().unwrap();
    assert!(!lines.is_empty() && lines.len() <= 20);
    assert!(lines.iter().all(|l| l["level"].is_string()));

    // Export and import.
    let (status, export) = panel.request("GET", "/api/settings/export", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(export["format"], "mirian-settings");
    assert_eq!(export["settings"]["node.connection"]["network"], "regtest");
    let (status, imported) = panel
        .request("POST", "/api/settings/import", Some(export))
        .await;
    assert_eq!(status, StatusCode::OK, "{imported}");
    let (status, _) = panel
        .request(
            "POST",
            "/api/settings/import",
            Some(json!({ "format": "mirian-settings", "version": 1, "settings": { "users": [] } })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
