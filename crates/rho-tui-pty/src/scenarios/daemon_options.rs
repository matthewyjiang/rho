//! Daemon settings and command refusals through the real interactive client.

use super::{daemon_resume::write_daemon_config, DEFAULT_SIZE, SETTLE, STARTUP, STREAM};
use crate::{
    keys::Key,
    scenario::{Scenario, Step},
};

const ENV: &[(&str, &str)] = &[("OPENAI_API_KEY", "sk-test-matrix")];

// Covers: /permissions changes the daemon's actual tool policy, not just the
// local statusline, and its picker opens on the mode in force. A configure queued during a running turn must leave Esc
// responsive, and become visible only after cancellation releases the turn.
// Owner: interactive TUI as a daemon client
pub(super) const PERMISSION_MODE: Scenario = Scenario::new(
    "daemon_permission_mode",
    "Switch daemon permission policy and configure mid-turn without blocking cancellation",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "Bypass ·",
            timeout: STARTUP,
        },
        Step::SubmitText("/permissions supervised"),
        Step::WaitText {
            text: "Supervised ·",
            timeout: SETTLE,
        },
        // The picker opens on the mode in force: Enter keeps supervised, so
        // the tool below still asks.
        Step::SubmitText("/permissions"),
        Step::WaitText {
            text: "Permission mode · Type to search",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitTextGone {
            text: "Permission mode · Type to search",
            timeout: SETTLE,
        },
        Step::SubmitText("fixture tool"),
        Step::WaitText {
            text: "write wants to write",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "→ Deny",
            timeout: SETTLE,
        },
        // The key hints show once the prompt takes keys.
        Step::WaitText {
            text: "Enter confirm",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "denied by user",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "tool lifecycle complete with one result",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "Type a message",
            timeout: SETTLE,
        },
        Step::SubmitText("/permissions bypass"),
        Step::WaitText {
            text: "Bypass ·",
            timeout: SETTLE,
        },
        Step::SubmitText("fixture gated reply"),
        Step::WaitText {
            text: "reply waiting for release",
            timeout: STREAM,
        },
        Step::Key(Key::Alt('m')),
        Step::Key(Key::Alt('m')),
        Step::WaitText {
            text: "queued for next turn",
            timeout: SETTLE,
        },
        Step::AssertText("Bypass ·"),
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "Supervised ·",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "Type a message",
            timeout: SETTLE,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(write_daemon_config)
.with_env(ENV);
