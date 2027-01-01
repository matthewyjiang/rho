//! The production daemon socket (named pipe on Windows) and guest loopback listener.
use super::sessions::{settled_job, Sandbox, REPLY, UNLOAD_SOON};
use flate2::{write::GzEncoder, Compression};
use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{GuestCreate, GuestInstall, GuestRevoke, GuestStatus},
    DaemonFeature, ErrorCode, GuestAccess, GuestCreateParams, GuestInstallParams,
    GuestRevokeParams,
};
use serde_json::{json, Value};
use std::{fs, io::Write, net::TcpListener, path::Path};

const ORIGIN: &str = "https://guest.example";

fn install(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    let mut files = vec![
        "index.html".to_string(),
        "rho-ui.js".into(),
        "rho-ui_bg.wasm".into(),
    ];
    for family in ["NotoSans", "JetBrainsMonoNerdFont"] {
        for face in ["Regular", "Bold", "Italic", "BoldItalic"] {
            files.push(format!("fonts/{family}-{face}.ttf"));
        }
    }
    for name in files {
        zip.start_file(
            format!("guest-v1/{name}"),
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        let mut gz = GzEncoder::new(&mut zip, Compression::fast());
        gz.write_all(name.as_bytes()).unwrap();
        gz.finish().unwrap();
    }
    zip.finish().unwrap();
}

/// A loopback port for this run's daemon, which no other run on the machine
/// uses at the same time.
struct GuestPort {
    address: String,
    /// Listens on the next port up. Holding that is what claims `address`,
    /// also while no link listens there.
    _claim: TcpListener,
}

impl GuestPort {
    /// Claims a port, and the listener that keeps it busy until dropped.
    ///
    /// Not a free port the system picks: the daemon gives the port up between
    /// links, and the system could hand it to another process. These are below
    /// the ones Linux, macOS and Windows hand out by default, so only a
    /// program that names one can take it.
    fn claim() -> (Self, TcpListener) {
        const PORTS: std::ops::Range<u16> = 28_700..28_900;
        PORTS
            .step_by(2)
            .find_map(|port| {
                let claim = TcpListener::bind(("127.0.0.1", port + 1)).ok()?;
                let busy = TcpListener::bind(("127.0.0.1", port)).ok()?;
                let address = format!("127.0.0.1:{port}");
                let claimed = Self {
                    address,
                    _claim: claim,
                };
                Some((claimed, busy))
            })
            .unwrap_or_else(|| panic!("no free pair of loopback ports in {PORTS:?}"))
    }
}

/// A guest's browser, on the link at `address`.
struct Browser {
    http: reqwest::Client,
    address: String,
}

impl Browser {
    fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.http.get(format!("http://{}/{path}", self.address))
    }

    fn feed(&self, token: &str, origin: &str, prompt: Option<&str>) -> reqwest::RequestBuilder {
        self.http
            .post(format!("http://{}/guest/feed", self.address))
            .header("origin", origin)
            .json(&json!({"token":token,"prompt":prompt}))
    }
}

