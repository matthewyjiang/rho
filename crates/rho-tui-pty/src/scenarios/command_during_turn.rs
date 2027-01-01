//! Slash commands sent while a turn runs.

use anyhow::Result;

use super::{
    assert_helpers::wait_for_composer,
    command_palette::{setup_read_only_agent, write_review_template},
    fixture_release::release_fixture,
    DEFAULT_SIZE, SETTLE, STARTUP, STREAM,
};
use crate::{
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, Step},
};

pub(super) const SCENARIO: Scenario = Scenario::new(
    "command_during_turn",
    "Keep a command sent during a turn in the message box, and send it afterwards",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::Custom(write_review_template),
        Step::Custom(run),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(setup_read_only_agent);

const RELEASE_REPLY: &str = ".rho-fixture-release-reply";
const WARNING: &str = "Wait for the agent to finish";

/// Types `lines` and sends them with `key`.
fn send(harness: &mut PtyHarness, lines: &[&str], key: &Key) -> Result<()> {
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            harness.inject_key(&Key::Ctrl('j'))?;
        }
        harness.type_text(line)?;
        wait_for_composer(harness, line)?;
    }
    harness.settle_plain_text_input();
    harness.inject_key(key)
}

// Covers: a command sent during a turn is steered, so the model reads it, or
// is queued and runs later unasked; `Alt+Enter` queues one that only opens
// something here; the warning outlasts its text or the turn; a template
// written since startup is not known mid-turn; and what stayed is not sent
// as the command afterwards, its arguments on several lines included.
// Owner: interactive TUI
fn run(harness: &mut PtyHarness) -> Result<()> {
    harness.submit_text("fixture gated reply")?;
    harness.wait_for_text("reply waiting for release", STREAM)?;

    harness.set_phase("retyping a cleared command");
    let command = "/compact keep";
    send(harness, &[command], &Key::Enter)?;
    harness.wait_for_text(WARNING, SETTLE)?;
    harness.inject_key(&Key::Ctrl('c'))?;
    harness.wait_for_text_gone(command, SETTLE)?;
    harness.wait_for_text_gone("input cleared", SETTLE)?;
    harness.type_text(command)?;
    wait_for_composer(harness, command)?;
    harness.assert_screen_lacks(WARNING)?;
    harness.inject_key(&Key::Ctrl('c'))?;
    harness.wait_for_text("Esc twice to stop", SETTLE)?;

    for key in [Key::Enter, Key::AltEnter] {
        for (lines, warning) in [
            (&["/Compact "][..], "then send /compact."),
            (&[" /compact"], "then send /compact."),
            (&["/compact keep", "the names"], "then send /compact."),
            (&["/skill:rho-config", "hi"], "then send /skill:rho-config."),
            (&["/$rho-config hi"], "then send /$rho-config."),
            (&["/workflow:run/one"], "then send /workflow:run/one."),
            (&["/agents create one"], "then send /agents create."),
            (
                &["/agent:read-only-fixture go"],
                "/agent:read-only-fixture only works as a new session's first message.",
            ),
        ] {
            harness.set_phase(format!("{key:?} {lines:?}"));
            send(harness, lines, &key)?;
            harness.wait_for_text(warning, SETTLE)?;
            wait_for_composer(harness, lines[lines.len() - 1])?;
            harness.type_text("x")?;
            harness.wait_for_text_gone(warning, SETTLE)?;
            harness.inject_key(&Key::Ctrl('c'))?;
            harness.wait_for_text("Esc twice to stop", SETTLE)?;
        }
        harness.set_phase(format!("{key:?} /config"));
        send(harness, &["/config"], &key)?;
        harness.wait_for_text("saves automatically", SETTLE)?;
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_text_gone("saves automatically", SETTLE)?;
    }

    for (typed, pasted, notice) in [
        ("", "/compact 1\n2\n3\n4\n5\n6", "then send /compact."),
        ("/compact", "\n2\n3\n4\n5\n6", "then send /compact."),
        ("/side", "\n2\n3\n4\n5\n6", "did you mean /side?"),
    ] {
        harness.set_phase(format!("pasted after {typed:?}"));
        harness.type_text(typed)?;
        wait_for_composer(harness, typed)?;
        harness.paste(pasted)?;
        harness.wait_for_text("pasted: 6 lines", SETTLE)?;
        harness.settle_plain_text_input();
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text(notice, SETTLE)?;
        harness.inject_key(&Key::Ctrl('c'))?;
        harness.wait_for_text("Esc twice to stop", SETTLE)?;
    }

    harness.set_phase("a_template_written_since_startup");
    harness.type_text("/prompt:rev")?;
    harness.wait_for_text("/prompt:review", SETTLE)?;
    harness.inject_key(&Key::Tab)?;
    wait_for_composer(harness, "/prompt:review ")?;
    send(harness, &["alpha", "beta"], &Key::Enter)?;
    harness.wait_for_text(WARNING, SETTLE)?;

    harness.set_phase("the_turn_ends");
    release_fixture(harness, RELEASE_REPLY)?;
    harness.wait_for_text("reply completed after release", STREAM)?;
    harness.wait_for_text_gone(WARNING, SETTLE)?;
    harness.assert_screen_lacks("fixture response")?;
    wait_for_composer(harness, "beta")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_turn_end("fixture response: Review beta then alpha.", STREAM)
}
