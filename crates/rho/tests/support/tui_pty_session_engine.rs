//! A session on another runtime says what it cannot do.

use std::path::PathBuf;

use rho_tui_pty::{IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout};

use super::{acp_e2e, claude_e2e::FAKE_CLAUDE, setup_resume::start_claude_session};

const WAIT: WaitTimeout = WaitTimeout::secs(20, "the TUI's answer");
/// Shift+Tab, as a terminal without the kitty keyboard protocol sends it.
const SHIFT_TAB: &[u8] = b"\x1b[Z";

// Covers: a session on Claude Code offers no command its runtime can't run,
// answers one typed in full, a key, and a change the daemon refuses with the
// daemon's reason, without the protocol's method or code, and `/info`
// does not call it metered and shows no reasoning level.
// Owner: interactive commands of a session on another runtime.
#[test]
fn a_session_on_another_runtime_says_what_it_cannot_do() {
    let binary = PathBuf::from(env!("CARGO_BIN_EXE_rho"));
    let home = IsolatedHome::new().unwrap();
    let fake = FAKE_CLAUDE.install_script(
        &home.path().join("fake-claude"),
        &binary,
        "session_replies.json",
    );
    let path = acp_e2e::path_with_fake(&fake.bin_dir);
    let session = start_claude_session(&home, &binary, &path, "hello claude");
    let size = PtySize {
        rows: 40,
        cols: 120,
    };
    let plan = RhoLaunchPlan::matrix(&binary, &home, size)
        .with_env("PATH", path)
        .with_arg("--resume")
        .with_arg(session);
    let mut tui = PtyHarness::spawn_named(&plan, "session_engine").unwrap();
    tui.wait_for_text("rho-claude-replies-first", WAIT).unwrap();
    let start = tui.screen().contents();
    assert!(
        start.contains("Cycle pinned models") && !start.contains("Cycle reasoning level"),
        "the hints offer a reasoning level:\n{start}"
    );

    tui.type_text("/h").unwrap();
    tui.wait_for_text("/help", WAIT).unwrap();
    let palette = tui.screen().contents();
    for hidden in ["/hooks", "/handoff"] {
        assert!(!palette.contains(hidden), "{hidden} is offered:\n{palette}");
    }
    clear_composer(&mut tui, "/h");

    for (command, reason) in [
        ("/hooks", "hooks don't run inside Claude Code"),
        ("/compact", "Claude Code compacts its own context"),
    ] {
        tui.submit_text(command).unwrap();
        tui.wait_for_text(reason, WAIT).unwrap();
        // What was not sent stays to be edited.
        clear_composer(&mut tui, command);
    }
    // The daemon's refusal of the output as context.
    tui.submit_text("!true").unwrap();
    tui.wait_for_text("Claude Code reads only what its prompts say", WAIT)
        .unwrap();
    tui.inject_bytes(SHIFT_TAB).unwrap();
    tui.wait_for_text("sets its model's reasoning itself", WAIT)
        .unwrap();
    let screen = tui.screen().contents();
    for protocol in ["rho/session", "(code"] {
        assert!(!screen.contains(protocol), "{protocol} shows:\n{screen}");
    }

    tui.submit_text("/info").unwrap();
    tui.wait_for_text("Claude Code subscription", WAIT).unwrap();
    let info = tui.screen().contents();
    assert!(!info.contains("Reasoning"), "a level shows:\n{info}");
    tui.inject_key(&Key::Esc).unwrap();
    assert_eq!(tui.quit_with_exit_command().unwrap(), 0);
}

