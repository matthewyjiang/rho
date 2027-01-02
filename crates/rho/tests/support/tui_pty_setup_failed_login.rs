//! Sign-ins that fail, in first-run setup, which covers the transcript, and
//! over a host that already works.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use rho_tui_pty::{IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout};

use super::key_checking_provider;

const STEP: WaitTimeout = WaitTimeout::secs(20, "setup step");
const PROVIDERS: &str = "Select provider to login";

/// Types `text` in the open picker or field and presses Enter.
fn enter(tui: &mut PtyHarness, text: &str, next: &str) {
    tui.type_into_field(text).unwrap();
    tui.inject_key(&Key::Enter).unwrap();
    tui.wait_for_text(next, STEP).unwrap();
}

/// Waits for `reason` over the provider list, which takes keys again.
fn wait_for_failure(tui: &mut PtyHarness, reason: &str) {
    tui.wait_for_text(reason, STEP).unwrap();
    tui.wait_for_text(PROVIDERS, STEP).unwrap();
}

fn erase(tui: &mut PtyHarness, text: &str) {
    for _ in text.chars() {
        tui.inject_key(&Key::Backspace).unwrap();
    }
}

// Covers: a sign-in that fails in setup says why and returns to the provider
// list, on the smallest usual terminals too, whichever way it signs in; a
// refused key keeps its field open and leaves no provider in config.toml, and
// the right key then finishes the step (#2732).
// Owner: interactive setup and login lifecycle.
#[test]
fn a_failed_sign_in_in_setup_says_why_and_can_be_tried_again() {
    const KEY: &str = "right-key";
    let address = key_checking_provider::spawn_provider(Arc::new(Mutex::new(KEY.to_owned())));
    let home = IsolatedHome::new().unwrap();
    std::fs::write(
        &home.config_path,
        "web_search.mode = \"off\"\n\n[behavior]\ncredential_store = \"file\"\n",
    )
    .unwrap();
    let original = std::fs::read_to_string(&home.config_path).unwrap();
    let plan = RhoLaunchPlan::matrix(
        PathBuf::from(env!("CARGO_BIN_EXE_rho")),
        &home,
        PtySize { rows: 24, cols: 80 },
    )
    // No Claude Code adapter, and no browser to open.
    .with_env("PATH", "/usr/bin:/bin")
    .with_env("SSH_CONNECTION", "127.0.0.1 1 127.0.0.1 2");
    let mut tui = PtyHarness::spawn_named(&plan, "setup_failed_login").unwrap();
    tui.wait_for_text(PROVIDERS, STEP).unwrap();

    // Enter on a search without a match, which can still be edited.
    enter(&mut tui, "zzz", "no matches");
    tui.type_into_field("q").unwrap();
    tui.assert_screen_contains("> zzzq").unwrap();
    erase(&mut tui, "zzzq");

    // An external program that is not installed.
    enter(&mut tui, "claude", "Select Anthropic login method");
    enter(&mut tui, "claude", "Hand the terminal to Claude Code?");
    tui.inject_key(&Key::Char('2')).unwrap();
    wait_for_failure(&mut tui, "claude code login failed");

    // One that fails before its method picker closes.
    enter(&mut tui, "antigravity", "Select Google login method");
    enter(&mut tui, "antigravity", "could not log in to antigravity");
    tui.wait_for_text(PROVIDERS, STEP).unwrap();

    // A device code, which the offline provider never gives.
    enter(&mut tui, "openai", "Select OpenAI login method");
    enter(&mut tui, "OAuth", "Select Codex login flow");
    tui.resize_and_wait_repaint(24, 60).unwrap();
    tui.type_into_field("device").unwrap();
    tui.inject_key(&Key::Enter).unwrap();
    wait_for_failure(&mut tui, "Codex login failed");

    // A custom provider: a wrong name, then a wrong key.
    enter(&mut tui, "Custom server", "Add custom server");
    tui.type_into_field("my host").unwrap();
    for _ in 0..4 {
        tui.inject_key(&Key::Down).unwrap();
    }
    tui.inject_key(&Key::Enter).unwrap();
    tui.wait_for_text("Start with a lowercase", STEP).unwrap();
    tui.assert_screen_contains("my host").unwrap();
    erase(&mut tui, "my host");
    enter(&mut tui, "lab", "→ Address");
    erase(&mut tui, "http://127.0.0.1:8000/v1");
    enter(&mut tui, &format!("http://{address}/v1"), "API key");
    tui.inject_key(&Key::Down).unwrap();
    tui.type_text("wrong").unwrap();
    tui.inject_key(&Key::Enter).unwrap();
    tui.wait_for_text("Key was rejected", STEP).unwrap();
    tui.wait_for_text(&"•".repeat("wrong".len()), STEP).unwrap();
    assert_eq!(
        std::fs::read_to_string(&home.config_path).unwrap(),
        original
    );

    erase(&mut tui, "wrong");
    tui.type_text(KEY).unwrap();
    tui.inject_key(&Key::Enter).unwrap();
    tui.wait_for_text("mock-model", STEP).unwrap();
    let saved = std::fs::read_to_string(&home.config_path).unwrap();
    let saved = saved.parse::<toml::Table>().unwrap();
    assert_eq!(
        saved["providers"]["custom"]["lab"]["base_url"].as_str(),
        Some(format!("http://{address}/v1").as_str())
    );

    // Esc does what the picker says.
    tui.wait_for_text("Esc skip setup", STEP).unwrap();
    tui.inject_key(&Key::Esc).unwrap();
    tui.wait_for_text("Type a message", STEP).unwrap();
    assert_eq!(tui.quit_with_exit_command().unwrap(), 0);
}

