#![cfg(unix)]

use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{body::Incoming, service::service_fn, Request, Response};
use hyper_util::rt::TokioIo;
use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::LimitsRead, Client, ClientHello, ClientInfo, ErrorCode, LimitsFailure,
    LimitsReadParams, LimitsScope,
};
use rho_providers::credentials::{CredentialStore, FileCredentialStore};
use rho_tui_pty::{IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::net::{TcpListener, UnixStream};

const KEY: &str = "private-management-key";
const PREFIX: &str = "/private-team/v8/management";
const STEP: WaitTimeout = WaitTimeout::secs(20, "monitoring");

#[derive(Default)]
struct Proxy {
    files: Vec<Value>,
    calls: Vec<String>,
}

fn credential(index: &str) -> Value {
    json!({"auth_index": index, "disabled":false, "supports_quota":true,
        "quota_plugin_id":"private-plugin", "email":"private-name@example.invalid"})
}

async fn respond(
    req: Request<Incoming>,
    proxy: Arc<Mutex<Proxy>>,
) -> anyhow::Result<Response<Full<Bytes>>> {
    let (parts, body) = req.into_parts();
    let data = body.collect().await?.to_bytes();
    let mut proxy = proxy.lock().unwrap();
    let path = parts.uri.to_string();
    let (code, response) = if parts
        .headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        != Some(format!("Bearer {KEY}").as_str())
    {
        proxy.calls.push("wrong credential".into());
        (401, json!({}))
    } else if parts.method == "GET" && path == format!("{PREFIX}/credentials") {
        proxy.calls.push("list".into());
        (200, json!({"files": proxy.files}))
    } else if parts.method == "POST" && path == format!("{PREFIX}/plugins/private-plugin/quota") {
        let request: Value = serde_json::from_slice(&data)?;
        let index = request["auth_index"].as_str().unwrap();
        assert_eq!(request, json!({"auth_index":index}));
        proxy.calls.push(index.into());
        match index {
            "private-redirect" => {
                return Ok(Response::builder()
                    .status(307)
                    .header("location", "/unexpected")
                    .body(Full::default())?)
            }
            "private-error" => (502, json!({"error": KEY})),
            "private-limit" => (429, json!({"error": KEY})),
            "private-big" => (200, json!({"description": "x".repeat(70000)})),
            _ => (
                200,
                json!({"groups":[{"displayName":"private-plan","buckets":[
                {"window":"private-label","remainingFraction":if index == "private-zero" {0.0} else {0.64}},
                {"description":KEY}]}]}),
            ),
        }
    } else {
        proxy.calls.push("unexpected route".into());
        (404, json!({}))
    };
    Ok(Response::builder()
        .status(code)
        .header("retry-after", "3600")
        .body(Full::from(response.to_string()))?)
}

async fn serve(proxy: Arc<Mutex<Proxy>>) -> anyhow::Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let root = format!("http://{}{PREFIX}", listener.local_addr()?);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let proxy = proxy.clone();
            tokio::spawn(async move {
                let service = service_fn(move |req| respond(req, proxy.clone()));
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(socket), service)
                    .await;
            });
        }
    });
    Ok(root)
}

fn plan(home: &IsolatedHome) -> RhoLaunchPlan {
    RhoLaunchPlan::matrix(
        env!("CARGO_BIN_EXE_rho"),
        home,
        PtySize {
            rows: 35,
            cols: 120,
        },
    )
    .with_env("PATH", "/usr/bin:/bin")
}

fn setup(home: &IsolatedHome, root: &str, confirm: Key) -> anyhow::Result<()> {
    let plan = plan(home)
        .with_arg("daemon")
        .with_arg("cliproxyapi")
        .with_arg("setup");
    let mut cli = PtyHarness::spawn_named(&plan, "monitor-setup")?;
    cli.wait_for_text("enter management URL", STEP)?;
    cli.type_text(root)?;
    cli.inject_key(&Key::Enter)?;
    cli.wait_for_text("enter dedicated management key", STEP)?;
    cli.type_text(KEY)?;
    cli.inject_key(&confirm)?;
    assert_eq!(
        cli.wait_for_exit(STEP)? == 0,
        matches!(confirm, Key::Enter),
        "{}",
        cli.screen().contents()
    );
    assert!(!String::from_utf8_lossy(cli.raw_output()).contains("private-"));
    Ok(())
}

async fn connect(
    home: &IsolatedHome,
    hello: fn(ClientInfo) -> ClientHello,
) -> anyhow::Result<Client> {
    let socket = UnixStream::connect(home.daemon_socket().unwrap()).await?;
    Ok(Client::handshake(
        socket,
        hello(ClientInfo {
            name: "monitor".into(),
            version: "test".into(),
        }),
    )
    .await?
    .0)
}

