#![cfg(unix)]

#[path = "support/key_checking_provider.rs"]
mod key_checking_provider;

#[path = "support/proxy_monitor.rs"]
#[expect(
    dead_code,
    reason = "the wizard needs only the HTTP fixture, not the CLI driver"
)]
mod monitor;

use std::sync::{Arc, Mutex};

use monitor::{credential, Proxy, KEY};
use rho_tui_pty::{IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout};

// Covers: inference survives optional monitoring; only a tested and explicitly
// confirmed monitor can replace the current one, with its own masked key.
// Owner: first-run provider picker and login over a real PTY.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cliproxyapi_setup() -> anyhow::Result<()> {
    exercise(Reversal::BeforePrompt).await?;
    exercise(Reversal::AfterPrompt).await
}

#[derive(PartialEq, Eq)]
enum Reversal {
    BeforePrompt,
    AfterPrompt,
}

async fn exercise(reversal: Reversal) -> anyhow::Result<()> {
    let home = IsolatedHome::new()?;
    std::fs::write(&home.config_path, "behavior.credential_store = 'file'\n")?;
    let mut plan = RhoLaunchPlan::matrix(
        env!("CARGO_BIN_EXE_rho"),
        &home,
        PtySize {
            rows: 48,
            cols: 100,
        },
    )
    .with_env("RHO_FIRST_RUN", "signin");
    plan.env.retain(|(key, _)| key != "RHO_TUI_TEST_MODE");
    let mut tui = PtyHarness::spawn_named(&plan, "cliproxyapi_setup")?;
    let settle = WaitTimeout::secs(10, "login step");
    tui.wait_for_text("Select provider to login", WaitTimeout::secs(20, "startup"))?;
    let original = std::fs::read(&home.config_path)?;
    let key = "fixture-key";
    let first_key = Arc::new(Mutex::new(key.into()));
    let address = key_checking_provider::spawn_provider(Arc::clone(&first_key));
    let base = format!("http://{address}/team/v1");
    let proxy = Arc::new(Mutex::new(Proxy::default()));
    let root = monitor::serve(proxy.clone()).await?;
    let activation = home.rho_home().join("cliproxyapi-monitor");
    for confirm in [false, true] {
        tui.type_into_field("cliproxyapi")?;
        tui.wait_for_text("CLIProxyAPI", settle)?;
        tui.inject_key(&Key::Enter)?;
        let default = "http://127.0.0.1:8317/v1";
        tui.wait_for_text(default, settle)?;
        for _ in 0..default.len() {
            tui.inject_key(&Key::Backspace)?;
        }
        tui.type_into_field(&base)?;
        tui.inject_key(&Key::Enter)?;
        tui.wait_for_text("Chat Completions", settle)?;
        tui.inject_key(&Key::Down)?;
        tui.inject_key(&Key::Enter)?;
        tui.wait_for_text("blank: no key", settle)?;
        tui.type_text(key)?;
        tui.wait_for_text(&"•".repeat(key.len()), settle)?;
        assert!(!tui.screen().contents().contains(key));
        if confirm {
            tui.inject_key(&Key::Enter)?;
        } else {
            tui.inject_key(&Key::Esc)?;
            tui.wait_for_text("Select provider to login", settle)?;
            assert_eq!(std::fs::read(&home.config_path)?, original);
        }
    }
    tui.wait_for_text("Optional quota monitoring", settle)?;
    if reversal == Reversal::AfterPrompt {
        preview(&mut tui, &root, settle)?;
        assert!(proxy.lock().unwrap().calls.is_empty());
        test_key(&mut tui, "wrong-management", settle)?;
        tui.wait_for_text("Key denied", settle)?;
        tui.inject_key(&Key::Enter)?;
        tui.wait_for_text("Optional quota monitoring", settle)?;
        preview(&mut tui, &root, settle)?;
        let mut skipped = credential("unavailable");
        skipped["supports_quota"] = false.into();
        proxy.lock().unwrap().files = vec![credential("one"), skipped];
        test_key(&mut tui, KEY, settle)?;
        tui.wait_for_text("1 eligible, 1 skipped", settle)?;
        assert!(!activation.exists());
        tui.type_text("e")?;
        tui.wait_for_text("Quota monitoring enabled", settle)?;
        assert_eq!(proxy.lock().unwrap().calls, ["wrong credential", "list"]);
        assert!(activation.exists());
        tui.inject_key(&Key::Esc)?;
        tui.wait_for_text("mock-model", settle)?;
    } else {
        // Don't answer the inventory request until the model picker proves
        // that Esc released the composer without waiting for the service.
        let slow = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = format!("http://{}/v8/management", slow.local_addr()?);
        preview(&mut tui, &address, settle)?;
        test_key(&mut tui, KEY, settle)?;
        tui.wait_for_text("Checking account coverage", settle)?;
        let (socket, _) = tokio::time::timeout(settle.duration, slow.accept()).await??;
        tui.inject_key(&Key::Esc)?;
        tui.wait_for_text("mock-model", settle)?;
        drop(socket);
    }
    let saved = std::fs::read_to_string(&home.config_path)?;
    assert!(!saved.contains(key));
    let config = saved.parse::<toml::Table>()?;
    assert_eq!(
        config["providers"]["cliproxyapi"]["base_url"].as_str(),
        Some(base.as_str())
    );
    assert_eq!(
        config["providers"]["cliproxyapi"]["api"].as_str(),
        Some("chat-completions")
    );
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text_gone("Choose a model", settle)?;
    tui.submit_text("/login cliproxyapi")?;
    tui.wait_for_text(&base, settle)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text("Chat Completions", settle)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text("blank: keep current key", settle)?;
    tui.inject_key(&Key::Esc)?;
    tui.wait_for_text_gone("blank: keep current key", settle)?;
    tui.submit_text("hello original endpoint")?;
    wait_for_completed_reply(&mut tui, /*expected_replies*/ 1, settle)?;
    *first_key.lock().unwrap() = "retired".into();
    let next_key = "fixture-next";
    let second_key = Arc::new(Mutex::new(next_key.into()));
    let second = key_checking_provider::spawn_provider(Arc::clone(&second_key));
    let next = format!("http://{second}/next/v1");
    tui.submit_text("/login cliproxyapi")?;
    tui.wait_for_text(&base, settle)?;
    for _ in 0..base.len() {
        tui.inject_key(&Key::Backspace)?;
    }
    tui.type_into_field(&next)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text("Chat Completions", settle)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text("blank: no key", settle)?;
    tui.type_text(next_key)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text("Optional quota monitoring", settle)?;
    let active = std::fs::read(&activation).ok();
    if reversal == Reversal::AfterPrompt {
        tui.wait_for_text("another setup", settle)?;
        proxy.lock().unwrap().files = vec![credential("two")];
        preview(&mut tui, &root, settle)?;
        test_key(&mut tui, KEY, settle)?;
        tui.wait_for_text("1 eligible, 0 skipped", settle)?;
    }
    tui.inject_key(&Key::Esc)?;
    // Wait for the daemon's installed auth, not the earlier queued switch.
    tui.wait_for_text("updated CLIProxyAPI sign-in for the current model", settle)?;
    assert_eq!(std::fs::read(&activation).ok(), active);
    if reversal == Reversal::AfterPrompt {
        tui.submit_text("hello new endpoint")?;
        wait_for_completed_reply(&mut tui, /*expected_replies*/ 2, settle)?;
    }
    *second_key.lock().unwrap() = "retired".into();
    *first_key.lock().unwrap() = key.into();
    let current = std::fs::read_to_string(&home.config_path)?;
    assert!(current.contains(&next));
    std::fs::write(&home.config_path, current.replace(&next, &base))?;
    tui.submit_text("hello after file edit")?;
    let expected_replies = match reversal {
        Reversal::AfterPrompt => 3,
        Reversal::BeforePrompt => 2,
    };
    wait_for_completed_reply(&mut tui, expected_replies, settle)?;
    if reversal == Reversal::AfterPrompt {
        tui.submit_text("/limits")?;
        tui.wait_for_text("64% left", settle)?;
        assert_eq!(
            proxy.lock().unwrap().calls,
            ["wrong credential", "list", "list", "list", "two"]
        );
        tui.inject_key(&Key::Esc)?;
        tui.wait_for_text_gone("Usage limits", settle)?;
    } else {
        assert!(!activation.exists());
        assert!(proxy.lock().unwrap().calls.is_empty());
    }
    tui.submit_text("/login cliproxyapi")?;
    tui.wait_for_text(&base, settle)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text("Chat Completions", settle)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text("blank: keep current key", settle)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text("Optional quota monitoring", settle)?;
    if reversal == Reversal::AfterPrompt {
        preview(&mut tui, &root, settle)?;
        concurrent_turn(&mut tui, &home, &first_key, settle).await?;
    } else {
        std::fs::write(&home.config_path, &current)?;
        tui.inject_key(&Key::Esc)?;
        tui.wait_for_text("inference profile changed", settle)?;
        std::fs::write(&home.config_path, current.replace(&next, &base))?;
    }
    tui.submit_text("/logout cliproxyapi")?;
    tui.wait_for_text("deleted stored credentials for cliproxyapi", settle)?;
    tui.submit_text("/login cliproxyapi")?;
    tui.wait_for_text(&base, settle)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text("Chat Completions", settle)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text("blank: no key", settle)?;
    tui.inject_key(&Key::Esc)?;
    tui.wait_for_text_gone("blank: no key", settle)?;
    assert_eq!(tui.quit_with_exit_command()?, 0);
    assert!(!String::from_utf8_lossy(tui.raw_output()).contains(KEY));
    Ok(())
}

