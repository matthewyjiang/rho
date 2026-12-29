//! Steering acceptance, apply-into-transcript, and retract flows.

use anyhow::{Context, Result};

use crate::{
    env::IsolatedHome,
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, Step},
};

use super::{
    assert_helpers::wait_for_composer, status_clicks::PNG_4X4, DEFAULT_SIZE, SETTLE, STARTUP,
    STREAM,
};

const STEER_IMAGE: &str = "steer-image.png";
const STEER_NOTES: &str = "steer notes.txt";

fn setup_steer_attachments(home: &IsolatedHome) -> Result<()> {
    std::fs::write(home.workspace.join(STEER_IMAGE), PNG_4X4)?;
    std::fs::write(home.workspace.join(STEER_NOTES), "notes for the steer")?;
    Ok(())
}

/// Pastes the path of workspace file `name`, shell-escaped, as a terminal
/// drop does.
fn paste_workspace_path(harness: &mut PtyHarness, name: &str) -> Result<()> {
    let path = harness
        .working_directory()
        .context("steering scenario has no working directory")?
        .join(name);
    harness.paste(&path.to_string_lossy().replace(' ', "\\ "))
}

fn assert_applied_steer_is_user_line(harness: &mut PtyHarness) -> Result<()> {
    const STEER: &str = "fixture steer detail";
    let has_standalone_line = harness
        .screen()
        .rows_text()
        .iter()
        .any(|row| row.trim() == STEER);
    if !has_standalone_line {
        anyhow::bail!(
            "applied steer did not appear as a transcript user line:\n{}",
            harness.screen().debug_dump()
        );
    }
    Ok(())
}

/// Neither the pending panel nor the composer still holds the steer.
fn assert_steer_shows_once(harness: &mut PtyHarness) -> Result<()> {
    let rows = harness.screen().rows_text();
    let shown = rows
        .iter()
        .filter(|row| row.contains("fixture steer detail"))
        .count();
    if shown != 1 {
        anyhow::bail!(
            "the steer shows {shown} times:\n{}",
            harness.screen().debug_dump()
        );
    }
    Ok(())
}

pub(super) const STEER_APPEARS_IN_TRANSCRIPT_SCENARIO: Scenario = Scenario::new(
    "steer_appears_in_transcript",
    "Applied steering appears as a transcript user message",
    DEFAULT_SIZE,
    STEER_APPEARS_IN_TRANSCRIPT_STEPS,
    true,
);

pub(super) const STEER_CARRIES_ATTACHMENTS_SCENARIO: Scenario = Scenario::new(
    "steer_carries_attachments",
    "A steer carries the image and file attached during the turn to the model",
    DEFAULT_SIZE,
    STEER_CARRIES_ATTACHMENTS_STEPS,
    false,
)
.with_setup(setup_steer_attachments);

pub(super) const CANCELLED_STEER_KEEPS_ATTACHMENTS_SCENARIO: Scenario = Scenario::new(
    "cancelled_steer_keeps_attachments",
    "Esc puts a pending steer's image back in the composer",
    DEFAULT_SIZE,
    CANCELLED_STEER_KEEPS_ATTACHMENTS_STEPS,
    false,
)
.with_setup(setup_steer_attachments);

pub(super) const RETRACT_STEERING_DURING_TOOL_SCENARIO: Scenario = Scenario::new(
    "retract_steering_during_tool",
    "Inspect and retract steering while a tool is running",
    DEFAULT_SIZE,
    RETRACT_STEERING_DURING_TOOL_STEPS,
    true,
);

pub(super) const STEER_DELIVERED_MARKER_SCENARIO: Scenario = Scenario::new(
    "steer_delivered_marker",
    "Delivered steering shows a delivered marker in pending input",
    DEFAULT_SIZE,
    STEER_DELIVERED_MARKER_STEPS,
    false,
);

pub(super) const CANCEL_KEEPS_DELIVERED_STEER_SCENARIO: Scenario = Scenario::new(
    "cancel_keeps_delivered_steer",
    "Esc keeps a steer the model already took in the conversation, not the composer",
    DEFAULT_SIZE,
    CANCEL_KEEPS_DELIVERED_STEER_STEPS,
    false,
);

pub(super) const QUEUE_FOLLOW_UP_DURING_TURN_SCENARIO: Scenario = Scenario::new(
    "queue_follow_up_during_turn",
    "Alt+Enter and Ctrl+Enter queue messages during a turn, not steers",
    DEFAULT_SIZE,
    QUEUE_FOLLOW_UP_DURING_TURN_STEPS,
    false,
);

const STEER_APPEARS_IN_TRANSCRIPT_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("start_turn"),
    Step::SubmitText("fixture steering"),
    Step::WaitText {
        text: "initial turn waiting for steering",
        timeout: STREAM,
    },
    Step::Phase("steer"),
    Step::SubmitText("fixture steer detail"),
    Step::WaitText {
        text: "pending input",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "STEER",
        timeout: STREAM,
    },
    Step::Custom(|harness| super::release_fixture(harness, ".rho-fixture-release-steering")),
    Step::Phase("applied"),
    Step::WaitText {
        text: "steering applied exactly once: fixture steer detail",
        timeout: STREAM,
    },
    Step::WaitTextGone {
        text: "STEER",
        timeout: STREAM,
    },
    Step::Custom(assert_applied_steer_is_user_line),
    Step::ExitCommand,
];

