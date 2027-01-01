#![cfg(unix)]

use std::{fs, io::Write, path::Path, process::Command};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{LimitsRead, ModelListMethod},
    Client, ClientHello, ClientInfo, ErrorCode, LimitsReadParams, LimitsScope, LimitsSectionId,
    ModelListParams,
};
use rho_tui_pty::{
    write_program, IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout,
};
use tokio::net::UnixStream;

fn install(directory: &Path, name: &str, body: &str) -> anyhow::Result<()> {
    let path = directory.join(name);
    write_program(&path, &format!("#!/bin/sh\nset -eu\n{body}\n"));
    Ok(())
}

fn start(home: &IsolatedHome) -> anyhow::Result<PtyHarness> {
    let plan = RhoLaunchPlan::matrix(
        env!("CARGO_BIN_EXE_rho"),
        home,
        PtySize {
            rows: 32,
            cols: 100,
        },
    )
    .with_env("PATH", format!("{}:/usr/bin:/bin", home.path().display()));
    let mut tui = PtyHarness::spawn_named(&plan, "limits")?;
    tui.wait_for_text("gpt-5.5", WaitTimeout::secs(20, "startup"))?;
    Ok(tui)
}

async fn client(home: &IsolatedHome) -> anyhow::Result<Client> {
    let stream = UnixStream::connect(home.daemon_socket().unwrap()).await?;
    let (client, _, _) = Client::handshake(
        stream,
        ClientHello::frontend(ClientInfo {
            name: "limits".into(),
            version: "test".into(),
        }),
    )
    .await?;
    Ok(client)
}

// Covers: the model picker's overrides must not cross connections, leak into
// the wire, or select a program. A snapshot must not start a probe.
// Owner: daemon socket.
#[tokio::test]
async fn limits_use_only_this_connections_credentials_and_the_machine_program() -> anyhow::Result<()>
{
    let home = IsolatedHome::new()?;
    install(
        home.path(),
        "agy",
        r#"
[ "$*" = 'usage --json' ]
[ -z "${CODEX_ACCESS_TOKEN:-}" ]
echo machine >> "$HOME/calls"
echo '{"status":"SUCCESS","command":{"data":{"groups":[]}}}'"#,
    )?;
    install(
        &home.workspace,
        "agy",
        "echo client >> \"$HOME/calls\"; exit 1",
    )?;
    let _tui = start(&home)?;
    let first = client(&home).await?;
    let other = client(&home).await?;
    let models = LimitsReadParams::snapshot(LimitsScope::Models);
    let stored = LimitsReadParams::snapshot(LimitsScope::Stored);
    let mut inputs = ModelListParams {
        environment: [
            ("CODEX_ACCESS_TOKEN".into(), "synthetic-override".into()),
            ("CODEX_ACCOUNT_ID".into(), "synthetic-account".into()),
            ("PATH".into(), home.workspace.display().to_string()),
        ]
        .into_iter()
        .collect(),
    };
    first.request::<ModelListMethod>(&inputs).await?;
    let read = first.request::<LimitsRead>(&models).await?;
    assert_eq!(
        read.sections
            .iter()
            .map(|s| s.label.as_str())
            .collect::<Vec<_>>(),
        ["Codex", "Antigravity"]
    );
    assert!(!serde_json::to_string(&read)?.contains("synthetic-"));
    assert_eq!(
        other
            .request::<LimitsRead>(&models)
            .await
            .unwrap_err()
            .error_code(),
        Some(ErrorCode::InvalidParams)
    );
    let machine = first.request::<LimitsRead>(&stored).await?;
    assert_eq!(machine.sections, read.sections[1..]);
    other.request::<ModelListMethod>(&inputs).await?;
    inputs.environment = [("invalid=name".into(), "unused".into())]
        .into_iter()
        .collect();
    assert_eq!(
        first
            .request::<ModelListMethod>(&inputs)
            .await
            .unwrap_err()
            .error_code(),
        Some(ErrorCode::InvalidParams)
    );
    assert_eq!(
        first
            .request::<LimitsRead>(&models)
            .await
            .unwrap_err()
            .error_code(),
        Some(ErrorCode::InvalidParams)
    );
    inputs.environment = Default::default();
    first.request::<ModelListMethod>(&inputs).await?;
    assert_eq!(first.request::<LimitsRead>(&models).await?, machine);
    let refresh = |id| LimitsReadParams::refresh(LimitsScope::Stored, id);
    let bad = refresh(LimitsSectionId::new("../agy".into()));
    assert_eq!(
        first
            .request::<LimitsRead>(&bad)
            .await
            .unwrap_err()
            .error_code(),
        Some(ErrorCode::InvalidParams)
    );
    let calls = home.home.join("calls");
    assert!(!calls.exists());
    let probe = LimitsReadParams::refresh(LimitsScope::Models, machine.sections[0].id.clone());
    let answer = other.request::<LimitsRead>(&probe).await?;
    assert!(answer.sections[0]
        .sample
        .as_ref()
        .unwrap()
        .windows
        .is_empty());
    assert_eq!(fs::read_to_string(calls)?, "machine\n");
    Ok(())
}

