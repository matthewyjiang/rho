//! `/hooks` opens a single-pane overlay with the resolved spawn contract.
//!
//! Trusting a workspace means trusting the programs listed here, so the argv,
//! working directory, and timeout a hook will actually run with have to reach
//! the screen. That contract belongs in the overlay, not a transcript notice
//! that stays after dismiss. `/hooks` also reloads a hooks file edited during
//! the session, which reading the session's hooks report alone never does.
//! A hook that failed shows why there, the only place an observing hook's
//! failure shows.

use std::{fs, time::Instant};

use anyhow::{Context, Result};

use crate::{
    env::IsolatedHome,
    harness::PtyHarness,
    keys::Key,
    pty::PtySize,
    scenario::{Scenario, Step},
};

use super::{SETTLE, STARTUP, STREAM, TURN_IDLE};

pub(super) const HOOKS_CONTRACT_SCENARIO: Scenario = Scenario::new(
    "hooks_contract",
    "Open the hooks overlay and show the resolved spawn contract",
    PtySize {
        rows: 32,
        cols: 140,
    },
    HOOKS_CONTRACT_STEPS,
    /* smoke */ false,
)
.with_setup(setup_hooks);

const HOOKS_CONTRACT_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("show_contract"),
    Step::SubmitText("/hooks"),
    // The hook ID, its resolved argv, and its timeout are the three facts a
    // user needs before granting trust.
    Step::WaitText {
        text: "user:deny-force-push",
        timeout: SETTLE,
    },
    Step::WaitText {
        text: "deny-force-push.sh",
        timeout: SETTLE,
    },
    Step::WaitText {
        text: "2s",
        timeout: SETTLE,
    },
    Step::Custom(assert_hooks_overlay_is_single_pane),
    Step::Phase("dismiss"),
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "user:deny-force-push",
        timeout: SETTLE,
    },
    Step::Custom(assert_hooks_overlay_dismissed),
    Step::Phase("reload_edited"),
    // The user edits the hooks file mid-session; `/hooks` loads it, so the
    // overlay lists the new timeout as what runs, with no stale or pending
    // copy of the hook beside it.
    Step::SubmitText(
        "!!f=\"$HOME/.rho/hooks.toml\"; sed 's/^timeout = .*/timeout = \"1500ms\"/' \"$f\" > \"$f.new\" && mv \"$f.new\" \"$f\" && printf hooks-%s edited",
    ),
    Step::WaitText {
        text: "hooks-edited",
        timeout: SETTLE,
    },
    Step::SubmitText("/hooks"),
    Step::WaitText {
        text: "user:deny-force-push",
        timeout: SETTLE,
    },
    Step::Custom(assert_edited_hook_reloaded),
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "user:deny-force-push",
        timeout: SETTLE,
    },
    Step::ExitCommand,
];

pub(super) const HOOK_FAILURE_SCENARIO: Scenario = Scenario::new(
    "hook_failure",
    "Show a hook's latest failure in the hooks overlay, and that it ran since",
    PtySize { rows: 24, cols: 80 },
    HOOK_FAILURE_STEPS,
    /* smoke */ false,
)
.with_setup(setup_failing_hook);

const HOOK_FAILURE_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("hook_fails"),
    Step::SubmitText("fixture tool"),
    Step::WaitText {
        text: "tool lifecycle complete",
        timeout: STREAM,
    },
    TURN_IDLE,
    Step::Custom(|harness| reopen_hooks_until(harness, "failed: exited with status 7")),
    Step::AssertText("no such formatter"),
    Step::Key(Key::Esc),
    Step::Phase("hook_works_again"),
    Step::SubmitText("!!printf 'exit 0\\n' > \"$HOME/.rho/fmt.sh\" && printf formatter-%s fixed"),
    Step::WaitText {
        text: "formatter-fixed",
        timeout: SETTLE,
    },
    Step::SubmitText("fixture tool"),
    // The second write finds the first one's file.
    Step::WaitText {
        text: "no changes",
        timeout: STREAM,
    },
    TURN_IDLE,
    Step::Custom(|harness| reopen_hooks_until(harness, "failed earlier: exited with")),
    Step::Key(Key::Esc),
    Step::ExitCommand,
];

pub(super) const MISSING_HOOK_SCENARIO: Scenario = Scenario::new(
    "missing_hook",
    "Warn for as long as a hook that blocks tools is wrong",
    PtySize {
        rows: 32,
        cols: 120,
    },
    MISSING_HOOK_STEPS,
    /* smoke */ false,
)
.with_setup(setup_missing_hook);