// Covers: choosing the credential store during setup must not invalidate the
// first model save, even when login also writes a custom provider.
// Owner: interactive setup and login lifecycle.
#[test]
fn first_launch_saves_the_model_after_choosing_a_store() {
    let address = key_checking_provider::spawn_provider(Arc::new(Mutex::new("right-key".into())));
    let home = IsolatedHome::new().unwrap();
    std::fs::write(&home.config_path, "web_search.mode = \"off\"\n").unwrap();
    let plan = RhoLaunchPlan::matrix(
        PathBuf::from(env!("CARGO_BIN_EXE_rho")),
        &home,
        PtySize {
            rows: 28,
            cols: 100,
        },
    );
    let mut tui = PtyHarness::spawn_named(&plan, "setup_store_and_model").unwrap();
    tui.wait_for_text(PROVIDERS, STEP).unwrap();
    enter(&mut tui, "Custom server", "Add custom server");
    enter(&mut tui, "lab", "→ Address");
    erase(&mut tui, "http://127.0.0.1:8000/v1");
    enter(&mut tui, &format!("http://{address}/v1"), "API key");
    tui.inject_key(&Key::Down).unwrap();
    tui.type_text("right-key").unwrap();
    tui.inject_key(&Key::Enter).unwrap();
    tui.wait_for_screen("store choice", STEP, |screen| {
        let text = screen.contents();
        text.contains("Local file") || text.contains("Save keys in a file")
    })
    .unwrap();
    if tui.screen().contents().contains("Save keys in a file") {
        tui.assert_screen_contains("Try password store again")
            .unwrap();
        tui.assert_screen_contains("aren't encrypted").unwrap();
        tui.inject_key(&Key::Down).unwrap();
        tui.inject_key(&Key::Enter).unwrap();
    } else {
        tui.inject_key(&Key::Char('f')).unwrap();
    }
    tui.wait_for_text("→ Save and connect", STEP).unwrap();
    tui.inject_key(&Key::Enter).unwrap();
    tui.wait_for_text("mock-model", STEP).unwrap();
    tui.inject_key(&Key::Enter).unwrap();
    tui.wait_for_text("Type a message", STEP).unwrap();

    let config = || {
        std::fs::read_to_string(&home.config_path)
            .ok()?
            .parse::<toml::Table>()
            .ok()
    };
    tui.wait_for_screen("saved conversation model", STEP, |_| {
        config().is_some_and(|saved| saved.contains_key("model"))
    })
    .unwrap();
    let saved = config().unwrap();
    assert_eq!(saved["model"]["provider"].as_str(), Some("lab"));
    assert_eq!(saved["model"]["model"].as_str(), Some("mock-model"));
    assert_eq!(tui.quit_with_exit_command().unwrap(), 0);
}

