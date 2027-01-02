//! `show_header_hints` in `clients/tui.toml` hides the session header hint block at startup,
//! and the daemon `/config` toggle brings it back live.

use std::{fs::OpenOptions, io::Write};

use anyhow::Result;

use crate::{
    env::IsolatedHome,
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, Step},
};

use super::{
    daemon_config::toggle_display_setting, daemon_resume::write_daemon_config, DEFAULT_SIZE,
    SETTLE, STARTUP,
};

/// A ready-session hint line; present only while header hints are shown.
const HINT_TEXT: &str = "Show available commands";
/// The header's brand line, rendered regardless of hint visibility.
const BRAND_TEXT: &str = "rho  v";

// Covers: config-disabled header hints stay off at startup, and the /config
// Display toggle restores them without a restart.
// Owner: interactive TUI. The header cache must rebuild on the toggle.
pub(super) const HEADER_HINTS_SCENARIO: Scenario = Scenario::new(
    "header_hints_toggle",
    "Hide header hints from config at startup, then show them from /config",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "Bypass ·",
            timeout: STARTUP,
        },
        Step::Phase("hidden_at_startup"),
        Step::Custom(assert_hints_hidden),
        Step::Phase("shown_after_toggle"),
        Step::Custom(toggle_hints_on),
        Step::Phase("resize_with_remapped_keys"),
        Step::Custom(resize_docks),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(setup_hidden_hints)
.with_env(&[("OPENAI_API_KEY", "sk-test-matrix")]);

fn setup_hidden_hints(home: &IsolatedHome) -> Result<()> {
    write_daemon_config(home)?;
    std::fs::write(
        &home.tui_path,
        "[keybindings]\ntoggle_left_panel = \"alt+n\"\ntoggle_right_panel = \"alt+b\"\nnarrow_panel = \"alt+i\"\nwiden_panel = \"alt+w\"\n",
    )?;
    writeln!(
        OpenOptions::new()
            .append(true)
            .open(&home.client_settings_path)?,
        "show_header_hints = false"
    )?;
    Ok(())
}

fn assert_hints_hidden(harness: &mut PtyHarness) -> Result<()> {
    // The brand line proves the header rendered, so absence means hidden.
    harness.wait_for_text(BRAND_TEXT, SETTLE)?;
    harness.wait_for_text_gone(HINT_TEXT, SETTLE)
}

fn toggle_hints_on(harness: &mut PtyHarness) -> Result<()> {
    toggle_display_setting(harness, "header", "header hints: on")?;
    harness.wait_for_text(HINT_TEXT, SETTLE)?;
    for (key, action) in [
        ("alt+n", "Toggle left panel"),
        ("alt+b", "Toggle right panel"),
    ] {
        anyhow::ensure!(
            harness
                .screen()
                .rows_text()
                .iter()
                .any(|line| line.trim_start().starts_with(key) && line.contains(action)),
            "missing shortcut for {action}: {}",
            harness.screen().contents()
        );
    }
    Ok(())
}

// Covers: the configured chords must reach the focused pane, even in the
// Sessions filter. A right panel widens in the opposite direction.
fn resize_docks(harness: &mut PtyHarness) -> Result<()> {
    harness.resize_and_wait_repaint(37, 148)?;
    for (toggle, title, direction) in [('n', "+ New", 1), ('b', "Nothing in the background", -1)] {
        harness.inject_key(&Key::Alt(toggle))?;
        harness.wait_for_text(title, SETTLE)?;
        let border = |screen: &crate::screen::ScreenModel| {
            screen.rows_text()[0].chars().position(|c| c == '│')
        };
        let initial = border(harness.screen())
            .ok_or_else(|| anyhow::anyhow!("missing divider beside {title}"))?;
        harness.inject_key(&Key::Alt('w'))?;
        harness.wait_for_screen("wider panel", SETTLE, |screen| {
            border(screen).is_some_and(|col| (col as isize - initial as isize) * direction > 0)
        })?;
        let widened = border(harness.screen());
        // At 100 columns both panels are already at their maximum. A no-op
        // there must not replace the width saved for the larger terminal.
        harness.resize_and_wait_repaint(37, 100)?;
        harness.inject_key(&Key::Alt('w'))?;
        harness.inject_key(&Key::Alt(toggle))?;
        harness.wait_for_text_gone(title, SETTLE)?;
        harness.resize_and_wait_repaint(37, 148)?;
        harness.inject_key(&Key::Alt(toggle))?;
        harness.wait_for_text(title, SETTLE)?;
        anyhow::ensure!(
            border(harness.screen()) == widened,
            "lost saved width of {title}"
        );
        harness.inject_key(&Key::Alt('i'))?;
        harness.wait_for_screen("original panel width", SETTLE, |screen| {
            border(screen) == Some(initial)
        })?;
        harness.inject_key(&Key::Alt(toggle))?;
        harness.wait_for_text_gone(title, SETTLE)?;
    }
    Ok(())
}
