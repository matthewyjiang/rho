//! Resume must keep earlier transcript rows available for scrollback.

use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    harness::{PtyHarness, WaitTimeout},
    keys::{Key, MouseButton},
    pty::PtySize,
    scenario::{ScenarioOutcome, ScenarioRunner},
    screen::ScreenModel,
};

use super::{
    assert_helpers::wait_for_turn_completion_after, config, release_fixture, STARTUP, STREAM,
};

pub(super) const RESUME_SCROLLBACK_ID: &str = "resume_scrollback";

const SIZE: PtySize = PtySize {
    rows: 28,
    cols: 100,
};
const SEED_PROMPT: &str = "fixture bulk one";
const EARLY_LINE: &str = "fixture bulk one line 001";
const LATE_LINE: &str = "fixture bulk one line 180";
const WHEEL_TICKS: usize = 4;
// Brand/version row is unique to the session header. Tip copy is not locked.
const SESSION_HEADER_MARK: &str = "rho  v";
// Pinned so a search query can stop short of the full header row, which the
// find prompt therefore never echoes.
const HEADER_VERSION: &str = "9.8.7";
const HEADER_QUERY: &str = "rho  v9";
const HEADER_ROW: &str = "rho  v9.8.7";

// Covers: resume wheel scroll reaches early rows, then the session header.
// Owner: interactive TUI
// See also `run_search_phases` for find after a resume.
pub(super) fn is_resume_scrollback_scenario(name: &str) -> bool {
    name == RESUME_SCROLLBACK_ID
}

pub(super) fn run_resume_scrollback(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    let home = IsolatedHome::new()?;
    std::fs::write(
        &home.config_path,
        r#"web_search.mode = "off"

[model]
provider = "openai"
model = "gpt-5.5"
auth = "api-key"

[behavior]
permission_mode = "bypass"
credential_store = "file"
"#,
    )?;

    let seed_plan = RhoLaunchPlan::matrix(&runner.binary, &home, SIZE)
        .with_env("OPENAI_API_KEY", "sk-test-matrix");
    let mut seed = PtyHarness::spawn_named(&seed_plan, "resume_scrollback_seed")?;
    seed.enable_timing(runner.record_timing);
    if let Some(root) = &runner.artifact_root {
        seed.set_artifact_writer(ArtifactWriter::new(root));
    }
    let seed_result = (|| -> Result<()> {
        seed.wait_for_text("gpt-5.5", STARTUP)?;
        // Each bulk reply is over 21 KiB. Together they put the header
        // and first turn outside the 64 KiB reset window.
        for (prompt, last) in [
            (SEED_PROMPT, LATE_LINE),
            ("fixture bulk two", "fixture bulk two line 180"),
            (SEED_PROMPT, LATE_LINE),
        ] {
            seed.submit_text(prompt)?;
            wait_for_turn_completion_after(&mut seed, last)?;
        }
        let code = seed.quit_with_exit_command()?;
        if code != 0 {
            anyhow::bail!("seed session exited with code {code}");
        }
        Ok(())
    })();
    if let Err(error) = seed_result {
        if seed.is_running() {
            let _ = seed.kill();
        }
        return Ok(ScenarioOutcome {
            id: RESUME_SCROLLBACK_ID.into(),
            passed: false,
            message: format!("seed phase failed: {error:#}"),
            timing: seed.timing().clone(),
            artifact_dir: runner.artifact_root.clone(),
        });
    }

    let (session_id, _) = config::find_latest_session(&home)?;
    let resume_plan = RhoLaunchPlan::matrix(&runner.binary, &home, SIZE)
        .with_env("OPENAI_API_KEY", "sk-test-matrix")
        .with_arg("--resume")
        .with_arg(&session_id);
    let mut harness = PtyHarness::spawn_named(&resume_plan, RESUME_SCROLLBACK_ID)?;
    harness.enable_timing(runner.record_timing);
    if let Some(root) = &runner.artifact_root {
        harness.set_artifact_writer(ArtifactWriter::new(root));
    }
    let result = run_wheel_phases(&mut harness).and_then(|()| {
        // A fresh resume, with the view at its end again.
        let search_plan = resume_plan
            .clone()
            .with_env("RHO_TUI_DISPLAY_VERSION", HEADER_VERSION);
        harness = PtyHarness::spawn_named(&search_plan, RESUME_SCROLLBACK_ID)?;
        harness.enable_timing(runner.record_timing);
        if let Some(root) = &runner.artifact_root {
            harness.set_artifact_writer(ArtifactWriter::new(root));
        }
        run_search_phases(&mut harness)
    });
    Ok(match result {
        Ok(()) => ScenarioOutcome {
            id: RESUME_SCROLLBACK_ID.into(),
            passed: true,
            message: String::new(),
            timing: harness.timing().clone(),
            artifact_dir: runner.artifact_root.clone(),
        },
        Err(error) => {
            if harness.is_running() {
                let _ = harness.kill();
            }
            ScenarioOutcome {
                id: RESUME_SCROLLBACK_ID.into(),
                passed: false,
                message: format!("{error:#}"),
                timing: harness.timing().clone(),
                artifact_dir: runner.artifact_root.clone(),
            }
        }
    })
}

