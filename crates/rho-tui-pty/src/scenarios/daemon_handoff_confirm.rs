//! A model switch that would hand a daemon session's conversation off
//! asks first, wherever the person makes it.

use anyhow::{ensure, Result};

use super::{
    model_cycle_reasoning::{pin_three_models, THREE_PROVIDERS_ENV},
    SETTLE, STARTUP, STREAM,
};
use crate::{
    keys::Key,
    pty::PtySize,
    scenario::{Scenario, Step},
    PtyHarness,
};

/// The `/config` page's title.
const CONFIG_TITLE: &str = "Config · saves automatically";

// Covers: with nothing said, a switch goes at once; once something was
// said, `/model <name>`, the picker, and the pin cycle each ask first, and
// Esc leaves the session on its model with nothing handed off (from the
// picker, back to the picker, and from `/config`'s model row back to
// `/config`, as a yes there does); the cycle key moves the question to the
// next pin, and back on the session's model closes it; a switch picked
// during a turn is asked about then, and once agreed waits for the turn and
// hands off as it ends.
// Owner: interactive TUI as a daemon client
pub(super) const SCENARIO: Scenario = Scenario::new(
    "daemon_handoff_confirm",
    "Ask before a model switch hands the conversation off",
    PtySize {
        rows: 40,
        cols: 100,
    },
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::Phase("nothing_said_switches_at_once"),
        Step::SubmitText("/model xai/grok-4.6"),
        Step::WaitText {
            text: "model switched to xai/grok-4.6",
            timeout: SETTLE,
        },
        Step::SubmitText("/model openai/gpt-5.5"),
        Step::WaitText {
            text: "model switched to openai/gpt-5.5",
            timeout: SETTLE,
        },
        Step::Phase("seed"),
        Step::SubmitText("plan the parser refactor"),
        Step::WaitText {
            text: "fixture response: plan the parser refactor",
            timeout: STREAM,
        },
        Step::Phase("command_asks_and_esc_keeps_the_model"),
        Step::SubmitText("/model xai/grok-4.6"),
        Step::WaitText {
            text: "Switch to xai/grok-4.6?",
            timeout: SETTLE,
        },
        Step::AssertText("Esc cancel"),
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "model unchanged",
            timeout: SETTLE,
        },
        Step::SubmitText("after the cancel"),
        Step::Custom(|harness| wait_for_ended_turn(harness, "fixture response: after the cancel")),
        Step::Custom(nothing_handed_off),
        Step::Phase("picker_asks_and_esc_returns_to_it"),
        Step::SubmitText("/model"),
        Step::WaitText {
            text: "select model · pinned",
            timeout: SETTLE,
        },
        Step::TypeIntoField("grok-4.6"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Switch to xai/grok-4.6?",
            timeout: SETTLE,
        },
        Step::AssertText("Esc back"),
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "select model · pinned",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: "select model · pinned",
            timeout: SETTLE,
        },
        Step::Phase("config_model_row_asks_and_esc_returns_to_config"),
        Step::SubmitText("/config"),
        Step::WaitText {
            text: CONFIG_TITLE,
            timeout: SETTLE,
        },
        // Model, the page's first row.
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "select model · pinned",
            timeout: SETTLE,
        },
        Step::TypeIntoField("grok-4.6"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Switch to xai/grok-4.6?",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "select model · pinned",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::WaitText {
            text: CONFIG_TITLE,
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: CONFIG_TITLE,
            timeout: SETTLE,
        },
        Step::Phase("cycle_moves_the_question"),
        Step::Key(Key::Ctrl('p')),
        Step::WaitText {
            text: "Switch to xai/grok-4.6?",
            timeout: SETTLE,
        },
        Step::AssertText("Ctrl+P next"),
        Step::Key(Key::Ctrl('p')),
        Step::WaitText {
            text: "Switch to poolside/laguna-m.1?",
            timeout: SETTLE,
        },
        Step::Key(Key::Ctrl('p')),
        Step::WaitTextGone {
            text: "Switch to poolside/laguna-m.1?",
            timeout: SETTLE,
        },
        Step::WaitText {
            text: "model unchanged",
            timeout: SETTLE,
        },
        Step::Phase("asked_during_a_turn_then_handed_off"),
        Step::SubmitText("fixture delay"),
        Step::WaitText {
            text: "partial assistant before cancellation",
            timeout: STREAM,
        },
        Step::SubmitText("/model xai/grok-4.6"),
        Step::WaitText {
            text: "Switch to xai/grok-4.6?",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "handoff to xai/grok-4.6 after this turn",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "✓ handoff openai/gpt-5.5 → xai/grok-4.6",
            timeout: STREAM,
        },
        Step::Phase("config_yes_returns_to_config"),
        Step::SubmitText("one more on grok"),
        Step::Custom(|harness| wait_for_ended_turn(harness, "fixture response: one more on grok")),
        Step::SubmitText("/config"),
        Step::WaitText {
            text: CONFIG_TITLE,
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "select model · pinned",
            timeout: SETTLE,
        },
        Step::TypeIntoField("gpt-5.5"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Switch to openai/gpt-5.5?",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "✓ handoff xai/grok-4.6 → openai/gpt-5.5",
            timeout: STREAM,
        },
        Step::WaitText {
            text: CONFIG_TITLE,
            timeout: SETTLE,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(pin_three_models)
.with_env(THREE_PROVIDERS_ENV);

/// Waits for the footer that closes the turn `reply` belongs to. Until then
/// the model picker says its choice is for the next turn.
fn wait_for_ended_turn(harness: &mut PtyHarness, reply: &str) -> Result<()> {
    harness.wait_for_screen("the turn ended below its reply", STREAM, |screen| {
        let rows = screen.rows_text();
        let reply = rows.iter().rposition(|row| row.contains(reply));
        reply.is_some_and(|reply| rows[reply..].iter().any(|row| row.contains("Worked for")))
    })
}

/// The prompt after a cancelled switch got its reply on the session's
/// model, with no handoff card above it.
fn nothing_handed_off(harness: &mut PtyHarness) -> Result<()> {
    ensure!(
        !harness.screen().contains_text("handoff openai/gpt-5.5"),
        "a cancelled switch handed the conversation off"
    );
    Ok(())
}

// Covers: `--model` on a resumed session with conversation asks once the
// TUI shows it; Esc keeps the session's model, and a yes hands off before
// the launch's prompt runs. On a
// session waiting on an approval, the question waits for the approval's
// answer instead of replacing it.
// Owner: interactive TUI as a daemon client
#[cfg(unix)]
pub(super) const LAUNCH_SCENARIO: Scenario = Scenario::new(
    "daemon_handoff_confirm_launch",
    "Ask before a resume's --model hands the conversation off",
    LAUNCH_SIZE,
    &[],
    /*smoke*/ false,
);

#[cfg(unix)]
const LAUNCH_SIZE: PtySize = PtySize {
    rows: 30,
    cols: 100,
};

/// How a launch ends once its steps ran.
#[cfg(unix)]
enum LaunchEnd {
    /// `/exit`.
    Exit,
    /// The TUI dies, leaving the daemon its session as it is, a turn
    /// waiting on an approval included.
    Kill,
}

/// Launches rho in `home` with `args`, runs `steps`, then ends as `end`
/// says.
#[cfg(unix)]
fn launched(
    runner: &crate::scenario::ScenarioRunner,
    home: &crate::env::IsolatedHome,
    args: &[&str],
    end: LaunchEnd,
    steps: impl FnOnce(&mut PtyHarness) -> Result<()>,
) -> Result<PtyHarness> {
    use crate::{artifacts::ArtifactWriter, env::RhoLaunchPlan};

    let mut plan = RhoLaunchPlan::matrix(&runner.binary, home, LAUNCH_SIZE)
        .with_env("OPENAI_API_KEY", "fixture-openai-key")
        .with_env("XAI_API_KEY", "fixture-xai-key");
    for arg in args {
        plan = plan.with_arg(*arg);
    }
    let mut harness = PtyHarness::spawn_named(&plan, LAUNCH_SCENARIO.id)?;
    harness.enable_timing(runner.record_timing);
    if let Some(root) = &runner.artifact_root {
        harness.set_artifact_writer(ArtifactWriter::new(root));
    }
    let result = (|| -> Result<()> {
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        steps(&mut harness)?;
        match end {
            LaunchEnd::Exit => {
                let code = harness.quit_with_exit_command()?;
                ensure!(code == 0, "rho exited with code {code}");
            }
            LaunchEnd::Kill => harness.kill()?,
        }
        Ok(())
    })();
    if let Err(error) = result {
        if harness.is_running() {
            let _ = harness.kill();
        }
        return Err(error);
    }
    Ok(harness)
}

#[cfg(unix)]
pub(super) fn run_launch(
    runner: &crate::scenario::ScenarioRunner,
) -> Result<crate::scenario::ScenarioOutcome> {
    use crate::{env::IsolatedHome, scenario::ScenarioOutcome};

    let home = IsolatedHome::new()?;
    let result = (|| -> Result<PtyHarness> {
        launched(runner, &home, &[], LaunchEnd::Exit, |harness| {
            harness.set_phase("seed");
            harness.submit_text("plan the parser refactor")?;
            harness.wait_for_text("fixture response: plan the parser refactor", STREAM)
        })?;
        let (session, _) = super::config::find_latest_session(&home)?;
        let resume = [
            "--resume",
            session.as_str(),
            "--provider",
            "xai",
            "--model",
            "grok-4.6",
        ];
        launched(runner, &home, &resume, LaunchEnd::Exit, |harness| {
            harness.set_phase("esc_keeps_the_saved_model");
            harness.wait_for_text("Switch to xai/grok-4.6?", SETTLE)?;
            harness.inject_key(&Key::Esc)?;
            harness.wait_for_text("--model was not applied", SETTLE)?;
            harness.submit_text("after the cancel")?;
            harness.wait_for_text("fixture response: after the cancel", STREAM)?;
            nothing_handed_off(harness)
        })?;
        let resume_with_prompt = [&resume[..], &["--prompt", "after the switch"]].concat();
        launched(
            runner,
            &home,
            &resume_with_prompt,
            LaunchEnd::Exit,
            |harness| {
                harness.set_phase("yes_hands_off_before_the_launch_prompt");
                harness.wait_for_text("Switch to xai/grok-4.6?", SETTLE)?;
                ensure!(
                    !harness
                        .screen()
                        .contains_text("fixture response: after the switch"),
                    "the launch prompt ran before the question was answered"
                );
                harness.inject_key(&Key::Enter)?;
                harness.wait_for_text("✓ handoff openai/gpt-5.5 → xai/grok-4.6", STREAM)?;
                harness.wait_for_text("fixture response: after the switch", STREAM)
            },
        )?;
        waiting_on_an_approval(runner)
    })();
    Ok(match result {
        Ok(harness) => ScenarioOutcome {
            id: LAUNCH_SCENARIO.id.into(),
            passed: true,
            message: "ok".into(),
            timing: harness.timing().clone(),
            artifact_dir: None,
        },
        Err(error) => ScenarioOutcome {
            id: LAUNCH_SCENARIO.id.into(),
            passed: false,
            message: format!("{error:#}"),
            timing: Default::default(),
            artifact_dir: runner.artifact_root.clone(),
        },
    })
}

/// A supervised session left waiting on its write's approval, resumed with
/// `--model`: the approval shows, the question waits for its answer, then
/// asks.
#[cfg(unix)]
fn waiting_on_an_approval(runner: &crate::scenario::ScenarioRunner) -> Result<PtyHarness> {
    const APPROVAL: &str = "write wants to write";
    let home = crate::env::IsolatedHome::new()?;
    super::daemon_resume::write_daemon_config_in_mode(&home, "supervised")?;
    launched(runner, &home, &[], LaunchEnd::Kill, |harness| {
        harness.set_phase("left_waiting_on_an_approval");
        harness.submit_text("fixture tool")?;
        harness.wait_for_text(APPROVAL, STREAM)
    })?;
    let (session, _) = super::config::find_latest_session(&home)?;
    let resume = [
        "--resume",
        session.as_str(),
        "--provider",
        "xai",
        "--model",
        "grok-4.6",
    ];
    launched(runner, &home, &resume, LaunchEnd::Exit, |harness| {
        harness.set_phase("approval_first");
        // The replay's end opens the approval and brings the question in
        // one batch, so the approval on screen means the question waited.
        harness.wait_for_text(APPROVAL, STREAM)?;
        ensure!(
            !harness.screen().contains_text("Switch to xai/grok-4.6?"),
            "the launch's question replaced the approval"
        );
        harness.set_phase("then_the_question");
        harness.wait_for_text("Enter confirm", SETTLE)?;
        // Allow once, the first choice.
        harness.inject_key(&Key::Up)?;
        harness.inject_key(&Key::Up)?;
        harness.wait_for_text("→ Allow once", SETTLE)?;
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text("Switch to xai/grok-4.6?", SETTLE)?;
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text("✓ handoff openai/gpt-5.5 → xai/grok-4.6", STREAM)?;
        Ok(())
    })
}
