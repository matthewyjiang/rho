#![cfg(unix)]

#[path = "support/key_checking_provider.rs"]
mod key_checking_provider;

use std::sync::{Arc, Mutex};

use rho_tui_pty::{IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout};

// Covers: only a confirmed setup reaches the daemon, with the chosen base and masked key.
// Owner: first-run provider picker and login over a real PTY.
#[test]
fn cliproxyapi_setup() -> anyhow::Result<()> {
    exercise(Reversal::AfterPrompt)?;
    exercise(Reversal::BeforePrompt)
}

#[derive(PartialEq, Eq)]
enum Reversal {
    BeforePrompt,
    AfterPrompt,
}

fn exercise(reversal: Reversal) -> anyhow::Result<()> {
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
    tui.wait_for_text("mock-model", settle)?;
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
    // Wait for the daemon's installed auth, not the earlier queued switch.
    tui.wait_for_text("updated CLIProxyAPI sign-in for the current model", settle)?;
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
    Ok(())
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
