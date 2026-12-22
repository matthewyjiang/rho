use anyhow::{ensure, Context, Result};

use crate::{
    harness::PtyHarness,
    keys::Key,
    pty::PtySize,
    scenario::{Scenario, Step},
};

use super::{assert_helpers::wait_for_turn_completion_after, SETTLE, STARTUP, STREAM};

/// What the fixture names every session it titles.
const TITLE: &str = "Fixture session title";

/// The calls the fixture makes in one turn: it starts a session in this
/// workspace, follows and prompts it, then fails to prompt one that does
/// not exist.
const CALLS: &str = concat!(
    r#"fixture sessions call ["#,
    r#"{"action":"new","workspace":"$WORKSPACE","prompt":"Find the fold jump.\nKeep it small."},"#,
    r#"{"action":"wait","session":"$NEW","timeout_secs":10},"#,
    r#"{"action":"prompt","session":"$NEW","prompt":"Now add a test."},"#,
    r#"{"action":"wait","session":"$NEW","timeout_secs":10},"#,
    r#"{"action":"cancel","session":"$NEW"},"#,
    r#"{"action":"prompt","session":"36971d42","prompt":"Rebase."}]"#,
);

// Covers: session-control calls against the real daemon draw cards that
// name the session by its title and say what happened, without the result
// JSON, and a failure keeps its error; a replay of the session draws the
// same cards.
// Owner: interactive TUI. Unit tests cover the card projection only.
pub(super) const SESSIONS_CONTROL_SCENARIO: Scenario = Scenario::new(
    "sessions_control_cards",
    "Start, follow, prompt and cancel a session through compact cards, live and on replay",
    PtySize {
        rows: 60,
        cols: 140,
    },
    &[Step::Custom(exercise_cards), Step::ExitCommand],
    /*smoke*/ true,
);

/// Each card's header and first fact, as both views show them.
fn cards() -> [String; 6] {
    [
        // As an `agent` call's card: the agent, then what the call did.
        "✓ session  started".to_owned(),
        format!("✓ waited  {TITLE} · completed"),
        format!("✓ prompted  {TITLE}"),
        "└ \"Now add a test.\"".to_owned(),
        format!("✓ cancelled  {TITLE}"),
        "✗ prompted  36971d42".to_owned(),
    ]
}

fn exercise_cards(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_text("gpt-5.5", STARTUP)?;
    harness.set_phase("list");
    harness.submit_text(r#"fixture sessions call {"action":"list"}"#)?;
    harness.wait_for_text("sessions calls complete: 1", STREAM)?;
    harness.wait_for_text("session titled:", STREAM)?;
    harness.assert_screen_contains("✓ listed  1 session")?;
    harness.inject_key(&Key::Ctrl('o'))?;
    harness.wait_for_text_gone("1 more lines", SETTLE)?;
    // The table names this session by its short id, which resumes it.
    let screen = harness.screen().contents();
    let session = screen
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("running  ")?
                .split_whitespace()
                .next()
        })
        .with_context(|| format!("list table omitted the session:\n{screen}"))?
        .to_owned();

    harness.set_phase("control_live");
    harness.submit_text(CALLS)?;
    harness.wait_for_text("sessions calls complete: 6", STREAM)?;
    assert_cards(harness)?;
    wait_for_turn_completion_after(harness, "sessions calls complete: 6")?;

    harness.set_phase("control_replay");
    harness.submit_text("/new")?;
    harness.wait_for_text_gone("sessions calls complete", SETTLE)?;
    harness.submit_text(&format!("/resume {session}"))?;
    harness.wait_for_text("sessions calls complete: 6", STREAM)?;
    assert_cards(harness)
}

fn assert_cards(harness: &mut PtyHarness) -> Result<()> {
    for card in cards() {
        harness.wait_for_text(&card, SETTLE)?;
    }
    harness.assert_screen_contains("no session 36971d42 is known to the rho daemon")?;
    let screen = harness.screen().contents();
    // Pretty-printed result JSON, which the calls' own compact JSON is not.
    ensure!(
        !screen.contains("\"session\": \""),
        "a card showed its result JSON:\n{screen}"
    );
    Ok(())
}
