use super::*;

// Covers: a resumed daemon session whose history another model wrote, which
// its model cannot read, hands the conversation off before the first
// prompt's turn: the TUI follows the turn while the summary is written,
// shows the compaction, then the answer. Esc during that handoff cancels the
// turn, and the prompt comes back into the composer.
// Owner: interactive TUI as a daemon client
pub(super) const SCENARIO: crate::scenario::Scenario = crate::scenario::Scenario::new(
    "daemon_handoff_gate",
    "Hand off a resumed session's unreadable history before its first turn",
    SIZE,
    &[],
    /*smoke*/ false,
);

const SIZE: crate::pty::PtySize = crate::pty::PtySize {
    rows: 24,
    cols: 100,
};

const HANDED_OFF_PROMPT: &str = "prompt after the handoff";
const CANCELLED_PROMPT: &str = "prompt whose handoff is cancelled";
/// The fixture holds a summary request for a conversation that has this
/// until it is cancelled (`tui_fixture::compact::held_summary`).
const SUMMARY_UNTIL_CANCEL: &str = "fixture summary until cancel";

/// Starts a session that sends `prompt`, then rewrites its saved answer as
/// one an Anthropic model wrote, with native context its OpenAI model
/// cannot read. Returns the session's id.
fn seed_session(
    runner: &crate::scenario::ScenarioRunner,
    home: &crate::env::IsolatedHome,
    prompt: &str,
) -> anyhow::Result<String> {
    use crate::{artifacts::ArtifactWriter, env::RhoLaunchPlan, harness::PtyHarness};

    let plan = RhoLaunchPlan::matrix(&runner.binary, home, SIZE)
        .with_env("OPENAI_API_KEY", "sk-test-matrix");
    let mut seed = PtyHarness::spawn_named(&plan, "handoff_gate_seed")?;
    seed.enable_timing(runner.record_timing);
    if let Some(root) = &runner.artifact_root {
        seed.set_artifact_writer(ArtifactWriter::new(root));
    }
    let result = (|| -> anyhow::Result<()> {
        seed.wait_for_text("gpt-5.5", STARTUP)?;
        seed.submit_text(prompt)?;
        seed.wait_for_text(&format!("fixture response: {prompt}"), STREAM)?;
        let code = seed.quit_with_exit_command()?;
        anyhow::ensure!(code == 0, "seed session exited with code {code}");
        Ok(())
    })();
    if seed.is_running() {
        let _ = seed.kill();
    }
    result?;
    let (session_id, session_path) = config::find_latest_session(home)?;
    // The daemon that hosted the seed still holds the session it saved.
    home.stop_daemon();
    inject_unreadable_provider_context(&session_path)?;
    Ok(session_id)
}