const STEER_CARRIES_ATTACHMENTS_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("start_turn"),
    Step::SubmitText("fixture steering"),
    Step::WaitText {
        text: "initial turn waiting for steering",
        timeout: STREAM,
    },
    Step::Phase("attach"),
    Step::Custom(|harness| paste_workspace_path(harness, STEER_IMAGE)),
    Step::WaitText {
        text: "[image 1: image/png 75 B]",
        timeout: SETTLE,
    },
    Step::Custom(|harness| paste_workspace_path(harness, STEER_NOTES)),
    Step::WaitText {
        text: "[txt: steer notes.txt",
        timeout: SETTLE,
    },
    Step::Phase("steer"),
    Step::SubmitText("fixture steer with attachments"),
    Step::WaitText {
        text: "STEER",
        timeout: STREAM,
    },
    Step::Custom(|harness| super::release_fixture(harness, ".rho-fixture-release-steering")),
    Step::Phase("applied"),
    Step::WaitText {
        text: "steer reached the model with 1 image(s) and 1 file(s)",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

const CANCELLED_STEER_KEEPS_ATTACHMENTS_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("start_turn"),
    Step::SubmitText("fixture steering"),
    Step::WaitText {
        text: "initial turn waiting for steering",
        timeout: STREAM,
    },
    Step::Phase("steer"),
    Step::Custom(|harness| paste_workspace_path(harness, STEER_IMAGE)),
    Step::WaitText {
        text: "[image 1: image/png 75 B]",
        timeout: SETTLE,
    },
    Step::SubmitText("look at this"),
    Step::WaitText {
        text: "STEER",
        timeout: STREAM,
    },
    Step::Phase("cancel"),
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "STEER",
        timeout: STREAM,
    },
    // Back in the composer, with the steer's text.
    Step::WaitText {
        text: "[image 1: image/png 75 B]",
        timeout: SETTLE,
    },
    Step::WaitText {
        text: "look at this",
        timeout: SETTLE,
    },
    Step::Key(Key::Ctrl('c')),
    Step::WaitText {
        text: "input cleared",
        timeout: SETTLE,
    },
    Step::ExitCommand,
];

const STEER_DELIVERED_MARKER_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("start_turn"),
    Step::SubmitText("fixture mid-turn steer"),
    Step::WaitText {
        text: "waiting for mid-turn steer",
        timeout: STREAM,
    },
    Step::Phase("steer"),
    Step::SubmitText("fixture delivered detail"),
    Step::WaitText {
        text: "pending input",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "delivered",
        timeout: STREAM,
    },
    Step::Phase("applied"),
    Step::WaitTextGone {
        text: "STEER",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

const CANCEL_KEEPS_DELIVERED_STEER_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("start_turn"),
    Step::SubmitText("fixture mid-turn steer then cancel"),
    Step::WaitText {
        text: "waiting for mid-turn steer",
        timeout: STREAM,
    },
    Step::Phase("steer"),
    Step::SubmitText("fixture steer detail"),
    Step::WaitText {
        text: "delivered",
        timeout: STREAM,
    },
    Step::Phase("cancel"),
    Step::Key(Key::Esc),
    // Said once queued work is back in the composer.
    Step::WaitText {
        text: "model interrupted",
        timeout: STREAM,
    },
    Step::Custom(assert_applied_steer_is_user_line),
    Step::Custom(assert_steer_shows_once),
    Step::ExitCommand,
];

const RETRACT_STEERING_DURING_TOOL_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("start_tool"),
    Step::SubmitText("fixture progress tool"),
    Step::WaitText {
        text: "deterministic progress update one",
        timeout: STREAM,
    },
    Step::Phase("steer"),
    Step::SubmitText("keep the public API unchanged"),
    Step::WaitText {
        text: "pending input",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "STEER",
        timeout: STREAM,
    },
    Step::Phase("retract"),
    Step::Key(Key::AltUp),
    Step::WaitTextGone {
        text: "STEER",
        timeout: STREAM,
    },
    Step::Custom(|harness| wait_for_composer(harness, "keep the public API unchanged")),
    Step::Key(Key::Ctrl('c')),
    Step::WaitText {
        text: "input cleared",
        timeout: STREAM,
    },
    Step::WaitText {
        text: "progress tool lifecycle complete",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

const QUEUE_FOLLOW_UP_DURING_TURN_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("start_turn"),
    Step::SubmitText("fixture delay"),
    Step::WaitText {
        text: "partial assistant before cancellation",
        timeout: STREAM,
    },
    Step::Phase("queue_alt_enter"),
    Step::TypeText("first follow-up"),
    Step::Key(Key::AltEnter),
    Step::WaitText {
        text: "1  first follow-up",
        timeout: STREAM,
    },
    Step::Phase("queue_ctrl_enter"),
    Step::TypeText("second follow-up"),
    Step::Key(Key::CtrlEnter),
    Step::WaitText {
        text: "2  second follow-up",
        timeout: STREAM,
    },
    Step::WaitTextGone {
        text: "STEER",
        timeout: STREAM,
    },
    Step::Phase("abort"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "model interrupted",
        timeout: STREAM,
    },
    Step::CtrlCExit,
];
