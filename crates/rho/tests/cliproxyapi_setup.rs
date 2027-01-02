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
// confirmed monitor can replace the current one, with its own masked key. A
// refused key keeps the previous endpoint.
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

/// Prints what tells apart why a turn ran on another endpoint than the file
/// names, when the test fails: `config.toml` as it ended, and the daemon's
/// log, which says when it loaded the file and when the session took it.
/// Every key here is a fixture.
struct FailureEvidence<'a> {
    home: &'a IsolatedHome,
    passed: bool,
}

impl Drop for FailureEvidence<'_> {
    fn drop(&mut self) {
        if !self.passed {
            let config = std::fs::read_to_string(&self.home.config_path);
            eprintln!("--- config.toml\n{}", config.unwrap_or_default());
            eprintln!("--- daemon log\n{}", self.home.daemon_log());
        }
    }
}

async fn exercise(reversal: Reversal) -> anyhow::Result<()> {
    let home = IsolatedHome::new()?;
    let mut evidence = FailureEvidence {
        home: &home,
        passed: false,
    };
    std::fs::write(&home.config_path, "behavior.credential_store = 'file'\n")?;
    let mut plan = RhoLaunchPlan::matrix(
        env!("CARGO_BIN_EXE_rho"),
        &home,
        PtySize {
            rows: 48,
            cols: 100,
        },
    )
    .with_env("RHO_FIRST_RUN", "signin")
    .with_env("RHO_LOG", "info,rho_coding_agent=debug");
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
    let activation = home.rho_home().join("state/cliproxyapi-monitor");
    for confirm in [false, true] {
        // Esc goes back to the list with its search.
        if !confirm {
            tui.type_into_field("cliproxyapi")?;
        }
        tui.wait_for_text("CLIProxyAPI", settle)?;
        tui.inject_key(&Key::Enter)?;
        let default = "http://127.0.0.1:8317/v1";
        tui.wait_for_text(default, settle)?;
        for _ in 0..default.len() {
            tui.inject_key(&Key::Backspace)?;
        }
        tui.type_into_field(&base)?;
        tui.inject_key(&Key::Enter)?;
        tui.inject_key(&Key::Right)?;
        tui.wait_for_text("Chat Completions", settle)?;
        tui.inject_key(&Key::Down)?;
        tui.wait_for_text("Optional", settle)?;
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
        tui.resize_and_wait_repaint(8, 100)?;
        tui.wait_for_text("Resize for setup", settle)?;
        tui.resize_and_wait_repaint(48, 100)?;
        tui.wait_for_text("Dedicated management key", settle)?;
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
    tui.inject_key(&Key::Down)?;
    tui.wait_for_text("Saved key", settle)?;
    tui.inject_key(&Key::Esc)?;
    tui.wait_for_text_gone("Saved key", settle)?;
    tui.submit_text("hello original endpoint")?;
    wait_for_completed_reply(&mut tui, /*expected_replies*/ 1, settle)?;
    *first_key.lock().unwrap() = "retired".into();
    let next_key = "fixture-next";
    let second_key = Arc::new(Mutex::new(next_key.into()));
    let second = key_checking_provider::spawn_provider(Arc::clone(&second_key));
    let next = format!("http://{second}/next/v1");
    let previous = std::fs::read_to_string(&home.config_path)?.parse::<toml::Table>()?;
    for attempt in ["fixture-refused", next_key] {
        tui.submit_text("/login cliproxyapi")?;
        tui.wait_for_text(&base, settle)?;
        for _ in 0..base.len() {
            tui.inject_key(&Key::Backspace)?;
        }
        tui.type_into_field(&next)?;
        tui.inject_key(&Key::Enter)?;
        tui.wait_for_text("Chat Completions", settle)?;
        tui.inject_key(&Key::Down)?;
        tui.wait_for_text("Optional", settle)?;
        tui.type_text(attempt)?;
        tui.inject_key(&Key::Enter)?;
        if attempt != next_key {
            tui.wait_for_text("Key was rejected", settle)?;
            tui.inject_key(&Key::Esc)?;
            tui.wait_for_text_gone("Key was rejected", settle)?;
            let kept = std::fs::read_to_string(&home.config_path)?.parse::<toml::Table>()?;
            assert_eq!(kept, previous);
        }
    }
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
        tui.submit_text("/login cliproxyapi")?;
        tui.wait_for_text(&base, settle)?;
        tui.inject_key(&Key::Enter)?;
        tui.wait_for_text("Chat Completions", settle)?;
        tui.inject_key(&Key::Down)?;
        tui.wait_for_text("Saved key", settle)?;
        tui.inject_key(&Key::Enter)?;
        tui.wait_for_text("Optional quota monitoring", settle)?;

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
    tui.inject_key(&Key::Down)?;
    tui.wait_for_text("Optional", settle)?;
    tui.inject_key(&Key::Esc)?;
    tui.wait_for_text_gone("Optional", settle)?;
    assert_eq!(tui.quit_with_exit_command()?, 0);
    let drawn = String::from_utf8_lossy(tui.raw_output());
    assert!(!drawn.contains(KEY));
    assert!(!drawn.contains("DEBUG"), "a log line on the screen");
    assert!(
        drawn.contains("daemon.log"),
        "nothing says where the log is"
    );
    evidence.passed = true;
    Ok(())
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

// Login and logout are refused mid-turn. The replies are
// counted by row, as the session title may say "answered".
fn wait_for_completed_reply(
    tui: &mut PtyHarness,
    expected_replies: usize,
    settle: WaitTimeout,
) -> anyhow::Result<()> {
    tui.wait_for_screen("completed fixture reply", settle, |screen| {
        let contents = screen.contents();
        let replies = contents.lines().filter(|line| line.trim() == "answered");
        replies.count() == expected_replies && screen.turn_ended_after("answered")
    })
}

#[path = "support/scripted_host.rs"]
mod scripted_host;

// Covers: a question arriving mid-key cannot take over the field or lose the login continuation.
// Owner: TUI composer delivery during a turn started by another client.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn question_waits_for_monitor() -> anyhow::Result<()> {
    use rho_protocol::{
        methods::{JobList, SessionPrompt},
        Client, ClientHello, ClientInfo, ContentBlock, JobListParams, PromptAuthor,
        SessionPromptParams,
    };
    use scripted_host::{Reply, ScriptedHost};
    use serde_json::json;
    let host = ScriptedHost::spawn(&["mock-model"], |body| {
        let last = body["messages"].as_array().unwrap().last().unwrap();
        if last["role"] == "user" && last["content"].to_string().contains("parallel prompt") {
            Reply::ToolCall {
                name: "questionnaire",
                arguments: json!({"questions":[{"id":"color","question":"Which color?","choices":["Red","Blue"]}]}),
            }
        } else {
            Reply::Text("answered")
        }
    });
    let table = host
        .provider_table("cliproxyapi")
        .replace("providers.custom.", "providers.");
    let home = IsolatedHome::new()?;
    std::fs::write(
        &home.config_path,
        format!("behavior.credential_store = 'file'\n{table}api = 'chat-completions'\n"),
    )?;
    let mut plan = RhoLaunchPlan::matrix(
        env!("CARGO_BIN_EXE_rho"),
        &home,
        PtySize {
            rows: 48,
            cols: 100,
        },
    )
    .with_arg("--model")
    .with_arg("cliproxyapi/mock-model");
    plan.env.retain(|(key, _)| key != "RHO_TUI_TEST_MODE");
    let mut tui = PtyHarness::spawn_named(&plan, "monitor-question")?;
    let settle = monitor::STEP;
    tui.wait_for_text("mock-model", settle)?;
    tui.submit_text("initial turn")?;
    wait_for_completed_reply(&mut tui, /*expected_replies*/ 1, settle)?;
    tui.submit_text("/login cliproxyapi")?;
    tui.wait_for_text("http://127.0.0.1:", settle)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text("Chat Completions", settle)?;
    tui.inject_key(&Key::Down)?;
    tui.wait_for_text("Optional", settle)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text("Optional quota monitoring", settle)?;
    let proxy = Arc::new(Mutex::new(Proxy::default()));
    proxy.lock().unwrap().files = vec![credential("one")];
    let root = monitor::serve(proxy.clone()).await?;
    preview(&mut tui, &root, settle)?;
    let socket = tokio::net::UnixStream::connect(home.daemon_socket().unwrap()).await?;
    let (client, _events, _) = Client::handshake(
        socket,
        ClientHello::frontend(ClientInfo {
            name: "second".into(),
            version: "test".into(),
        }),
    )
    .await?;
    let jobs = client.request::<JobList>(&JobListParams::default()).await?;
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
    client.request::<SessionPrompt>(&prompt).await?;
    tui.wait_for_text("waiting for input", settle)?;
    tui.wait_for_text("Dedicated management key", settle)?;
    tui.type_text(KEY)?;
    tui.wait_for_text(&"•".repeat(KEY.len()), settle)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text("1 eligible, 0 skipped", settle)?;
    tui.inject_key(&Key::Esc)?;
    tui.wait_for_text("Enter submit", settle)?;
    tui.inject_key(&Key::Enter)?;
    wait_for_completed_reply(&mut tui, /*expected_replies*/ 2, settle)?;
    assert!(!String::from_utf8_lossy(tui.raw_output()).contains(KEY));
    assert!(host.models().iter().all(|model| model == "mock-model"));
    assert_eq!(tui.quit_with_exit_command()?, 0);
    Ok(())
}