// Covers: moving a host already signed in to onto an address that refuses
// the key puts back the address it had, for Ollama and for a custom host.
// Owner: interactive login lifecycle.
#[test]
fn a_refused_key_puts_back_the_address_a_host_had() {
    let address =
        key_checking_provider::spawn_provider(Arc::new(Mutex::new("right-key".to_owned())));
    for (host, table) in [
        ("ollama", "providers.ollama"),
        ("lab", "providers.custom.lab"),
    ] {
        let old = "http://127.0.0.1:9/v1";
        let home = IsolatedHome::new().unwrap();
        let config = std::fs::read_to_string(&home.config_path).unwrap()
            + &format!("\n[{table}]\nbase_url = \"{old}\"\n");
        std::fs::write(&home.config_path, &config).unwrap();
        let plan = RhoLaunchPlan::matrix(
            PathBuf::from(env!("CARGO_BIN_EXE_rho")),
            &home,
            PtySize {
                rows: 28,
                cols: 100,
            },
        );
        let mut tui = PtyHarness::spawn_named(&plan, "refused_key_existing_host").unwrap();
        tui.wait_for_text("gpt-5.5", STEP).unwrap();
        let shown = if host == "ollama" {
            tui.submit_text("/login ollama").unwrap();
            old
        } else {
            tui.submit_text("/login").unwrap();
            tui.wait_for_text(PROVIDERS, STEP).unwrap();
            enter(&mut tui, "Custom server", "Add custom server");
            enter(&mut tui, host, "→ Address");
            old
        };
        tui.wait_for_text(shown, STEP).unwrap();
        erase(&mut tui, shown);
        enter(&mut tui, &format!("http://{address}/v1"), "API key");
        if host != "ollama" {
            tui.inject_key(&Key::Down).unwrap();
        }
        tui.type_text("wrong").unwrap();
        tui.inject_key(&Key::Enter).unwrap();
        tui.wait_for_text("Key was rejected", STEP).unwrap();
        assert_eq!(
            std::fs::read_to_string(&home.config_path).unwrap(),
            config,
            "{host}"
        );
        tui.inject_key(&Key::Esc).unwrap();
        tui.wait_for_text_gone("API key", STEP).unwrap();
        tui.quit_with_ctrl_c().unwrap();
    }
}

// Covers: without list access a saved key must still lead to the exact model
// the user names, not another login or an automatic catalog choice.
// Owner: terminal first-run model selection; the PTY proxy refuses discovery.
#[test]
fn setup_accepts_a_manual_model_when_discovery_is_offline() {
    let home = IsolatedHome::new().unwrap();
    std::fs::write(
        &home.config_path,
        "web_search.mode = \"off\"\n[behavior]\ncredential_store = \"file\"\n",
    )
    .unwrap();
    let mut plan = RhoLaunchPlan::matrix(
        PathBuf::from(env!("CARGO_BIN_EXE_rho")),
        &home,
        PtySize { rows: 16, cols: 44 },
    );
    // Matrix mode seeds a fresh OpenAI catalog, which must reject an unlisted name.
    plan.env.retain(|(key, _)| key != "RHO_TUI_TEST_MODE");
    let mut tui = PtyHarness::spawn_named(&plan, "setup_manual_model").unwrap();
    tui.wait_for_text(PROVIDERS, STEP).unwrap();
    enter(&mut tui, "openai", "Select OpenAI login method");
    enter(&mut tui, "API key", "Save and connect");
    tui.type_text("offline-key").unwrap();
    tui.inject_key(&Key::Enter).unwrap();
    tui.wait_for_text("Save anyway", STEP).unwrap();
    enter(&mut tui, "private-model", "Type a message");
    tui.wait_for_text("private-model", STEP).unwrap();
    let saved = std::fs::read_to_string(&home.config_path)
        .unwrap()
        .parse::<toml::Table>()
        .unwrap();
    assert_eq!(saved["model"]["provider"].as_str(), Some("openai"));
    assert_eq!(saved["model"]["model"].as_str(), Some("private-model"));
    assert_eq!(tui.quit_with_exit_command().unwrap(), 0);
}