// Covers: a slow probe cannot hold back a different section, and closing
// and reopening with the other alias must not start that probe twice.
// Owner: interactive TUI and daemon with fixed fake CLIs.
#[test]
fn limits_reopen_joins_pending_refreshes_and_keeps_last_good() -> anyhow::Result<()> {
    let home = IsolatedHome::new()?;
    let gate = home.home.join("gate");
    assert!(Command::new("mkfifo").arg(&gate).status()?.success());
    let mut release = fs::OpenOptions::new().read(true).write(true).open(&gate)?;
    install(
        home.path(),
        "agy",
        r#"
[ "$*" = 'usage --json' ]
if [ -f "$HOME/signed-out" ]; then
    echo 'Error: Please sign in to view account usage.' >&2
    exit 1
fi
if [ -f "$HOME/second" ]; then
    echo checking >> "$HOME/pending"
    read -r _ < "$HOME/gate"
    echo 'synthetic-private-diagnostic' >&2
    exit 1
fi
touch "$HOME/second"
echo '{"status":"SUCCESS","command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"5h","remaining_fraction":0.64,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}'"#,
    )?;
    install(
        home.path(),
        "claude-agent-acp",
        r#"
if [ "$1 $2 $4 $5" = '--cli --settings auth status' ]; then
    if [ ! -f "$HOME/ready" ]; then echo '{"loggedIn":false}'; else echo '{"loggedIn":true}'; fi
    exit 0
fi
[ "$1 $2 $3" = '--cli -p /usage' ]
echo '{"type":"assistant","usage_report":{"rate_limits":{"limits":[{"kind":"weekly_all","percent":25,"severity":"critical"}]}}}'
echo '{"type":"result","local_command":"usage"}'"#,
    )?;
    let mut tui = start(&home)?;
    let settle = WaitTimeout::secs(10, "limits overlay");
    tui.submit_text("/usage")?;
    tui.wait_for_text("64% left", settle)?;
    tui.wait_for_text("signed out", settle)?;
    tui.inject_key(&Key::Esc)?;
    tui.wait_for_text_gone("Usage limits", settle)?;
    fs::write(home.home.join("ready"), "")?;
    tui.submit_text("/limits")?;
    tui.wait_for_text("75% left", settle)?;
    tui.wait_for_text("critical", settle)?;
    tui.wait_for_text("64% left", settle)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text_gone("Usage limits", settle)?;
    tui.submit_text("/usage")?;
    tui.wait_for_text("75% left", settle)?;
    writeln!(release, "release")?;
    tui.wait_for_text("update failed", settle)?;
    assert!(tui.screen().contents().contains("64% left"));
    assert!(!tui.screen().contents().contains("synthetic-private"));
    assert_eq!(fs::read_to_string(home.home.join("pending"))?, "checking\n");
    tui.inject_key(&Key::Esc)?;
    tui.wait_for_text_gone("Usage limits", settle)?;
    fs::write(home.home.join("signed-out"), "")?;
    tui.submit_text("/limits")?;
    tui.wait_for_text("signed out · ", settle)?;
    assert!(tui.screen().contents().contains("64% left"));
    Ok(())
}