fn run_wheel_phases(harness: &mut PtyHarness) -> Result<()> {
    harness.set_phase("resumed_tail");
    harness.wait_for_text(LATE_LINE, STARTUP)?;
    harness.set_phase("wheel_mid_transcript");
    let (anchor, anchor_row) =
        top_fixture_row(harness.screen()).context("resumed tail shows no fixture rows")?;
    for _ in 0..WHEEL_TICKS {
        harness.mouse(MouseButton::WheelUp, 40, 10, true)?;
    }
    // Every tick scrolls `HISTORY_MOUSE_SCROLL_LINES` (3) rows. Waiting for the anchor line to
    // move exactly that far proves all ticks landed before checking the view.
    let scrolled_row = anchor_row + WHEEL_TICKS * 3;
    harness.wait_for_screen(
        "wheel ticks applied",
        WaitTimeout::secs(10, "resume wheel scroll"),
        |screen| {
            fixture_line_row(screen, &anchor) == Some(scrolled_row)
                || screen.contains_text(SESSION_HEADER_MARK)
        },
    )?;
    if harness.screen().contains_text(SESSION_HEADER_MARK) {
        anyhow::bail!("session header must stay off the measured resume tail");
    }
    harness.set_phase("wheel_to_early_line");
    wheel_up_until_text(harness, EARLY_LINE, STREAM)?;
    harness.set_phase("wheel_to_header");
    wheel_up_until_text(harness, SESSION_HEADER_MARK, STREAM)?;
    let code = harness.quit_with_exit_command()?;
    if code != 0 {
        anyhow::bail!("resume session exited with code {code}");
    }
    Ok(())
}

// Covers: search on a resume finds the session header, and Esc returns to the
// same rows, though older ones may have come in above meanwhile.
fn run_search_phases(harness: &mut PtyHarness) -> Result<()> {
    harness.set_phase("resumed_search_tail");
    harness.wait_for_text(LATE_LINE, STARTUP)?;
    harness.submit_text("fixture gated reply")?;
    harness.wait_for_text("reply waiting for release", STREAM)?;
    harness.inject_key(&Key::PageUp)?;
    harness.wait_for_text_gone(LATE_LINE, STREAM)?;
    let before = history_rows(harness);
    harness.set_phase("search_header");
    harness.inject_key(&Key::Ctrl('f'))?;
    harness.type_into_field(HEADER_QUERY)?;
    harness.wait_for_text(HEADER_ROW, STREAM)?;
    harness.set_phase("esc_restores_shifted_view");
    harness.inject_key(&Key::Esc)?;
    harness.wait_for_text_gone(HEADER_ROW, STREAM)?;
    let after = history_rows(harness);
    if after != before {
        anyhow::bail!(
            "Esc must restore the rows shown before search:\nbefore {before:#?}\nafter {after:#?}"
        );
    }
    harness.set_phase("reply_still_running");
    release_fixture(harness, ".rho-fixture-release-reply")?;
    harness.inject_key(&Key::CtrlEnd)?;
    harness.wait_for_text("reply completed after release", STREAM)?;
    let code = harness.quit_with_exit_command()?;
    if code != 0 {
        anyhow::bail!("resume session exited with code {code}");
    }
    Ok(())
}

/// Topmost fixture line on screen, as its `fixture bulk one line NNN:` label
/// and screen row.
fn top_fixture_row(screen: &ScreenModel) -> Option<(String, usize)> {
    screen
        .rows_text()
        .iter()
        .enumerate()
        .find_map(|(row, text)| {
            let start = text.find("fixture bulk one line ")?;
            let label = text[start..].split_once(':')?.0;
            Some((format!("{label}:"), row))
        })
}

/// Screen row showing the fixture line labeled `label`.
fn fixture_line_row(screen: &ScreenModel, label: &str) -> Option<usize> {
    screen
        .rows_text()
        .iter()
        .position(|text| text.contains(label))
}

/// Screen rows showing fixture lines, which only the transcript paints.
fn history_rows(harness: &PtyHarness) -> Vec<String> {
    harness
        .screen()
        .rows_text()
        .into_iter()
        .filter(|row| row.contains("fixture bulk one line"))
        .collect()
}

fn wheel_up_until_text(harness: &mut PtyHarness, needle: &str, timeout: WaitTimeout) -> Result<()> {
    let deadline = Instant::now() + timeout.duration;
    loop {
        harness.pump(Duration::from_millis(25));
        if harness.screen().contains_text(needle) {
            return Ok(());
        }
        if !harness.is_running() {
            anyhow::bail!("child exited before {needle:?} appeared while wheeling resume history");
        }
        if Instant::now() >= deadline {
            anyhow::bail!("timeout wheeling resume history to {needle:?}");
        }
        // Mid-pane so the event hits the transcript, not bottom chrome.
        harness.mouse(MouseButton::WheelUp, 40, 10, true)?;
    }
}
