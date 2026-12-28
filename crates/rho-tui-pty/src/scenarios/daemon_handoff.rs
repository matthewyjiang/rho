//! A model switch and `/handoff` hand a daemon session's conversation off,
//! shown as the handoff card.

use anyhow::{ensure, Result};

use super::{
    context_overlay::meter_agrees_with_context, fixture_release::release_summary_fixture,
    pickers::OPENAI_AND_XAI_KEY_ENV, SETTLE, STARTUP, STREAM, TURN_IDLE,
};
use crate::{
    env::IsolatedHome,
    keys::Key,
    pty::PtySize,
    scenario::{Scenario, Step},
    PtyHarness,
};

// Covers: a `/model` switch, once agreed to, hands off as a card that runs
// while the summary is written, then shows what it did, and Ctrl+O opens the
// summary; the context meter agrees with `/context` before the next turn,
// which runs on the new model. `/handoff` starts the
// session over on its own model as the same card, without its command row or
// reply. A handoff that fails says why and which model the session is still
// on. A switch sent during a turn says it hands off once the turn ends. A
// model picked before anything is said has the meter use its window.
// Owner: interactive TUI as a daemon client
pub(super) const SCENARIO: Scenario = Scenario::new(
    "daemon_handoff",
    "Hand off on a model switch and on /handoff, and show a failed one",
    PtySize {
        rows: 40,
        cols: 100,
    },
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::Phase("seed"),
        Step::SubmitText("fixture summary until release"),
        Step::WaitText {
            text: "fixture response: fixture summary until release",
            timeout: STREAM,
        },
        TURN_IDLE,
        Step::Phase("switch_runs"),
        Step::SubmitText("/model xai/grok-4.6"),
        Step::WaitText {
            text: "Switch to xai/grok-4.6?",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "handing off to xai/grok-4.6",
            timeout: SETTLE,
        },
        Step::AssertText("writing the summary…"),
        Step::Phase("switch_completes"),
        Step::Custom(release_summary_fixture),
        Step::WaitText {
            text: "✓ handoff openai/gpt-5.5 → xai/grok-4.6",
            timeout: STREAM,
        },
        Step::Phase("ctrl_o_opens_the_summary"),
        Step::Key(Key::Ctrl('o')),
        Step::WaitText {
            text: "deterministic compacted conversation summary",
            timeout: SETTLE,
        },
        Step::Phase("meter_after_the_switch"),
        Step::WaitText {
            text: "· grok-4.6 ·",
            timeout: SETTLE,
        },
        Step::Custom(meter_agrees_with_context),
        Step::Phase("next_turn_on_the_new_model"),
        Step::SubmitText("after the switch"),
        Step::WaitText {
            text: "fixture response: after the switch",
            timeout: STREAM,
        },
        TURN_IDLE,
        Step::Phase("handoff_command"),
        Step::SubmitText("/handoff keep the plan"),
        Step::WaitText {
            text: "continuing from a summary",
            timeout: SETTLE,
        },
        Step::Custom(release_summary_fixture),
        Step::WaitText {
            text: "✓ handoff xai/grok-4.6",
            timeout: STREAM,
        },
        Step::Custom(handoff_command_shows_its_card_alone),
        Step::Phase("queued_during_a_turn"),
        Step::SubmitText("/new"),
        Step::SubmitText("before the delay"),
        Step::WaitText {
            text: "fixture response: before the delay",
            timeout: STREAM,
        },
        TURN_IDLE,
        Step::SubmitText("fixture delay"),
        Step::WaitText {
            text: "partial assistant before cancellation",
            timeout: STREAM,
        },
        Step::SubmitText("/model openai/gpt-5.5"),
        Step::WaitText {
            text: "Switch to openai/gpt-5.5?",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "handoff to openai/gpt-5.5 after this turn",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "✓ handoff xai/grok-4.6 → openai/gpt-5.5",
            timeout: STREAM,
        },
        // The card can finish before the active model changes. /new inherits it.
        Step::WaitText {
            text: "· gpt-5.5 ·",
            timeout: SETTLE,
        },
        Step::Phase("failed"),
        Step::SubmitText("/new"),
        Step::SubmitText("fixture summary fails"),
        Step::WaitText {
            text: "fixture response: fixture summary fails",
            timeout: STREAM,
        },
        TURN_IDLE,
        Step::SubmitText("/model xai/grok-4.6"),
        Step::WaitText {
            text: "Switch to xai/grok-4.6?",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "✗ handoff openai/gpt-5.5 → xai/grok-4.6",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "still on openai/gpt-5.5",
            timeout: SETTLE,
        },
        Step::Phase("meter_after_a_switch_with_nothing_said"),
        Step::SubmitText("/new"),
        Step::SubmitText("/model xai/grok-4.6"),
        Step::WaitText {
            text: "model switched to xai/grok-4.6",
            timeout: SETTLE,
        },
        Step::SubmitText("first on grok"),
        Step::WaitText {
            text: "fixture response: first on grok",
            timeout: STREAM,
        },
        TURN_IDLE,
        Step::Custom(meter_agrees_with_context),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_env(OPENAI_AND_XAI_KEY_ENV)
.with_setup(give_the_models_their_own_windows);

/// Windows apart enough that a meter against the wrong one shows another
/// percent.
fn give_the_models_their_own_windows(home: &IsolatedHome) -> Result<()> {
    std::fs::write(
        home.home.join(".rho/models.toml"),
        "[models.\"openai/gpt-5.5\"]\nusable_context_window = 400000\n\
         [models.\"xai/grok-4.6\"]\nusable_context_window = 100000\n",
    )?;
    Ok(())
}

/// `/handoff`'s turn is its card: the command's row and its reply, which
/// says again what the card shows, do not show.
fn handoff_command_shows_its_card_alone(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_text("Type a message", SETTLE)?;
    for hidden in ["/handoff keep the plan", "handed off to"] {
        ensure!(
            !harness.screen().contains_text(hidden),
            "{hidden:?} shows after /handoff"
        );
    }
    Ok(())
}
