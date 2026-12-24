//! First-run setup and a resumed session that runs on its own model.

use std::path::{Path, PathBuf};

use rho_tui_pty::{IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout};

use super::{acp_e2e, claude_e2e::FAKE_CLAUDE};

/// The turn's approval prompt, which names the call the fake Claude asks for.
const APPROVAL: &str = "Claude Code wants to use a tool";

fn write_config_without_model(home: &IsolatedHome) {
    std::fs::write(
        &home.config_path,
        "web_search.mode = \"off\"\n\n[behavior]\npermission_mode = \"supervised\"\ncredential_store = \"file\"\n",
    )
    .unwrap();
}

/// Starts a Claude Code session on `prompt` with no client attached, as
/// `rho run --detach` does, and returns its id.
pub fn start_claude_session(
    home: &IsolatedHome,
    binary: &Path,
    path: &str,
    prompt: &str,
) -> String {
    let started = home
        .command(binary)
        .args(["run", "--detach", "--agent", "claude-cli", prompt])
        .env("RHO_TUI_TEST_MODE", "matrix")
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    String::from_utf8(started.stdout).unwrap().trim().to_owned()
}

// Covers: with no conversation model set up, a resumed session on another
// runtime shows its waiting approval, which the person can answer, rather
// than first-run setup over it; named on the command line or picked.
// Owner: interactive setup and startup.
#[test]
fn setup_leaves_a_resumed_sessions_approval_on_screen() {
    let binary = PathBuf::from(env!("CARGO_BIN_EXE_rho"));
    for picked in [false, true] {
        let home = IsolatedHome::new().unwrap();
        write_config_without_model(&home);
        let fake = FAKE_CLAUDE.install_script(
            &home.path().join("fake-claude"),
            &binary,
            "session_asks.json",
        );
        let path = acp_e2e::path_with_fake(&fake.bin_dir);
        let session = start_claude_session(&home, &binary, &path, "make the file");

        let size = PtySize {
            rows: 32,
            cols: 100,
        };
        let mut plan = RhoLaunchPlan::matrix(&binary, &home, size)
            .with_env("PATH", path)
            .with_arg("--resume");
        if !picked {
            plan = plan.with_arg(session);
        }
        let mut harness = PtyHarness::spawn_named(&plan, "setup_resumed_approval").unwrap();
        if picked {
            harness
                .wait_for_text("→ needs you", WaitTimeout::secs(20, "the list of sessions"))
                .unwrap();
            harness.inject_key(&Key::Enter).unwrap();
        }
        harness
            .wait_for_text(APPROVAL, WaitTimeout::secs(20, "the turn's approval"))
            .unwrap();
        // The conversation it belongs to shows too, which setup would replace.
        harness
            .wait_for_text("make the file", WaitTimeout::secs(10, "the conversation"))
            .unwrap();

        // The key hints show once the prompt takes keys.
        harness
            .wait_for_text("Enter confirm", WaitTimeout::secs(10, "the prompt's keys"))
            .unwrap();
        // Choices stop at the first, "Allow once".
        harness.inject_key(&Key::Up).unwrap();
        harness.inject_key(&Key::Up).unwrap();
        harness.inject_key(&Key::Enter).unwrap();
        // The agent asks this only once its approval is answered.
        harness
            .wait_for_text("Which color?", WaitTimeout::secs(20, "the next question"))
            .unwrap();
        harness.kill().unwrap();
    }
}

// Covers: `--resume` with no saved session to pick still offers setup, which
// Esc leaves for the new session.
// Owner: interactive setup and startup.
#[test]
fn setup_opens_when_resume_has_no_session_to_pick() {
    let home = IsolatedHome::new().unwrap();
    write_config_without_model(&home);
    let size = PtySize {
        rows: 32,
        cols: 100,
    };
    let plan = RhoLaunchPlan::matrix(PathBuf::from(env!("CARGO_BIN_EXE_rho")), &home, size)
        .with_arg("--resume");
    let mut harness = PtyHarness::spawn_named(&plan, "setup_resume_nothing").unwrap();
    harness
        .wait_for_text(
            "Select provider to login",
            WaitTimeout::secs(20, "setup's sign-in step"),
        )
        .unwrap();
    harness.inject_key(&Key::Esc).unwrap();
    harness
        .wait_for_text("Type a message", WaitTimeout::secs(10, "the new session"))
        .unwrap();
    assert_eq!(harness.quit_with_exit_command().unwrap(), 0);
}