// Covers: the list of sessions answers a command of the agent's, which can't
// wait behind its running turn, with the daemon's reason, without the
// protocol's method or code, and keeps the text; a rename, which any session
// takes, still works.
// Owner: the list of sessions, for a session on another runtime.
#[test]
fn the_list_says_what_a_session_on_another_runtime_cannot_do() {
    let binary = PathBuf::from(env!("CARGO_BIN_EXE_rho"));
    let home = IsolatedHome::new().unwrap();
    let fake = FAKE_CLAUDE.install_script(
        &home.path().join("fake-claude"),
        &binary,
        "session_commands_held.json",
    );
    let path = acp_e2e::path_with_fake(&fake.bin_dir);
    let session = start_claude_session(&home, &binary, &path, "hello claude");
    let size = PtySize {
        rows: 40,
        cols: 140,
    };
    let plan = RhoLaunchPlan::matrix(&binary, &home, size)
        .with_env("PATH", path)
        .with_arg("--resume")
        .with_arg(session);
    let mut tui = PtyHarness::spawn_named(&plan, "session_engine_list").unwrap();
    tui.wait_for_text("rho-claude-commands-first", WAIT)
        .unwrap();
    // The turn hangs until it is stopped.
    tui.submit_text("hold on").unwrap();
    tui.inject_key(&Key::Ctrl('t')).unwrap();
    tui.wait_for_text("Working", WAIT).unwrap();
    tui.inject_key(&Key::Tab).unwrap();
    tui.wait_for_text("m send message", WAIT).unwrap();
    tui.type_text("m").unwrap();
    tui.wait_for_text("Enter send", WAIT).unwrap();
    tui.submit_text("/compact please").unwrap();
    tui.wait_for_screen("the daemon's refusal in the list", WAIT, |screen| {
        screen
            .rows_text()
            .iter()
            .filter_map(|row| row.split_once('│').map(|(list, _)| list.trim()))
            .collect::<Vec<_>>()
            .join(" ")
            .contains("already has a turn in progress")
    })
    .unwrap();
    let screen = tui.screen().contents();
    for protocol in ["rho/session", "(code"] {
        assert!(!screen.contains(protocol), "{protocol} shows:\n{screen}");
    }
    tui.type_text("m").unwrap();
    tui.wait_for_text("/compact please", WAIT).unwrap();
    tui.inject_key(&Key::Esc).unwrap();
    tui.wait_for_text("m send message", WAIT).unwrap();
    tui.type_text("r").unwrap();
    tui.wait_for_text("Enter save title", WAIT).unwrap();
    tui.inject_key(&Key::Home).unwrap();
    tui.type_into_field("renamed:").unwrap();
    tui.inject_key(&Key::Enter).unwrap();
    tui.wait_for_screen("the new title in the list", WAIT, |screen| {
        let screen = screen.contents();
        screen.contains("renamed:") && !screen.contains("Enter save title")
    })
    .unwrap();

    tui.type_text("s").unwrap();
    tui.wait_for_text("Enter stop", WAIT).unwrap();
    tui.inject_key(&Key::Enter).unwrap();
    // Out of the letters, then out of the list.
    tui.inject_key(&Key::Esc).unwrap();
    tui.wait_for_text("Tab more actions", WAIT).unwrap();
    tui.inject_key(&Key::Ctrl('t')).unwrap();
    // The closed list leaves what was not sent in the message box.
    tui.wait_for_text("> /compact please", WAIT).unwrap();
    clear_composer(&mut tui, "/compact please");
    assert_eq!(tui.quit_with_exit_command().unwrap(), 0);
}

// Covers: a name rho's own command can't serve in a session on Claude Code is
// the agent's once it named it: the palette offers `/compact` and `/context`,
// with readable descriptions at 80 columns beside a command of a long hint;
// Enter sends one as typed, and one typed while a turn runs waits for its end
// rather than go into it.
// Owner: interactive commands of a session on another runtime.
#[test]
fn a_session_on_another_runtime_runs_its_agents_commands() {
    let binary = PathBuf::from(env!("CARGO_BIN_EXE_rho"));
    let home = IsolatedHome::new().unwrap();
    let fake = FAKE_CLAUDE.install_script(
        &home.path().join("fake-claude"),
        &binary,
        "session_commands_held.json",
    );
    let path = acp_e2e::path_with_fake(&fake.bin_dir);
    let session = start_claude_session(&home, &binary, &path, "hello claude");
    let size = PtySize { rows: 40, cols: 80 };
    let plan = RhoLaunchPlan::matrix(&binary, &home, size)
        .with_env("PATH", path)
        .with_arg("--resume")
        .with_arg(session);
    let mut tui = PtyHarness::spawn_named(&plan, "session_engine_commands").unwrap();
    tui.wait_for_text("rho-claude-commands-first", WAIT)
        .unwrap();

    // `/code-review`'s long hint is cut, not every row's description.
    tui.type_text("/co").unwrap();
    for shown in [
        "/compact <instructions>",
        "/code-review [low|medium",
        "Review the current diff",
        "open configuration picker",
    ] {
        tui.wait_for_text(shown, WAIT).unwrap();
    }
    tui.type_text("ntext").unwrap();
    tui.wait_for_text("Show current context usage", WAIT)
        .unwrap();
    tui.wait_for_screen("the typed command", WAIT, |screen| {
        let screen = screen.contents();
        screen.lines().any(|line| line.trim() == "> /context")
    })
    .unwrap();
    tui.settle_plain_text_input();
    tui.inject_key(&Key::Enter).unwrap();
    // The turn hangs until the test ends.
    tui.wait_for_screen("the agent to take the command", WAIT, |_| {
        prompts(&fake).len() == 2
    })
    .unwrap();
    tui.submit_text("/compact").unwrap();
    tui.wait_for_text("Wait for the agent to finish, then send /compact.", WAIT)
        .unwrap();
    tui.inject_key(&Key::Ctrl('c')).unwrap();
    tui.wait_for_text("input cleared", WAIT).unwrap();
    assert_eq!(tui.quit_with_exit_command().unwrap(), 0);

    assert_eq!(prompts(&fake), ["hello claude", "/context"]);
}

/// The first text of each prompt the scripted agent heard.
fn prompts(agent: &acp_e2e::FakeAcpPaths) -> Vec<String> {
    agent
        .journal()
        .iter()
        .filter(|entry| entry["request"]["method"] == "session/prompt")
        .filter_map(|entry| {
            let text = &entry["request"]["params"]["prompt"][0]["text"];
            text.as_str().map(str::to_owned)
        })
        .collect()
}

fn clear_composer(tui: &mut PtyHarness, typed: &str) {
    for _ in typed.chars() {
        tui.inject_key(&Key::Backspace).unwrap();
    }
    tui.wait_for_text("Type a message", WAIT).unwrap();
}
