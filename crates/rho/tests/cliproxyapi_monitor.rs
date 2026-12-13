#![cfg(unix)]

#[path = "support/proxy_monitor.rs"]
mod monitor;

use std::sync::{Arc, Mutex};

use monitor::{credential, plan, serve, setup, Proxy, KEY, PREFIX, STEP};
use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::LimitsRead, Client, ClientHello, ClientInfo, ErrorCode, LimitsFailure,
    LimitsReadParams, LimitsScope,
};
use rho_providers::credentials::{CredentialStore, FileCredentialStore};
use rho_tui_pty::{IsolatedHome, Key, PtyHarness};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::net::UnixStream;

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
    let mut labeled = credential("private-zero");
    labeled["quota_provider"] = json!("mistral");
    let mut failed = credential("private-error");
    failed["quota_provider"] = json!("private-provider");
    proxy.lock().unwrap().files = vec![labeled, failed];
    tui.submit_text("/limits")?;
    for text in [
        "Mistral 1",
        "0% left",
        "partial",
        "unknown",
        "check the plugin",
    ] {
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
                .contains("invalid index")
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
