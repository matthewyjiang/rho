//! Two live clients and their next worker on the same matrix daemon.

use anyhow::{ensure, Context, Result};

use super::{
    assert_helpers::wait_for_turn_completion_after, daemon_resume::write_daemon_config,
    release_fixture, SETTLE, STARTUP, STREAM,
};
use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    harness::PtyHarness,
    keys::Key,
    pty::PtySize,
    scenario::{Scenario, ScenarioOutcome, ScenarioRunner},
};

pub(super) const SCENARIO: Scenario = Scenario::new(
    "child_sessions_follow_live",
    "Change child sessions during a turn and follow through to the next worker",
    PtySize { rows: 48, cols: 80 },
    &[],
    /*smoke*/ false,
);

const INHERITED: &str = "Inherited from Fixture session title";

const CLASSIFIER: &str = r#"
[internal_agents.permission-classifier]
provider = "openai"
model = "gpt-5.5"
auth = "api-key"
"#;

const LEVELS: &str = r#"
[models."openai/gpt-5.5"]
supported_reasoning_levels = ["low", "medium", "high"]
"#;

pub(super) fn run(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    let home = IsolatedHome::new()?;
    write_daemon_config(&home)?;
    std::fs::write(home.config_path.with_file_name("models.toml"), LEVELS)?;
    let plan = RhoLaunchPlan::matrix(&runner.binary, &home, SCENARIO.size)
        .with_env("OPENAI_API_KEY", "sk-test-matrix");
    let spawn = |plan: &RhoLaunchPlan| -> Result<PtyHarness> {
        let mut tui = PtyHarness::spawn_named(plan, SCENARIO.id)?;
        tui.enable_timing(runner.record_timing);
        if let Some(root) = &runner.artifact_root {
            tui.set_artifact_writer(ArtifactWriter::new(root));
        }
        Ok(tui)
    };
    let mut lead = spawn(&plan)?;
    let result = (|| -> Result<()> {
        lead.wait_for_text("gpt-5.5", STARTUP)?;
        let id = start_child(&mut lead, "orchestrator")?;
        lead.wait_for_text("session titled: Fixture session title", STREAM)?;
        let mut follower = spawn(&plan.clone().with_arg("--resume").with_arg(&id))?;
        follower.wait_for_text("fixture response: orchestrator", STARTUP)?;
        follower.submit_text("/child-sessions")?;
        follower.wait_for_text(INHERITED, SETTLE)?;
        row(&mut follower, "Model", "Default")?;
        // Without a classifier model the daemon lists no Auto.
        follower.inject_key(&Key::Up)?;
        follower.inject_key(&Key::Enter)?;
        follower.wait_for_text("Child sessions · Permission mode", SETTLE)?;
        follower.wait_for_screen("modes without Auto", SETTLE, |screen| {
            auto_line(&screen.contents()).is_none()
        })?;
        follower.inject_key(&Key::Esc)?;
        follower.wait_for_text(INHERITED, SETTLE)?;

        let config = std::fs::read_to_string(&home.config_path)?;
        // The offline catalog has one model, so this default has no known
        // levels and the page offers them all.
        let other_default = config.replace("gpt-5.5", "gpt-6.3-astra");
        std::fs::write(&home.config_path, format!("{other_default}{CLASSIFIER}"))?;
        lead.submit_text("fixture gated reply")?;
        lead.wait_for_text("reply waiting for release", STREAM)?;
        lead.submit_text("/child-sessions")?;
        row(&mut lead, "Model", "Default")?;
        lead.inject_key(&Key::Down)?;
        lead.inject_key(&Key::Enter)?;
        lead.wait_for_text("Extra high", SETTLE)?;
        lead.inject_key(&Key::Esc)?;
        lead.wait_for_text_gone("Extra high", SETTLE)?;
        pick(&mut lead, "Reasoning", "Max")?;
        lead.inject_key(&Key::Up)?;
        pick(&mut lead, "Model", "gpt-5.5")?;
        row(&mut follower, "Model", "gpt-5.5")?;
        // This model lacks Max. Enter on the page as it opens keeps it.
        lead.inject_key(&Key::Down)?;
        pick(&mut lead, "Reasoning", "")?;
        row(&mut lead, "Reasoning", "Max")?;
        pick(&mut lead, "Reasoning", "High")?;
        row(&mut follower, "Reasoning", "High")?;

        lead.inject_key(&Key::Down)?;
        pick(&mut lead, "Permission mode", "Auto")?;
        row(&mut follower, "Permission mode", "Auto")?;
        // The follower's list still lacks Auto, but the saved one shows.
        follower.inject_key(&Key::Enter)?;
        follower.wait_for_screen("saved Auto", SETTLE, |screen| {
            auto_line(&screen.contents()).is_some_and(|line| line.contains("selected"))
        })?;
        follower.inject_key(&Key::Esc)?;
        follower.wait_for_text(INHERITED, SETTLE)?;

        follower.inject_key(&Key::Up)?;
        pick(&mut follower, "Reasoning", "Low")?;
        follower.wait_for_text("Overridden", SETTLE)?;
        follower.assert_screen_contains("Remove override")?;
        // The classifier is gone again. A refusal leaves the old value in place
        // and must not leave the page looking like a write is still pending.
        std::fs::write(&home.config_path, &config)?;
        lead.inject_key(&Key::Enter)?;
        lead.wait_for_text("Child sessions · Permission mode", SETTLE)?;
        lead.type_into_field("Auto")?;
        lead.inject_key(&Key::Enter)?;
        lead.wait_for_text("could not change child settings", SETTLE)?;
        lead.assert_screen_lacks("Saving…")?;
        lead.inject_key(&Key::Up)?;
        lead.wait_for_text_gone("could not change child settings", SETTLE)?;
        lead.inject_key(&Key::Down)?;
        row(&mut lead, "Permission mode", "Auto")?;
        pick(&mut lead, "Permission mode", "Supervised")?;
        follower.inject_key(&Key::Down)?;
        follower.inject_key(&Key::Down)?;
        follower.inject_key(&Key::Enter)?;
        follower.wait_for_text(INHERITED, SETTLE)?;
        follower.wait_for_text_gone("Remove override", SETTLE)?;
        row(&mut follower, "Reasoning", "High")?;
        row(&mut follower, "Permission mode", "Supervised")?;
        follower.inject_key(&Key::Esc)?;
        follower.wait_for_text_gone(INHERITED, SETTLE)?;
        follower.assert_screen_contains("Bypass ·")?;
        follower.assert_screen_contains("gpt-5.5")?;

        // Make the config fallback different from the pick before the next
        // worker starts.
        std::fs::write(&home.config_path, other_default)?;
        // Keep the lead's turn gated until the new session has actually run.
        let id = start_child(&mut follower, "worker")?;
        let mut worker = spawn(&plan.with_arg("--resume").with_arg(&id))?;
        worker.wait_for_text("fixture response: worker", STARTUP)?;
        worker.wait_for_text("gpt-5.5 · high", SETTLE)?;
        worker.assert_screen_contains("Supervised ·")?;
        lead.inject_key(&Key::Esc)?;
        lead.wait_for_text_gone("Applies to new child sessions", SETTLE)?;
        release_fixture(&mut lead, ".rho-fixture-release-reply")?;
        wait_for_turn_completion_after(&mut lead, "reply completed after release")?;
        for tui in [&mut worker, &mut follower, &mut lead] {
            ensure!(
                tui.quit_with_exit_command()? == 0,
                "TUI exited unsuccessfully"
            );
        }
        Ok(())
    })();
    Ok(ScenarioOutcome {
        id: SCENARIO.id.into(),
        passed: result.is_ok(),
        message: result.err().map(|e| format!("{e:#}")).unwrap_or_default(),
        timing: lead.timing().clone(),
        artifact_dir: runner.artifact_root.clone(),
    })
}