// Covers: owner disconnect, idle unload, a stale revoke or running out of open files must not
// break the current link. Even a prompt grant cannot call the runtime account APIs.
// Owner: daemon lifecycle and browser HTTP boundary.
#[tokio::test]
async fn guest_link_outlives_the_owner_but_not_revocation() {
    // Claimed before the sandbox, so its daemon is gone when the claim ends.
    let (port, busy) = GuestPort::claim();
    let sandbox = Sandbox::new();
    let rho = || {
        let mut command = sandbox.rho("fixed");
        command.env("RHO_TUI_TEST_GUEST_ADDRESS", &port.address);
        command
    };
    let workflow = sandbox.workspace.join(".rho/workflows/daemon-run");
    fs::create_dir_all(workflow.join("agents")).unwrap();
    fs::write(workflow.join("workflow.star"), super::sessions::WORKFLOW).unwrap();
    fs::write(
        workflow.join("agents/fixture.md"),
        super::sessions::WORKFLOW_AGENT,
    )
    .unwrap();
    let owner = sandbox.spawn_daemon(rho(), &UNLOAD_SOON).await.1;
    for feature in [DaemonFeature::GuestHost, DaemonFeature::GuestPackInstall] {
        assert!(owner.daemon_features().contains(&feature), "{feature:?}");
    }
    let status = owner
        .request::<GuestStatus>(&Default::default())
        .await
        .unwrap();
    assert!(status.pack_error.is_some());
    let agent = sandbox.connect_as_agent().await;
    assert_eq!(
        agent
            .request::<GuestStatus>(&Default::default())
            .await
            .unwrap_err()
            .error_code(),
        Some(ErrorCode::CapabilityRequired)
    );
    drop(agent);
    let pack = sandbox
        .isolated
        .rho_home()
        .join("guest/rho-ui-guest-v1.zip");
    install(&pack);
    let session = sandbox.new_session(&owner).await;
    let create = GuestCreateParams::new(session.clone(), ORIGIN, GuestAccess::View);
    assert!(owner
        .request::<GuestCreate>(&GuestCreateParams::new(
            session.clone(),
            "http://example.org/path",
            GuestAccess::View
        ))
        .await
        .is_err());
    assert!(owner.request::<GuestCreate>(&create).await.is_err());
    drop(busy);
    let viewer = owner.request::<GuestCreate>(&create).await.unwrap();
    assert!(owner.request::<GuestCreate>(&create).await.is_err());
    let token = viewer.url.split_once('#').unwrap().1;
    rho_providers::ensure_rustls_ring_provider();
    let browser = Browser {
        http: reqwest::Client::builder().no_proxy().build().unwrap(),
        address: port.address.clone(),
    };
    for (path, code) in [
        ("guest", 200),
        ("rho-ui_bg.wasm", 200),
        ("", 404),
        ("index.html", 404),
        ("rho/hello", 404),
        ("guest/feed", 405),
    ] {
        let response = browser.get(path).send().await.unwrap();
        assert_eq!(response.status().as_u16(), code, "{path}");
        if code == 200 {
            assert_eq!(response.headers()["content-encoding"], "gzip");
        }
    }
    for request in [
        browser.feed(token, ORIGIN, Some("deny")),
        browser.feed(token, "https://wrong.example", None),
        browser.feed("wrong", ORIGIN, None),
    ] {
        assert_eq!(request.send().await.unwrap().status(), 403);
    }
    let stale = GuestRevokeParams::new(viewer.grant.id);
    owner.request::<GuestRevoke>(&stale).await.unwrap();
    let prompt = owner
        .request::<GuestCreate>(&GuestCreateParams::new(
            session.clone(),
            ORIGIN,
            GuestAccess::Prompt,
        ))
        .await
        .unwrap();
    let key = prompt.url.split_once('#').unwrap().1;
    for method in [
        rho_protocol::RUNTIME_SIGN_IN_STATUS,
        rho_protocol::RUNTIME_LOGOUT,
    ] {
        let rpc = json!({"jsonrpc":"2.0", "id":1, "token":key, "method":method,
            "params":{"runtime":"claude-cli", "environment":{}, "expected_account":"person@example.test"}});
        for (path, expected) in [(method, 405), ("guest/feed", 422)] {
            let reply = browser
                .http
                .post(format!("http://{}/{path}", browser.address))
                .header("origin", ORIGIN)
                .json(&rpc)
                .send()
                .await
                .unwrap();
            assert_eq!(reply.status().as_u16(), expected, "{method} via {path}");
        }
    }
    assert_eq!(
        browser
            .feed(token, ORIGIN, None)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    sandbox.prompt(&owner, &session).await.unwrap();
    settled_job(&sandbox, &owner, &session).await;
    let other = sandbox.new_session(&owner).await;
    sandbox.prompt(&owner, &other).await.unwrap();
    settled_job(&sandbox, &owner, &other).await;
    drop(owner);
    sandbox.wait_unloaded(&other, 1).await;
    assert_eq!(
        browser
            .feed(key, ORIGIN, Some("test"))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let next = sandbox.connect().await;
    settled_job(&sandbox, &next, &session).await;
    let response = browser.feed(key, ORIGIN, None).send().await.unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"writable":true,"truncated":false,"messages":[{"role":"User","text":"hello"},{"role":"Assistant","text":REPLY},{"role":"User","text":"Guest: test"},{"role":"Assistant","text":REPLY}]})
    );
    sandbox
        .prompt_text(&next, &session, "/workflow:daemon-run")
        .await
        .unwrap();
    settled_job(&sandbox, &next, &session).await;
    let after = browser
        .feed(key, ORIGIN, None)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(after["messages"].as_array().unwrap().len(), 4);
    next.request::<GuestRevoke>(&stale).await.unwrap();
    fs::write(&pack, b"not a zip").unwrap();
    let status = next
        .request::<GuestStatus>(&Default::default())
        .await
        .unwrap();
    assert!(status.pack_error.is_some());
    assert_eq!(status.active.as_ref(), Some(&prompt.grant));
    assert_eq!(browser.get("guest").send().await.unwrap().status(), 200);
    #[cfg(target_os = "linux")]
    guest_waits_for_open_files(&sandbox, &browser).await;
    next.request::<GuestRevoke>(&GuestRevokeParams::new(prompt.grant.id))
        .await
        .unwrap();
    assert!(browser.feed(key, ORIGIN, None).send().await.is_err());
    assert!(next
        .request::<GuestStatus>(&Default::default())
        .await
        .unwrap()
        .active
        .is_none());

    install(&pack);
    #[cfg(unix)]
    device_rotation(&sandbox, &next, &browser).await;
    let session = sandbox.new_session(&next).await;
    let local = format!("http://{}", port.address);
    next.request::<GuestCreate>(&GuestCreateParams::new(session, local, GuestAccess::View))
        .await
        .unwrap();
    drop(next);
    assert!(rho()
        .args(["daemon", "restart"])
        .output()
        .unwrap()
        .status
        .success());
    let restarted = sandbox.connect().await;
    assert!(restarted
        .request::<GuestStatus>(&Default::default())
        .await
        .unwrap()
        .active
        .is_none());
    assert!(browser.get("guest").send().await.is_err());
}