const MISSING_HOOK_STEPS: &[Step] = &[
    Step::Phase("before_the_first_prompt"),
    Step::WaitText {
        text: "hook missing · /hooks",
        timeout: STARTUP,
    },
    Step::AssertText("error: a hook that can block tools may not run"),
    Step::Phase("after_a_turn"),
    Step::SubmitText("fixture tool"),
    Step::WaitText {
        text: "tool lifecycle complete",
        timeout: STREAM,
    },
    TURN_IDLE,
    Step::AssertText("hook missing · /hooks"),
    Step::Phase("fixed"),
    Step::SubmitText(
        "!!f=\"$HOME/.rho/hooks.toml\"; echo 'command = [\"/bin/sh\", \"-c\", \"exit 0\"]' >> \"$f\" && printf hook-%s fixed",
    ),
    Step::WaitText {
        text: "hook-fixed",
        timeout: SETTLE,
    },
    Step::SubmitText("/hooks"),
    Step::WaitText {
        text: "user:guard",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "hook missing · /hooks",
        timeout: SETTLE,
    },
    Step::ExitCommand,
];

/// Leaves the hooks overlay open on `needle`. An observing hook runs beside
/// the turn, so the overlay, which shows one moment, may open before the hook
/// ended: then it is opened again.
fn reopen_hooks_until(harness: &mut PtyHarness, needle: &str) -> Result<()> {
    let deadline = Instant::now() + STREAM.duration;
    loop {
        harness.wait_for_visible_cursor(SETTLE)?;
        harness.submit_text("/hooks")?;
        harness.wait_for_text("user:fmt", SETTLE)?;
        let screen = harness.screen().contents();
        if screen.contains(needle) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            anyhow::bail!("/hooks never showed {needle:?}:\n{screen}");
        }
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_text_gone("user:fmt", SETTLE)?;
    }
}

fn assert_hooks_overlay_is_single_pane(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_hidden_cursor(SETTLE)?;
    let screen = harness.screen().contents();
    if !screen.contains("Hooks") {
        anyhow::bail!("hooks overlay title missing:\n{screen}");
    }
    if screen.contains("Search") || screen.contains("DETAILS") {
        anyhow::bail!("hooks overlay used picker chrome:\n{screen}");
    }
    if !harness.screen().hide_cursor() {
        anyhow::bail!(
            "hooks overlay must hide the terminal caret, cursor at {:?}:\n{screen}",
            harness.screen().cursor()
        );
    }
    Ok(())
}

fn assert_hooks_overlay_dismissed(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_visible_cursor(SETTLE)?;
    let screen = harness.screen().contents();
    if screen.contains("Hooks") {
        anyhow::bail!("hooks overlay still visible after Esc:\n{screen}");
    }
    if screen.contains("deny-force-push.sh") {
        anyhow::bail!("hook contract stayed in the transcript after Esc:\n{screen}");
    }
    if !screen.contains("gpt-5.5") {
        anyhow::bail!("session chrome missing after dismissing hooks:\n{screen}");
    }
    if harness.screen().hide_cursor() {
        anyhow::bail!("composer caret still hidden after dismissing hooks:\n{screen}");
    }
    Ok(())
}

fn assert_edited_hook_reloaded(harness: &mut PtyHarness) -> Result<()> {
    // humantime's rendering of the edited timeout, which the edit command
    // itself does not spell.
    harness.wait_for_text("1s 500ms", SETTLE)?;
    let screen = harness.screen().contents();
    // Unreloaded, the overlay lists the hook twice, pending then stale, and
    // notes the first as not loaded.
    if screen.matches("user:deny-force-push").count() != 1 || screen.contains("not loaded") {
        anyhow::bail!("/hooks did not reload the edited hooks file:\n{screen}");
    }
    Ok(())
}

fn setup_hooks(home: &IsolatedHome) -> Result<()> {
    let rho_dir = home.home.join(".rho");
    let program = rho_dir.join("deny-force-push.sh");
    fs::write(&program, "#!/bin/sh\nexit 0\n").context("failed to write the hook program")?;
    fs::write(
        rho_dir.join("hooks.toml"),
        format!(
            r#"version = 1

[[hook]]
id = "deny-force-push"
on = "before_tool_use"
tools = ["bash"]
command = ["/bin/sh", "{}"]
timeout = "2s"
"#,
            program.display()
        ),
    )
    .context("failed to write the isolated hooks.toml")?;
    Ok(())
}

fn setup_failing_hook(home: &IsolatedHome) -> Result<()> {
    let rho_dir = home.home.join(".rho");
    let program = rho_dir.join("fmt.sh");
    fs::write(&program, "echo 'no such formatter' >&2\nexit 7\n")
        .context("failed to write the hook program")?;
    fs::write(
        rho_dir.join("hooks.toml"),
        format!(
            r#"version = 1

[[hook]]
id = "fmt"
on = "after_tool_use"
command = ["/bin/sh", "{}"]
timeout = "10s"
"#,
            program.display()
        ),
    )
    .context("failed to write the isolated hooks.toml")?;
    Ok(())
}

/// A hook that blocks tools, without its command.
fn setup_missing_hook(home: &IsolatedHome) -> Result<()> {
    fs::write(
        home.home.join(".rho/hooks.toml"),
        r#"version = 1

[[hook]]
id = "guard"
on = "before_tool_use"
timeout = "2s"
"#,
    )
    .context("failed to write the isolated hooks.toml")
}
