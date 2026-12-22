//! The production daemon socket (named pipe on Windows) and guest loopback listener.
use super::sessions::{settled_job, Sandbox, REPLY, UNLOAD_SOON};
use flate2::{write::GzEncoder, Compression};
use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{GuestCreate, GuestRevoke, GuestStatus},
    DaemonFeature, ErrorCode, GuestAccess, GuestCreateParams, GuestRevokeParams,
};
use serde_json::{json, Value};
use std::{fs, io::Write, net::TcpListener, path::Path};

const ADDRESS: &str = "127.0.0.1:8788";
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

fn feed(
    http: &reqwest::Client,
    token: &str,
    origin: &str,
    prompt: Option<&str>,
) -> reqwest::RequestBuilder {
    http.post(format!("http://{ADDRESS}/guest/feed"))
        .header("origin", origin)
        .json(&json!({"token":token,"prompt":prompt}))
}

// Covers: owner disconnect, idle unload, a stale revoke or running out of open files must not
// break the current link.
// Owner: daemon lifecycle and browser HTTP boundary. One test owns the production port.
#[tokio::test]
async fn guest_link_outlives_the_owner_but_not_revocation() {
    let sandbox = Sandbox::new();
    let workflow = sandbox.workspace.join(".rho/workflows/daemon-run");
    fs::create_dir_all(workflow.join("agents")).unwrap();
    fs::write(workflow.join("workflow.star"), super::sessions::WORKFLOW).unwrap();
    fs::write(
        workflow.join("agents/fixture.md"),
        super::sessions::WORKFLOW_AGENT,
    )
    .unwrap();
    let owner = sandbox.start_daemon_with("fixed", &UNLOAD_SOON).await;
    assert!(owner.daemon_features().contains(&DaemonFeature::GuestHost));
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
    let busy = TcpListener::bind(ADDRESS).unwrap();
    assert!(owner.request::<GuestCreate>(&create).await.is_err());
    drop(busy);
    let viewer = owner.request::<GuestCreate>(&create).await.unwrap();
    assert!(owner.request::<GuestCreate>(&create).await.is_err());
    let token = viewer.url.split_once('#').unwrap().1;
    rho_providers::ensure_rustls_ring_provider();
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    for (path, code) in [
        ("guest", 200),
        ("rho-ui_bg.wasm", 200),
        ("", 404),
        ("index.html", 404),
        ("rho/hello", 404),
        ("guest/feed", 405),
    ] {
        let response = http
            .get(format!("http://{ADDRESS}/{path}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), code, "{path}");
        if code == 200 {
            assert_eq!(response.headers()["content-encoding"], "gzip");
        }
    }
    for request in [
        feed(&http, token, ORIGIN, Some("deny")),
        feed(&http, token, "https://wrong.example", None),
        feed(&http, "wrong", ORIGIN, None),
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
    assert_eq!(
        feed(&http, token, ORIGIN, None)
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
        feed(&http, key, ORIGIN, Some("test"))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let next = sandbox.connect().await;
    settled_job(&sandbox, &next, &session).await;
    let response = feed(&http, key, ORIGIN, None).send().await.unwrap();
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
    let after = feed(&http, key, ORIGIN, None)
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
    assert_eq!(
        http.get(format!("http://{ADDRESS}/guest"))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    #[cfg(target_os = "linux")]
    guest_waits_for_open_files(&sandbox, &http).await;
    next.request::<GuestRevoke>(&GuestRevokeParams::new(prompt.grant.id))
        .await
        .unwrap();
    assert!(feed(&http, key, ORIGIN, None).send().await.is_err());
    assert!(next
        .request::<GuestStatus>(&Default::default())
        .await
        .unwrap()
        .active
        .is_none());

    install(&pack);
    #[cfg(unix)]
    device_rotation(&sandbox, &next, &http).await;
    let session = sandbox.new_session(&next).await;
    next.request::<GuestCreate>(&GuestCreateParams::new(session, ORIGIN, GuestAccess::View))
        .await
        .unwrap();
    drop(next);
    assert!(sandbox
        .rho("fixed")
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
    assert!(http
        .get(format!("http://{ADDRESS}/guest"))
        .send()
        .await
        .is_err());
}

/// The guest who comes while the daemon is out of open files is served once
/// some are free, and the link stays.
#[cfg(target_os = "linux")]
async fn guest_waits_for_open_files(sandbox: &Sandbox, http: &reqwest::Client) {
    use super::open_files::set_open_file_limit;
    let pid = sandbox.isolated.daemon_pid().unwrap();
    let limit = set_open_file_limit(pid, 0);
    let (response, ()) = tokio::join!(http.get(format!("http://{ADDRESS}/guest")).send(), async {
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
async fn device_rotation(sandbox: &Sandbox, owner: &rho_protocol::Client, http: &reqwest::Client) {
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
    let session = sandbox.new_session(owner).await;
    let viewer = device
        .request::<GuestCreate>(&GuestCreateParams::new(session, ORIGIN, GuestAccess::View))
        .await
        .unwrap();
    drop(device);
    let key = viewer.url.split_once('#').unwrap().1;
    assert_eq!(
        feed(http, key, ORIGIN, None).send().await.unwrap().status(),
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
