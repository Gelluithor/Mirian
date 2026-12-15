//! The installation wizard end to end: a local release server, the real
//! helper (as the current user, files in a temporary directory) and the
//! panel API. Releases are signed with keys generated for the test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use http_body_util::BodyExt;
use mirian::auth::session;
use mirian::auth::setup::SetupState;
use mirian::monitor::Monitor;
use mirian::{AppState, db, router};
use mirian_helper::config::{Accounts, Commands, HelperConfig, InstallConfig};
use mirian_helper::server::{Server, bind};
use mirian_helper::testing::{TestSigner, bitcoin_release, rust_release, write_keyring};
use serde_json::{Value, json};
use tower::ServiceExt;

/// Serves files below a directory, with a listing for `/bin/`.
async fn serve(State(root): State<PathBuf>, uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path == "bin/" {
        let names: Vec<String> = std::fs::read_dir(root.join("bin"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        let listing = names
            .iter()
            .map(|name| ["<a href=\"", name, "/\">", name, "/</a>"].concat())
            .collect::<Vec<_>>()
            .join("\n");
        return listing.into_response();
    }
    match std::fs::read(root.join(path)) {
        Ok(bytes) => bytes.into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn start_dist(root: PathBuf) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().fallback(serve).with_state(root);
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{addr}")
}

struct Setup {
    _dir: tempfile::TempDir,
    root: PathBuf,
    app: Router,
    cookie: String,
}

impl Setup {
    /// Everything below one temporary directory; `trusted` are the keys the
    /// helper accepts and `min_signatures` its threshold.
    async fn new(trusted: &[&TestSigner], min_signatures: u8) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let keys = root.join("keys.asc");
        write_keyring(&keys, trusted);
        let systemctl = root.join("systemctl");
        std::fs::write(
            &systemctl,
            format!(
                "#!/bin/sh\necho \"$@\" >> {}/systemctl.log\n",
                root.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&systemctl, std::fs::Permissions::from_mode(0o755)).unwrap();

        let socket = root.join("helper.sock");
        let config = HelperConfig {
            panel_user: "mirian".into(),
            socket: socket.clone(),
            bitcoin_conf: Some(root.join("etc/bitcoin/bitcoin.conf")),
            electrs_conf: Some(root.join("etc/electrs/config.toml")),
            install: InstallConfig {
                downloads: root.join("panel/downloads"),
                work_dir: root.join("helper"),
                prefix: root.join("opt"),
                unit_dir: root.join("units"),
                runtime_dir: PathBuf::from("/run"),
                min_signatures,
                accounts: Accounts::Current,
                bitcoin_keys: Some(keys.clone()),
                rust_keys: Some(keys),
                mirian_keys: None,
                polkit_dir: root.join("polkit"),
                mirian_bin_dir: Some(root.join("bin")),
                commands: Commands {
                    systemctl,
                    ..Commands::default()
                },
            },
            remote: mirian_helper::config::RemoteConfig::default(),
            proc_dir: root.join("proc"),
            passwd: root.join("passwd"),
        };
        let uid = std::fs::metadata(&root).unwrap().uid();
        let listener = bind(&socket, None).unwrap();
        tokio::spawn(Server::new(config, vec![uid]).run(listener));

        let dist = start_dist(root.join("dist")).await;
        let pool = db::open_in_memory().await.unwrap();
        let user_id: i64 = sqlx::query_scalar(
            "INSERT INTO users (username, password_hash, created_at, password_changed_at) \
             VALUES ('satoshi', 'x', 0, 0) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = session::create(&pool, user_id, None, None).await.unwrap();
        let tools = mirian::control::Tools {
            helper_socket: socket,
            systemctl: root.join("systemctl"),
            ..mirian::control::Tools::default()
        };
        let sources = mirian::install::download::Sources {
            bitcoin: dist.clone(),
            rust: dist.clone(),
            chain_size: None,
            crates: Some(dist),
            mirian: None,
        };
        let installer = mirian::install::Installer::new(sources, root.join("panel/downloads"));
        let monitor = Monitor::spawn(pool.clone(), root.clone(), tools.clone());
        let state = AppState::new(pool, SetupState::done(), None, monitor, tools, installer);
        Self {
            _dir: dir,
            root,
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

    /// Waits until the job is no longer running and returns its view.
    async fn finished_job(&self) -> Value {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let (status, job) = self.request("GET", "/api/install/job", None).await;
            assert_eq!(status, StatusCode::OK);
            if job["state"] != "running" {
                return job;
            }
            assert!(
                Instant::now() < deadline,
                "the installation did not finish: {job:#}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }
}

fn step<'a>(job: &'a Value, id: &str) -> &'a Value {
    job["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id)
        .unwrap_or_else(|| panic!("no step {id} in {job:#}"))
}

/// A stand-in for cargo that "builds" electrs into `--root`.
const FAKE_CARGO: &[u8] = b"#!/bin/sh\n\
    while [ $# -gt 0 ]; do [ \"$1\" = --root ] && out=$2; shift; done\n\
    echo '   Compiling electrs v0.12.1' >&2\n\
    mkdir -p \"$out/bin\" && printf '#!/bin/sh\\n' > \"$out/bin/electrs\"\n";

#[tokio::test]
async fn installs_a_node_with_electrs() {
    let (alice, bob, rust) = (
        TestSigner::new("alice"),
        TestSigner::new("bob"),
        TestSigner::new("rust"),
    );
    let setup = Setup::new(&[&alice, &bob, &rust], 2).await;
    let dist = setup.path("dist");
    // An older release, and the newest one only as a release candidate.
    bitcoin_release(&dist.join("bin"), "31.3", b"old", &[&alice, &bob]);
    bitcoin_release(
        &dist.join("bin"),
        "32.1",
        b"#!/bin/sh\necho bitcoind\n",
        &[&alice, &bob],
    );
    std::fs::create_dir_all(dist.join("bin/bitcoin-core-32.2/test.rc1")).unwrap();
    // static.rust-lang.org serves the archives flat below /dist/.
    rust_release(&dist, "1.99.1", FAKE_CARGO, &rust);
    std::fs::rename(dist.join("rust-1.99.1"), dist.join("dist")).unwrap();

    let (status, release) = setup.request("GET", "/api/install/release", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(release["version"], "32.1");

    let base = setup.path("node");
    let plan = json!({
        "network": "regtest",
        "base_dir": base,
        "electrs": true,
        "min_signatures": 2,
    });
    let (status, started) = setup
        .request("POST", "/api/install/job", Some(plan.clone()))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let (status, _) = setup.request("POST", "/api/install/job", Some(plan)).await;
    assert!(
        status == StatusCode::CONFLICT || status == StatusCode::ACCEPTED,
        "a second start is refused while one runs (or it already finished)"
    );

    let job = setup.finished_job().await;
    assert_eq!(job["state"], "done", "{job:#}");
    assert_eq!(job["bitcoin_version"], "32.1");
    assert_eq!(job["signers"].as_array().unwrap().len(), 2);
    for id in [
        "download_bitcoin",
        "install_bitcoin",
        "prepare",
        "configure",
        "start_bitcoin",
        "build_electrs",
    ] {
        assert_eq!(step(&job, id)["state"], "done", "{id}");
    }
    // Downloads know their size (from HEAD), so the progress bar is not empty.
    let download = step(&job, "download_bitcoin");
    assert!(download["total"].as_u64().unwrap() > 0, "{download}");
    assert_eq!(download["done"], download["total"]);

    // Binaries, configuration and units are in place.
    let bitcoind = std::fs::read(setup.path("opt/bitcoin/bin/bitcoind")).unwrap();
    assert_eq!(bitcoind, b"#!/bin/sh\necho bitcoind\n");
    assert!(setup.path("opt/electrs/bin/electrs").is_file());
    let conf = std::fs::read_to_string(setup.path("etc/bitcoin/bitcoin.conf")).unwrap();
    assert!(
        conf.contains("chain=regtest\n") && conf.contains("rest=1\n"),
        "{conf}"
    );
    let electrs = std::fs::read_to_string(setup.path("etc/electrs/config.toml")).unwrap();
    assert!(electrs.contains(&format!("db_dir = \"{}\"", base.join("electrs").display())));
    let unit = std::fs::read_to_string(setup.path("units/bitcoind.service")).unwrap();
    assert!(unit.contains(&format!("-datadir={}", base.join("bitcoin").display())));
    let systemctl = std::fs::read_to_string(setup.path("systemctl.log")).unwrap();
    assert_eq!(
        systemctl,
        "daemon-reload\nenable --now bitcoind.service\nenable --now bitcoind.service electrs.service\n"
    );

    // The panel now watches the new node.
    let (status, connection) = setup.request("GET", "/api/node/connection", None).await;
    assert_eq!(status, StatusCode::OK, "{connection}");
    let text = connection.to_string();
    assert!(
        text.contains("regtest") && text.contains("/run/bitcoind/bitcoind.cookie"),
        "{text}"
    );
    assert!(text.contains("127.0.0.1:60401"), "{text}");
}

#[tokio::test]
async fn refuses_a_release_without_enough_signatures() {
    let (alice, bob, mallory) = (
        TestSigner::new("alice"),
        TestSigner::new("bob"),
        TestSigner::new("mallory"),
    );
    let setup = Setup::new(&[&alice, &bob], 2).await;
    bitcoin_release(
        &setup.path("dist/bin"),
        "32.1",
        b"evil",
        &[&alice, &mallory],
    );

    let plan = json!({
        "network": "signet",
        "base_dir": setup.path("node"),
        "electrs": false,
        "min_signatures": 1,
    });
    let (status, _) = setup.request("POST", "/api/install/job", Some(plan)).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let job = setup.finished_job().await;
    assert_eq!(job["state"], "failed");
    assert_eq!(job["error"]["step"], "install_bitcoin");
    assert_eq!(job["error"]["code"], "not_enough_signatures");
    assert_eq!(step(&job, "prepare")["state"], "pending");
    assert_eq!(step(&job, "build_electrs")["state"], "skipped");
    assert!(!setup.path("opt/bitcoin").exists());
    assert!(!setup.path("units/bitcoind.service").exists());
}

#[tokio::test]
async fn rejects_inconsistent_plans() {
    let setup = Setup::new(&[&TestSigner::new("a")], 1).await;
    let plan = json!({
        "network": "main",
        "base_dir": setup.path("node"),
        "electrs": true,
        "prune_gb": 10,
    });
    let (status, body) = setup.request("POST", "/api/install/job", Some(plan)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], "invalid_plan");
}

#[tokio::test]
async fn updates_bitcoin_core_and_rolls_back() {
    let (alice, bob) = (TestSigner::new("alice"), TestSigner::new("bob"));
    let setup = Setup::new(&[&alice, &bob], 2).await;
    let dist = setup.path("dist");
    bitcoin_release(&dist.join("bin"), "32.1", b"v32.1", &[&alice, &bob]);
    let plan = json!({ "network": "regtest", "base_dir": setup.path("node"), "min_signatures": 2 });
    let (status, _) = setup.request("POST", "/api/install/job", Some(plan)).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let job = setup.finished_job().await;
    assert_eq!(job["state"], "done", "{job:#}");

    // A new release appears (and crates.io knows an electrs release).
    bitcoin_release(&dist.join("bin"), "32.2", b"v32.2", &[&alice, &bob]);
    std::fs::create_dir_all(dist.join("api/v1/crates")).unwrap();
    std::fs::write(
        dist.join("api/v1/crates/electrs"),
        r#"{"crate":{"max_stable_version":"0.13.0"}}"#,
    )
    .unwrap();
    let (status, updates) = setup
        .request("GET", "/api/updates?refresh=true", None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updates["bitcoin"]["latest"], "32.2", "{updates:#}");
    assert_eq!(updates["bitcoin"]["managed"]["current"], "32.1");
    assert_eq!(updates["bitcoin"]["update_available"], true);
    assert_eq!(updates["electrs"]["latest"], "0.13.0");
    // electrs was not installed by the wizard, so it cannot be updated here.
    assert_eq!(updates["electrs"]["managed"], Value::Null);
    let (status, refused) = setup
        .request("POST", "/api/updates/electrs", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused["error"]["code"], "not_managed");

    // Update: verified like an installation, then bitcoind restarts.
    let (status, started) = setup
        .request(
            "POST",
            "/api/updates/bitcoin",
            Some(json!({ "min_signatures": 2 })),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let job = setup.finished_job().await;
    assert_eq!(job["kind"], "update");
    assert_eq!(job["state"], "done", "{job:#}");
    assert_eq!(job["update"]["from"], "32.1");
    assert_eq!(job["update"]["to"], "32.2");
    assert_eq!(job["signers"].as_array().unwrap().len(), 2);
    let link = || std::fs::read_link(setup.path("opt/bitcoin")).unwrap();
    assert_eq!(link(), PathBuf::from("bitcoin-32.2"));
    assert_eq!(
        std::fs::read(setup.path("opt/bitcoin/bin/bitcoind")).unwrap(),
        b"v32.2"
    );
    let systemctl = std::fs::read_to_string(setup.path("systemctl.log")).unwrap();
    assert!(
        systemctl.contains("restart bitcoind.service"),
        "{systemctl}"
    );
    let (_, updates) = setup.request("GET", "/api/updates", None).await;
    assert_eq!(updates["bitcoin"]["update_available"], false);
    assert_eq!(
        updates["bitcoin"]["managed"]["versions"],
        json!(["32.1", "32.2"])
    );

    // Roll back to the previous version.
    let (status, _) = setup
        .request(
            "POST",
            "/api/updates/bitcoin/rollback",
            Some(json!({ "version": "32.1" })),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(link(), PathBuf::from("bitcoin-32.1"));
    let (status, missing) = setup
        .request(
            "POST",
            "/api/updates/bitcoin/rollback",
            Some(json!({ "version": "30.0" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(missing["error"]["code"], "not_installed");
}
