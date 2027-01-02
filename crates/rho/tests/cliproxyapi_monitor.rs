#![cfg(unix)]

#[path = "support/proxy_monitor.rs"]
mod monitor;

use std::sync::{Arc, Mutex};

use monitor::{credential, plan, serve, setup, Proxy, KEY, PREFIX, STEP};
use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::LimitsRead, Client, ClientHello, ClientInfo, ErrorCode, LimitsFailure, LimitsOrigin,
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
    proxy.lock().unwrap().files = vec![credential("private-first")];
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
    assert_eq!(
        std::mem::take(&mut proxy.lock().unwrap().calls),
        ["list", "list"]
    );
    let mut labeled = credential("private-zero");
    labeled["quota_provider"] = json!("mistral");
    let mut failed = credential("private-error");
    failed["provider"] = json!("claude");
    failed["quota_provider"] = json!("claude");
    proxy.lock().unwrap().files = vec![labeled, failed];
    tui.submit_text("/limits")?;
    for text in [
        "Mistral 1",
        "Claude 2",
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
    let mut replacement = credential("private-new");
    replacement["quota_provider"] = json!("private-provider");
    proxy.lock().unwrap().files = vec![replacement];
    tui.submit_text("/usage")?;
    tui.wait_for_text("64% left", STEP)?;
    assert!(!tui.screen().contents().contains("Claude 2"));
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
    let revisit = connect(&home, ClientHello::frontend).await?;
    let cached = revisit.request::<LimitsRead>(&snapshot).await?;
    let sample = cached.sections[0].sample.as_ref().unwrap();
    assert_eq!(sample.origin, LimitsOrigin::Cached);
    assert!(sample.partial);
    assert_eq!(sample.windows.len(), 2);
    assert_eq!(sample.windows[0].remaining_percent, Some(64.0));
    proxy.lock().unwrap().files = vec![credential("private-error")];
    let mut failed = cached.clone();
    failed.sections[0].failure = Some(LimitsFailure::Unavailable);
    assert_eq!(local.request::<LimitsRead>(&refresh).await?, failed);
    assert_eq!(revisit.request::<LimitsRead>(&snapshot).await?, cached);
    proxy.lock().unwrap().files.clear();
    let mut empty = local.request::<LimitsRead>(&refresh).await?;
    let sample = empty.sections[0].sample.as_mut().unwrap();
    assert!(sample.windows.is_empty() && !sample.partial);
    sample.origin = LimitsOrigin::Cached;
    assert_eq!(revisit.request::<LimitsRead>(&snapshot).await?, empty);
    assert_eq!(
        std::mem::take(&mut proxy.lock().unwrap().calls),
        ["list", "private-error", "list"]
    );
    proxy.lock().unwrap().files = vec![
        json!({"supports_quota":true,"quota_probe":{}}),
        credential("private-redirect"),
    ];
    let forget = || {
        home.command(env!("CARGO_BIN_EXE_rho"))
            .args(["daemon", "cliproxyapi", "forget"])
            .output()
    };
    assert!(forget()?.status.success());
    setup(&home, &root, Key::Enter)?;
    let replaced = local.request::<LimitsRead>(&snapshot).await?;
    assert!(replaced.sections[0].sample.is_none());
    let refresh = LimitsReadParams::refresh(LimitsScope::Stored, replaced.sections[0].id.clone());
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
        ["list", "list", "private-redirect"]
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
    assert_eq!(proxy.lock().unwrap().calls.len(), 4);
    assert!(!home.daemon_log().contains("private-"));
    // Simulate exit between writing the credential and committing setup.
    let marker = home.rho_home().join("state/cliproxyapi-monitor");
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

// Covers: testing is not consent, and a successful test cannot authorize a
// different socket, stale profile or replacement after a concurrent forget.
// Owner: local daemon setup and its credential store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confirm_only_the_tested_monitor() -> anyhow::Result<()> {
    use rho_protocol::{
        methods::{MonitorEnable, MonitorGet, MonitorValidate},
        MonitorEnableParams, MonitorFailure, MonitorGetParams, MonitorState, MonitorValidateParams,
        MonitorValidateResponse,
    };
    let home = IsolatedHome::new()?;
    let proxy = Arc::new(Mutex::new(Proxy::default()));
    let root = serve(proxy.clone()).await?;
    let mut tui = PtyHarness::spawn_named(&plan(&home), "monitor-confirm")?;
    tui.wait_for_text("gpt-5.5", STEP)?;
    let owner = connect(&home, ClientHello::frontend).await?;
    let other = connect(&home, ClientHello::frontend).await?;
    let original = std::fs::read_to_string(&home.config_path)?;
    let config = format!(
        "{original}\n[providers.cliproxyapi]\nbase_url = '{}/v1'\n",
        root.strip_suffix(PREFIX).unwrap()
    );
    std::fs::write(&home.config_path, &config)?;
    let address =
        MonitorGetParams::preview(root.replace("/v8/management", "/management.html#/quota"));
    let preview = async || -> anyhow::Result<_> {
        let preview = owner
            .request::<MonitorGet>(&address)
            .await?
            .preview
            .unwrap();
        assert_eq!(preview.destination, root);
        Ok(preview)
    };
    let test = async || -> anyhow::Result<_> {
        let params = MonitorValidateParams::new(&preview().await?, KEY);
        assert!(!format!("{params:?}").contains(KEY));
        Ok(owner.request::<MonitorValidate>(&params).await?)
    };
    assert!(matches!(
        test().await?,
        MonitorValidateResponse::Failed {
            reason: MonitorFailure::Unsupported
        }
    ));
    proxy.lock().unwrap().files = vec![
        json!({"auth_index":"private-one", "disabled":false, "provider":"claude"}),
        json!({"disabled":false}),
    ];
    let ready = async || -> anyhow::Result<_> {
        let MonitorValidateResponse::Ready {
            validation,
            eligible: 1,
            skipped: 1,
        } = test().await?
        else {
            anyhow::bail!("expected partial coverage")
        };
        Ok(MonitorEnableParams::new(validation))
    };
    let first = ready().await?;
    assert_eq!(
        other
            .request::<MonitorGet>(&MonitorGetParams::default())
            .await?
            .state,
        MonitorState::Off
    );
    assert_eq!(
        other
            .request::<MonitorEnable>(&first)
            .await
            .unwrap_err()
            .error_code(),
        Some(ErrorCode::ConfigConflict)
    );
    std::fs::write(&home.config_path, &original)?;
    assert_eq!(
        owner
            .request::<MonitorEnable>(&first)
            .await
            .unwrap_err()
            .error_code(),
        Some(ErrorCode::ConfigConflict)
    );
    std::fs::write(&home.config_path, &config)?;
    let install = ready().await?;
    owner.request::<MonitorEnable>(&install).await?;
    assert!(owner.request::<MonitorEnable>(&install).await.is_err());
    let marker = home.rho_home().join("state/cliproxyapi-monitor");
    let previous = std::fs::read(&marker)?;
    let denied = MonitorValidateParams::new(&preview().await?, "invalid");
    assert!(matches!(
        owner.request::<MonitorValidate>(&denied).await?,
        MonitorValidateResponse::Failed {
            reason: MonitorFailure::Denied
        }
    ));
    assert_eq!(std::fs::read(&marker)?, previous);
    let store = FileCredentialStore::with_rho_home(home.rho_home())?;
    let pending = marker.with_extension("pending");
    let nonce = uuid::Uuid::new_v4();
    let account = format!("monitoring:cliproxyapi:{nonce}");
    let interrupted = format!("file:{nonce}");
    store.set_secret(&account, "before-switch")?;
    std::fs::write(
        &pending,
        format!("{interrupted}\n{}", std::fs::read_to_string(&marker)?),
    )?;
    owner.request::<MonitorEnable>(&ready().await?).await?;
    assert!(store.get_secret_fresh(&account)?.is_none());
    assert_ne!(std::fs::read(&marker)?, previous);
    let stale = ready().await?;
    // A broken locator must not leave either accessible record behind.
    store.set_secret(&account, "after-switch")?;
    std::fs::write(
        &pending,
        format!("bad\n{}\n{interrupted}", std::fs::read_to_string(&marker)?),
    )?;
    assert!(!home
        .command(env!("CARGO_BIN_EXE_rho"))
        .args(["daemon", "cliproxyapi", "forget"])
        .output()?
        .status
        .success());
    assert!(owner.request::<MonitorEnable>(&stale).await.is_err());
    assert!(!marker.exists());
    assert_eq!(std::fs::read_to_string(pending)?, "bad");
    assert!(store.get_secret_fresh(&account)?.is_none());
    assert!(!std::fs::read_to_string(store.secrets_path())?.contains(KEY));
    assert_eq!(
        proxy.lock().unwrap().calls,
        ["list", "list", "list", "wrong credential", "list", "list"]
    );
    Ok(())
}