/// Resumes `session_id` and runs `steps` against it, then quits.
fn resumed(
    runner: &crate::scenario::ScenarioRunner,
    home: &crate::env::IsolatedHome,
    session_id: &str,
    steps: impl FnOnce(&mut crate::harness::PtyHarness) -> anyhow::Result<()>,
) -> anyhow::Result<crate::harness::PtyHarness> {
    use crate::{artifacts::ArtifactWriter, env::RhoLaunchPlan, harness::PtyHarness};

    let plan = RhoLaunchPlan::matrix(&runner.binary, home, SIZE)
        .with_env("OPENAI_API_KEY", "sk-test-matrix")
        .with_arg("--resume")
        .with_arg(session_id);
    let mut harness = PtyHarness::spawn_named(&plan, SCENARIO.id)?;
    harness.enable_timing(runner.record_timing);
    if let Some(root) = &runner.artifact_root {
        harness.set_artifact_writer(ArtifactWriter::new(root));
    }
    let result = (|| -> anyhow::Result<()> {
        harness.wait_for_text("Type a message", STARTUP)?;
        steps(&mut harness)?;
        let code = harness.quit_with_exit_command()?;
        anyhow::ensure!(code == 0, "session exited with code {code}");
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

pub(super) fn run_handoff_gate(
    runner: &crate::scenario::ScenarioRunner,
) -> anyhow::Result<crate::scenario::ScenarioOutcome> {
    use crate::{env::IsolatedHome, scenario::ScenarioOutcome};

    let home = IsolatedHome::new()?;
    let result = (|| -> anyhow::Result<crate::harness::PtyHarness> {
        let session_id = seed_session(runner, &home, "hello there")?;
        resumed(runner, &home, &session_id, |harness| {
            harness.set_phase("first_prompt_hands_off");
            harness.submit_text(HANDED_OFF_PROMPT)?;
            harness.wait_for_text(&format!("fixture response: {HANDED_OFF_PROMPT}"), STREAM)?;
            // The handoff's compaction card, above the prompt it ran for.
            harness
                .assert_screen_contains("✓ handoff anthropic/claude-fable-5 → openai/gpt-5.5")?;
            Ok(())
        })?;

        let session_id = seed_session(runner, &home, SUMMARY_UNTIL_CANCEL)?;
        resumed(runner, &home, &session_id, |harness| {
            harness.set_phase("tui_follows_the_handoff");
            harness.submit_text(CANCELLED_PROMPT)?;
            harness.wait_for_text("writing the summary…", SETTLE)?;
            harness.set_phase("esc_cancels_the_handoff");
            harness.inject_key(&Key::Esc)?;
            // The handoff's card ends cancelled, and the prompt that waited
            // for it is back in the composer.
            harness.wait_for_text("└ cancelled", SETTLE)?;
            super::assert_helpers::wait_for_composer(harness, CANCELLED_PROMPT)?;
            harness.inject_key(&Key::Ctrl('c'))?;
            harness.wait_for_text("Type a message", SETTLE)?;
            Ok(())
        })
    })();

    Ok(match result {
        Ok(harness) => ScenarioOutcome {
            id: SCENARIO.id.into(),
            passed: true,
            message: "ok".into(),
            timing: harness.timing().clone(),
            artifact_dir: None,
        },
        Err(error) => ScenarioOutcome {
            id: SCENARIO.id.into(),
            passed: false,
            message: format!("{error:#}"),
            timing: Default::default(),
            artifact_dir: runner.artifact_root.clone(),
        },
    })
}

/// Rewrites the session file at `path` so every assistant message is one an
/// Anthropic model wrote, with native context the session's OpenAI model
/// cannot read, while the session itself stays on OpenAI.
fn inject_unreadable_provider_context(path: &std::path::Path) -> anyhow::Result<()> {
    use std::fs;

    let raw = fs::read_to_string(path)?;
    let mut out = Vec::new();
    let mut rewritten = 0usize;
    for line in raw.lines() {
        let mut value: serde_json::Value = serde_json::from_str(line)?;
        rewritten += rewrite_history_tree(&mut value);
        out.push(serde_json::to_string(&value)?);
    }
    anyhow::ensure!(
        rewritten > 0,
        "could not rewrite any assistant messages in {}",
        path.display()
    );
    fs::write(path, out.join("\n") + "\n")?;
    Ok(())
}

fn rewrite_history_tree(value: &mut serde_json::Value) -> usize {
    let mut count = 0;
    match value {
        serde_json::Value::Object(map) => {
            // Full snapshots carry `history`; later commits after a baseline
            // carry `appended_history`.
            for key in ["history", "appended_history"] {
                if let Some(history) = map.get_mut(key).and_then(|h| h.as_array_mut()) {
                    count += history
                        .iter_mut()
                        .filter_map(|item| rewrite_message_value(item).then_some(()))
                        .count();
                }
            }
            if let Some(display) = map
                .get_mut("display_messages")
                .and_then(|h| h.as_array_mut())
            {
                count += display
                    .iter_mut()
                    .filter_map(|item| item.get_mut("message"))
                    .filter_map(|message| rewrite_message_value(message).then_some(()))
                    .count();
            }
            for child in map.values_mut() {
                count += rewrite_history_tree(child);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items.iter_mut() {
                count += rewrite_history_tree(item);
            }
        }
        _ => {}
    }
    count
}

fn rewrite_message_value(value: &mut serde_json::Value) -> bool {
    let is_assistant = value.get("Assistant").is_some() || value.get("EnrichedAssistant").is_some();
    if !is_assistant {
        return false;
    }
    let writer = serde_json::json!({
        "provider": "anthropic",
        "api": "messages",
        "model": "claude-fable-5"
    });
    *value = serde_json::json!({
        "EnrichedAssistant": {
            "content": [{"Text": "prior answer"}],
            "provenance": writer,
            "provider_context": [{
                "identity": writer,
                "kind": "anthropic_message",
                "data": {"opaque": true}
            }]
        }
    });
    true
}
