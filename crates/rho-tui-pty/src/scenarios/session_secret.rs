//! The agent asks for a secret its commands need: the masked prompt takes
//! it without ever painting it, the command that reads it runs with it, and
//! its output shows `[secret K]` where it echoes the value.

use anyhow::{ensure, Result};

use crate::{
    harness::PtyHarness,
    keys::Key,
    pty::PtySize,
    scenario::{Scenario, Step},
};

use super::{SETTLE, STARTUP, STREAM};

/// What the person types; it must never reach the terminal.
const SECRET: &str = "tok-pty-k";

/// `request_secret` is not declared, so the agent calls it through
/// `codemode`, then runs a command that echoes the value and prints it
/// reversed, which the mask does not recognize. The script prints only
/// the command's output line, which the fixture's reply shows.
const ASK_SECRET: &str = r#"fixture tools call {"tool":"codemode","arguments":{"script":"call_tool(\"request_secret\", {\"name\": \"K\", \"reason\": \"the deploy script reads K\"})\nprint(call_tool(\"bash\", {\"command\": \"echo echoed=$K reversed=$(printf %s $K | rev)\"})[\"content\"].split(\"\\n\")[1])"}}"#;

fn answer_secret(harness: &mut PtyHarness) -> Result<()> {
    harness.set_phase("open_prompt");
    harness.submit_text(ASK_SECRET)?;
    harness.wait_for_text("Secret K for this session", STREAM)?;
    // The reason gets its own row; the echoed prompt only quotes it in JSON.
    harness.wait_for_screen("the agent's reason", SETTLE, |screen| {
        screen
            .contents()
            .lines()
            .any(|line| line.trim() == "the deploy script reads K")
    })?;
    // The person learns what gets the secret before they type it.
    harness.wait_for_text("commands this session runs get it as $K", SETTLE)?;
    harness.wait_for_text("Enter give", SETTLE)?;

    harness.set_phase("type_masked");
    let (typed, pasted) = SECRET.split_at(3);
    harness.type_text(typed)?;
    harness.paste(pasted)?;
    let dots = "•".repeat(SECRET.chars().count());
    harness.wait_for_screen("masked secret", SETTLE, |screen| {
        screen.contains_text(&dots) && screen.contains_text("enter K")
    })?;
    ensure_secret_unpainted(harness)?;

    harness.set_phase("give");
    harness.inject_key(&Key::Enter)?;
    let reversed: String = SECRET.chars().rev().collect();
    harness.wait_for_text(&format!("echoed=[secret K] reversed={reversed}"), STREAM)?;
    harness.wait_for_text_gone("Secret K for this session", SETTLE)?;
    ensure_secret_unpainted(harness)
}

/// The secret never reached the terminal: not on screen, and not anywhere
/// in what rho wrote, scrolled-off rows included.
fn ensure_secret_unpainted(harness: &mut PtyHarness) -> Result<()> {
    ensure!(
        !harness.screen().contents().contains(SECRET),
        "the secret is on screen:\n{}",
        harness.screen().contents()
    );
    ensure!(
        harness.raw_sequence_occurrences(SECRET.as_bytes()) == 0,
        "rho wrote the secret to the terminal"
    );
    Ok(())
}

// Covers: a daemon session secret ask opens a masked prompt naming the
// variable, saying which commands get it, with the agent's reason; typed
// and pasted characters show only as dots; Enter gives it, the command the
// agent runs next gets the value, and its echo shows `[secret K]` without
// the value ever reaching the terminal.
// Owner: interactive TUI as a daemon client. Unit tests cover the key and
// reply logic only.
const REQUEST_SECRET_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Custom(answer_secret),
    Step::ExitCommand,
];

pub(super) const REQUEST_SECRET_SCENARIO: Scenario = Scenario::new(
    "request_secret",
    "Give the session's commands a secret through the masked prompt the agent opens",
    PtySize {
        rows: 30,
        cols: 120,
    },
    REQUEST_SECRET_STEPS,
    /* smoke */ false,
);