// Covers: setup and discovery are separate, fresh inventories replace rather than
// splice accounts, and a stale ID cannot probe a replacement monitor.
// Owner: real local daemon socket, operator CLI and both interactive command aliases.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_daemon_monitor() -> anyhow::Result<()> {
    let home = IsolatedHome::new()?;
    let proxy = Arc::new(Mutex::new(Proxy::default()));
    let root = serve(proxy.clone()).await?;
    let mut tui = PtyHarness::spawn_named(&plan(&home), "monitor-limits")?;
    tui.wait_for_text("gpt-5.5", STEP)?;
    let local = connect(&home, ClientHello::frontend).await?;
    let snapshot = LimitsReadParams::snapshot(LimitsScope::Stored);
    let inference = format!("{}/v1", root.strip_suffix(PREFIX).unwrap());
    let account = format!(
        "provider:cliproxyapi:inference:{}",
        hex::encode(Sha256::digest(inference.as_bytes()))
    );
    let store = FileCredentialStore::with_rho_home(home.rho_home())?;
    store.set_secret(&account, "private-inference-key")?;
    let original = std::fs::read_to_string(&home.config_path)?;
    std::fs::write(
        &home.config_path,
        format!("{original}\n[providers.cliproxyapi]\nbase_url = '{inference}'\n"),
    )?;
    setup(&home, &root, Key::Esc)?;
    assert!(local
        .request::<LimitsRead>(&snapshot)
        .await?
        .sections
        .is_empty());
    setup(&home, &root, Key::Enter)?;
    let cold = local.request::<LimitsRead>(&snapshot).await?;
    assert_eq!(cold.sections.len(), 1);
    assert!(cold.sections[0].refreshable && cold.sections[0].sample.is_none());
    let refresh = LimitsReadParams::refresh(LimitsScope::Stored, cold.sections[0].id.clone());
    let denied = connect(&home, ClientHello::command).await?;
    for params in [&snapshot, &refresh] {
        assert_eq!(
            denied
                .request::<LimitsRead>(params)
                .await
                .unwrap_err()
                .error_code(),
            Some(ErrorCode::CapabilityRequired)
        );
    }
    assert!(proxy.lock().unwrap().calls.is_empty());
    proxy.lock().unwrap().files = vec![credential("private-zero"), credential("private-error")];
    tui.submit_text("/limits")?;
    for text in ["0% left", "partial", "unknown", "unavailable"] {
        tui.wait_for_text(text, STEP)?;
    }
    tui.inject_key(&Key::Esc)?;
    tui.wait_for_text_gone("Usage limits", STEP)?;
    std::fs::write(&home.config_path, &original)?;
    proxy.lock().unwrap().files = vec![credential("private-new")];
    tui.submit_text("/usage")?;
    tui.wait_for_text("64% left", STEP)?;
    assert!(!tui.screen().contents().contains("Account 2"));
    assert!(!String::from_utf8_lossy(tui.raw_output()).contains("private-"));
    let mut calls = std::mem::take(&mut proxy.lock().unwrap().calls);
    calls[1..3].sort();
    assert_eq!(
        calls,
        [
            "list",
            "private-error",
            "private-zero",
            "list",
            "private-new"
        ]
    );
    assert_eq!(local.request::<LimitsRead>(&snapshot).await?, cold);
    proxy.lock().unwrap().files = vec![
        json!({"supports_quota":true,"quota_probe":{}}),
        credential("private-redirect"),
    ];
    let unsupported = local.request::<LimitsRead>(&refresh).await?;
    let sample = unsupported.sections[0].sample.as_ref().unwrap();
    assert!(
        sample.partial
            && sample.windows[0]
                .note
                .as_ref()
                .unwrap()
                .contains("unsupported")
    );
    assert_eq!(
        std::mem::take(&mut proxy.lock().unwrap().calls),
        ["list", "private-redirect"]
    );
    proxy.lock().unwrap().files = vec![credential("private-big"), credential("private-limit")];
    let result = local.request::<LimitsRead>(&refresh).await?;
    assert!(!serde_json::to_string(&result)?.contains("private-"));
    let sample = result.sections[0].sample.as_ref().unwrap();
    assert!(sample.partial);
    assert!(sample.windows[0].note.as_ref().unwrap().contains("65536"));
    assert_eq!(
        local.request::<LimitsRead>(&refresh).await?.sections[0].failure,
        Some(LimitsFailure::RateLimited)
    );
    assert_eq!(proxy.lock().unwrap().calls.len(), 3);
    let forget = || {
        home.command(env!("CARGO_BIN_EXE_rho"))
            .args(["daemon", "cliproxyapi", "forget"])
            .output()
    };
    assert!(forget()?.status.success());
    assert!(local
        .request::<LimitsRead>(&snapshot)
        .await?
        .sections
        .is_empty());
    setup(&home, &root, Key::Enter)?;
    assert_eq!(
        local
            .request::<LimitsRead>(&refresh)
            .await
            .unwrap_err()
            .error_code(),
        Some(ErrorCode::InvalidParams)
    );
    assert_eq!(proxy.lock().unwrap().calls.len(), 3);
    assert!(!home.daemon_log().contains("private-"));
    // Simulate exit between writing the credential and committing setup.
    let marker = home.rho_home().join("cliproxyapi-monitor");
    let pending = marker.with_extension("pending");
    std::fs::rename(marker, &pending)?;
    assert!(local
        .request::<LimitsRead>(&snapshot)
        .await?
        .sections
        .is_empty());
    assert!(forget()?.status.success());
    assert!(!pending.exists());
    assert_eq!(
        store.get_secret(&account)?.as_deref(),
        Some("private-inference-key")
    );
    assert!(!std::fs::read_to_string(store.secrets_path())?.contains(KEY));
    Ok(())
}
