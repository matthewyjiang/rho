//! `/triggers`: the machine's triggers from the keyboard.

use super::{daemon_resume::write_daemon_config, DEFAULT_SIZE, SETTLE, STARTUP, STREAM};
use crate::{
    keys::Key,
    scenario::{Scenario, Step},
};

// Covers: a trigger an agent adds through `codemode` says so in the
// transcript and in the list, which pauses it, and deletes it after Enter and not
// after Esc.
// Owner: interactive TUI as a daemon client
pub(super) const TRIGGERS_SCENARIO: Scenario = Scenario::new(
    "triggers",
    "Add a trigger, then pause and delete it from /triggers",
    DEFAULT_SIZE,
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::Phase("add"),
        Step::SubmitText(
            r#"fixture tools call [{"tool":"codemode","arguments":{"script":"call_tool('trigger', {'action': 'add', 'name': 'ci-main', 'prompt': 'Look at CI.', 'every': '1h'})"}}]"#,
        ),
        Step::WaitText {
            text: "Added trigger ci-main · Every hour",
            timeout: STREAM,
        },
        super::TURN_IDLE,
        Step::Phase("list"),
        Step::SubmitText("/triggers"),
        Step::WaitText {
            text: "→ Ready",
            timeout: SETTLE,
        },
        Step::AssertText("added by session"),
        Step::Phase("pause"),
        Step::Key(Key::Char('p')),
        Step::WaitText {
            text: "→ Paused",
            timeout: SETTLE,
        },
        Step::Phase("keep"),
        Step::Key(Key::Char('d')),
        Step::WaitText {
            text: "Delete ci-main?",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "p resume",
            timeout: SETTLE,
        },
        Step::AssertText("→ Paused"),
        Step::Phase("delete"),
        Step::Key(Key::Char('d')),
        Step::WaitText {
            text: "Enter delete",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "No triggers.",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: "No triggers.",
            timeout: SETTLE,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(write_daemon_config)
.with_env(&[("OPENAI_API_KEY", "sk-test-matrix")]);