// The starter is running (and so is the gated lead on the second call).
// Resume the sole completed session by the short id in the expanded list.
fn start_child(tui: &mut PtyHarness, prompt: &str) -> Result<String> {
    let calls = serde_json::json!([
        {"action":"new", "workspace":"$WORKSPACE", "prompt":prompt},
        {"action":"wait", "session":"$NEW", "timeout_secs":STREAM.duration.as_secs()},
        {"action":"list", "state":"completed"}
    ]);
    tui.submit_text(&format!("fixture sessions call {calls}"))?;
    wait_for_turn_completion_after(tui, "sessions calls complete: 3")?;
    tui.inject_key(&Key::Ctrl('o'))?;
    tui.wait_for_screen("completed session in list", SETTLE, |screen| {
        completed_id(&screen.contents()).is_some()
    })?;
    completed_id(&tui.screen().contents())
        .map(str::to_owned)
        .context("missing completed child in session list")
}

fn completed_id(screen: &str) -> Option<&str> {
    screen.lines().find_map(|line| {
        line.trim()
            .strip_prefix("completed  ")?
            .split_whitespace()
            .next()
    })
}

fn auto_line(screen: &str) -> Option<&str> {
    screen
        .lines()
        .find(|line| line.split_whitespace().any(|word| word == "Auto"))
}

fn pick(tui: &mut PtyHarness, field: &str, value: &str) -> Result<()> {
    tui.inject_key(&Key::Enter)?;
    let title = format!("Child sessions · {field}");
    tui.wait_for_text(&title, SETTLE)?;
    tui.type_into_field(value)?;
    tui.inject_key(&Key::Enter)?;
    tui.wait_for_text_gone(&title, SETTLE)?;
    row(tui, field, value)?;
    tui.wait_for_text_gone("Saving…", SETTLE)
}

fn row(tui: &mut PtyHarness, field: &str, value: &str) -> Result<()> {
    tui.wait_for_screen(&format!("{field}: {value}"), SETTLE, |screen| {
        screen
            .contents()
            .lines()
            .any(|line| line.contains(field) && line.to_lowercase().contains(&value.to_lowercase()))
    })
}