async fn concurrent_turn(
    tui: &mut PtyHarness,
    home: &IsolatedHome,
    key: &Mutex<String>,
    settle: WaitTimeout,
) -> anyhow::Result<()> {
    use rho_protocol::{
        methods::{JobList, SessionPrompt},
        Client, ClientHello, ClientInfo, ContentBlock, JobListParams, PromptAuthor,
        SessionPromptParams,
    };
    let socket = tokio::net::UnixStream::connect(home.daemon_socket().unwrap()).await?;
    let (client, _events, _) = Client::handshake(
        socket,
        ClientHello::frontend(ClientInfo {
            name: "second".into(),
            version: "test".into(),
        }),
    )
    .await?;
    let jobs = client.request::<JobList>(&JobListParams {}).await?;
    let session = jobs.jobs.into_iter().find_map(|job| job.session).unwrap();
    let prompt = SessionPromptParams {
        session,
        author: PromptAuthor::Person,
        content: vec![ContentBlock::Text {
            text: "parallel prompt".into(),
        }],
        timeout_ms: None,
        environment: Default::default(),
        idempotency_key: None,
        grant: None,
    };
    let turn = {
        // Block the synthetic inference response while the attached TUI handles typing.
        let _hold = key.lock().unwrap();
        let turn = tokio::spawn(async move { client.request::<SessionPrompt>(&prompt).await });
        tui.wait_for_text("parallel prompt", settle)?;
        tui.type_text(KEY)?;
        tui.wait_for_text(&"•".repeat(KEY.len()), settle)?;
        tui.inject_key(&Key::Enter)?;
        tui.wait_for_text("1 eligible, 0 skipped", settle)?;
        tui.inject_key(&Key::Esc)?;
        tui.wait_for_text_gone("1 eligible, 0 skipped", settle)?;
        turn
    };
    turn.await??;
    wait_for_completed_reply(tui, /*expected_replies*/ 4, settle)
}

fn preview(tui: &mut PtyHarness, root: &str, settle: WaitTimeout) -> anyhow::Result<()> {
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text("Dashboard or management URL", settle)?;
    tui.type_into_field(&root.replace("v8/management", "management.html#/quota"))?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text(root, settle)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text("Dedicated management key", settle)
}

fn test_key(tui: &mut PtyHarness, key: &str, settle: WaitTimeout) -> anyhow::Result<()> {
    tui.paste(key)?;
    tui.wait_for_text(&"•".repeat(key.len()), settle)?;
    tui.inject_key(&Key::Enter)
}

// Login and logout are refused mid-turn. Only the footer after the latest
// reply counts, even when the session title also says "answered".
fn wait_for_completed_reply(
    tui: &mut PtyHarness,
    expected_replies: usize,
    settle: WaitTimeout,
) -> anyhow::Result<()> {
    tui.wait_for_screen("completed fixture reply", settle, |screen| {
        let mut replies = 0;
        let mut finished = false;
        for line in screen.contents().lines().map(str::trim) {
            if line == "answered" {
                replies += 1;
                finished = false;
            } else if line.starts_with("Worked for ") {
                finished = true;
            }
        }
        replies == expected_replies && finished
    })
}
