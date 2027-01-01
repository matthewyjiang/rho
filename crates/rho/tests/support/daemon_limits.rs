#[path = "proxy_monitor.rs"]
mod monitor;

use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{AuthKey, AuthList, DevicePair, LimitsRead},
    AnyPairing, AuthKeyParams, AuthListParams, DaemonFeature, DevicePairParams, ErrorCode,
    LimitsFailure, LimitsReadParams, LimitsScope, LimitsSectionId, PairRequest, PairResponse,
};
use rho_tui_pty::Key;

use super::{devices, key_checking_provider, sessions::Sandbox};

// Covers: opting into direct providers on a paired connection does not grant
// access to a monitor for a different profile, or change an older client's reply.
// Owner: daemon bridge, model catalog and local monitor provisioning.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paired_proxy_limits_follow_model_access() -> anyhow::Result<()> {
    rho_providers::ensure_rustls_ring_provider();
    let sandbox = Sandbox::new();
    let home = &sandbox.isolated;
    let key = "fixture-inference";
    let endpoint = key_checking_provider::spawn_provider(Arc::new(Mutex::new(key.into())));
    let configure = |path: &str| {
        std::fs::write(&home.config_path, format!(
            "behavior.credential_store = 'file'\n[providers.cliproxyapi]\nbase_url = 'http://{endpoint}/{path}/v1'\n"
        ))
    };
    configure("one")?;
    let proxy = Arc::new(Mutex::new(monitor::Proxy {
        files: vec![monitor::credential("private-index")],
        calls: Vec::new(),
    }));
    let root = monitor::serve(proxy.clone()).await?;
    monitor::setup(home, &root, Key::Enter)?;
    assert_eq!(std::mem::take(&mut proxy.lock().unwrap().calls), ["list"]);
    let bin = home.home.join("bin");
    std::fs::create_dir_all(&bin)?;
    install_probes(&bin);
    let mut command = sandbox.rho("fixed");
    command.env("PATH", &bin);
    let (_daemon, owner) = sandbox.spawn_daemon(command, &[]).await;
    let (_bridge, address) = devices::serve_bridge(&sandbox).await;
    let pairing = owner
        .request::<DevicePair>(&DevicePairParams::unnamed())
        .await?;
    let Ok(AnyPairing::Code(code)) = pairing.pairing.parse::<AnyPairing>() else {
        panic!("expected code")
    };
    let device: PairResponse = reqwest::Client::builder()
        .no_proxy()
        .build()?
        .post(code.redeem_url())
        .json(&PairRequest::new(&code.code, "phone"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let (phone, _) = devices::connect_over_bridge(&address, &device.token, &device.name).await;
    use rho_protocol::{
        methods::{MonitorEnable, MonitorGet, MonitorValidate},
        MonitorEnableParams, MonitorGetParams, MonitorPreview, MonitorValidateParams,
    };
    let preview = MonitorPreview::new(root, "not-a-preview".into());
    for error in [
        phone
            .request::<MonitorGet>(&MonitorGetParams::default())
            .await
            .unwrap_err(),
        phone
            .request::<MonitorValidate>(&MonitorValidateParams::new(&preview, monitor::KEY))
            .await
            .unwrap_err(),
        phone
            .request::<MonitorEnable>(&MonitorEnableParams::new("not-a-validation"))
            .await
            .unwrap_err(),
    ] {
        assert_eq!(error.error_code(), Some(ErrorCode::LocalOnly));
    }
    let snapshot = LimitsReadParams::snapshot(LimitsScope::Stored);
    assert!(phone
        .request::<LimitsRead>(&snapshot)
        .await?
        .sections
        .is_empty());

    assert!(phone
        .daemon_features()
        .contains(&DaemonFeature::DeviceLimits));
    let direct = snapshot.clone().with_direct_providers();
    let local = owner.request::<LimitsRead>(&snapshot).await?;
    let paired = phone.request::<LimitsRead>(&direct).await?;
    let [agy, claude, monitor] = local.sections.as_slice() else {
        panic!("expected both CLIs and the local monitor")
    };
    assert_eq!(paired.sections, local.sections[..2]);
    assert!(!home.home.join("probed").exists());
    let refresh_direct =
        |id| LimitsReadParams::refresh(LimitsScope::Stored, id).with_direct_providers();
    for (params, code) in [
        (
            LimitsReadParams::snapshot(LimitsScope::Models).with_direct_providers(),
            ErrorCode::LocalOnly,
        ),
        (refresh_direct(monitor.id.clone()), ErrorCode::InvalidParams),
    ] {
        assert_eq!(
            phone
                .request::<LimitsRead>(&params)
                .await
                .unwrap_err()
                .error_code(),
            Some(code)
        );
    }
    for source in [agy, claude] {
        let read = phone
            .request::<LimitsRead>(&refresh_direct(source.id.clone()))
            .await?;
        assert_eq!(read.sections[0].failure, Some(LimitsFailure::SignedOut));
    }
    std::fs::write(home.home.join("signed-in"), "")?;
    for source in [agy, claude] {
        let read = phone
            .request::<LimitsRead>(&refresh_direct(source.id.clone()))
            .await?;
        assert!(!serde_json::to_string(&read)?.contains("private-"));
        assert_eq!(
            read.sections[0].sample.as_ref().unwrap().windows[0].remaining_percent,
            Some(75.0)
        );
    }

    let discover = async || -> anyhow::Result<()> {
        let auth = owner
            .request::<AuthList>(&AuthListParams::default())
            .await?
            .auths
            .into_iter()
            .find(|a| a.provider == "cliproxyapi")
            .unwrap()
            .auth;
        let saved = owner
            .request::<AuthKey>(&AuthKeyParams {
                auth,
                key: key.into(),
                environment: Default::default(),
            })
            .await?;
        assert!(saved.unchecked.is_none());
        Ok(())
    };
    discover().await?;
    let cold = phone.request::<LimitsRead>(&snapshot).await?;
    let [section] = cold.sections.as_slice() else {
        panic!("expected only the proxy")
    };
    assert!(section.refreshable && section.sample.is_none());
    let refresh = LimitsReadParams::refresh(LimitsScope::Stored, section.id.clone());
    for other in ["codex", "claude-code", "antigravity"] {
        let params =
            LimitsReadParams::refresh(LimitsScope::Stored, LimitsSectionId::new(other.into()));
        assert_eq!(
            phone
                .request::<LimitsRead>(&params)
                .await
                .unwrap_err()
                .error_code(),
            Some(ErrorCode::InvalidParams)
        );
    }
    assert!(proxy.lock().unwrap().calls.is_empty());
    let mixed = phone.request::<LimitsRead>(&direct).await?;
    assert_eq!(mixed.sections[2..], cold.sections);
    let live = phone
        .request::<LimitsRead>(&refresh.with_direct_providers())
        .await?;
    assert!(!serde_json::to_string(&live)?.contains("private-"));
    assert_eq!(
        live.sections[0].sample.as_ref().unwrap().windows[0].remaining_percent,
        Some(64.0)
    );
    configure("two")?;
    discover().await?;
    assert!(phone
        .request::<LimitsRead>(&snapshot)
        .await?
        .sections
        .is_empty());
    assert_eq!(
        phone
            .request::<LimitsRead>(&refresh_direct(section.id.clone()))
            .await
            .unwrap_err()
            .error_code(),
        Some(ErrorCode::InvalidParams)
    );
    assert_eq!(proxy.lock().unwrap().calls, ["list", "private-index"]);
    Ok(())
}

fn install_probes(bin: &std::path::Path) {
    rho_tui_pty::write_program(
        &bin.join("agy"),
        r#"#!/bin/sh
[ "$*" = 'usage --json' ] || exit 1
echo ran > "$HOME/probed"
if ! [ -f "$HOME/signed-in" ]; then
    echo 'Error: Please sign in to view account usage.' >&2
    exit 1
fi
echo '{"status":"SUCCESS","command":{"data":{"groups":[{"name":"private-user","buckets":[{"window":"weekly","remaining_fraction":0.75}]}]}}}'
"#,
    );
    rho_tui_pty::write_program(
        &bin.join("claude-agent-acp"),
        r#"#!/bin/sh
echo ran > "$HOME/probed"
if ! [ -f "$HOME/signed-in" ]; then
    echo '{"loggedIn":false}'
    exit 1
fi
case "$*" in
  *'auth status') echo '{"loggedIn":true,"email":"private-user@example.org"}' ;;
  '--cli -p /usage '*)
    echo '{"type":"assistant","usage_report":{"rate_limits":{"limits":[{"kind":"session","percent":25}]}}}'
    echo '{"type":"result","local_command":"usage"}' ;;
  *) exit 1 ;;
esac
"#,
    );
}