/// The guest who comes while the daemon is out of open files is served once
/// some are free, and the link stays.
#[cfg(target_os = "linux")]
async fn guest_waits_for_open_files(sandbox: &Sandbox, browser: &Browser) {
    use super::open_files::set_open_file_limit;
    let pid = sandbox.isolated.daemon_pid().unwrap();
    let limit = set_open_file_limit(pid, 0);
    let (response, ()) = tokio::join!(browser.get("guest").send(), async {
        sandbox
            .poll_until("the guest link to run out of open files", async || {
                let log = sandbox.isolated.daemon_log();
                log.contains("guest link: out of open files").then_some(())
            })
            .await;
        set_open_file_limit(pid, limit);
    });
    assert_eq!(response.unwrap().status(), 200);
}

#[cfg(unix)]
async fn device_rotation(sandbox: &Sandbox, owner: &rho_protocol::Client, browser: &Browser) {
    use super::devices::{connect_over_bridge, serve_bridge};
    let (_bridge, address) = serve_bridge(sandbox).await;
    let pair = || {
        let result = sandbox
            .rho("fixed")
            .args(["daemon", "bridge", "pair", "tablet"])
            .stdout(std::process::Stdio::piped())
            .output()
            .unwrap();
        assert!(result.status.success());
        let Ok(rho_protocol::AnyPairing::Token(pairing)) =
            std::str::from_utf8(&result.stdout).unwrap().trim().parse()
        else {
            panic!("expected paired token")
        };
        pairing
    };
    let first = pair();
    let (device, _closed) = connect_over_bridge(&address, first.token.secret(), "forged").await;
    // Served to a device over the bridge; a newer pack answers at once, so
    // this downloads nothing.
    let record = sandbox
        .isolated
        .rho_home()
        .join("guest/rho-ui-guest-v1.release");
    fs::write(record, "0.31.0\n").unwrap();
    let installed = device
        .request::<GuestInstall>(&GuestInstallParams::new().with_version("0.30.0"))
        .await
        .unwrap();
    assert_eq!(installed.version, "0.31.0");
    let session = sandbox.new_session(owner).await;
    let viewer = device
        .request::<GuestCreate>(&GuestCreateParams::new(session, ORIGIN, GuestAccess::View))
        .await
        .unwrap();
    drop(device);
    let key = viewer.url.split_once('#').unwrap().1;
    assert_eq!(
        browser
            .feed(key, ORIGIN, None)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    drop(pair());
    sandbox
        .poll_until("credential rotation to revoke the link", async || {
            let status = owner
                .request::<GuestStatus>(&Default::default())
                .await
                .unwrap();
            status.active.is_none().then_some(())
        })
        .await;
}
