//! `/config` and `/advisor` change settings through the daemon (#1720).

use anyhow::{ensure, Result};

use super::{daemon_resume::write_daemon_config, DEFAULT_SIZE, SETTLE, STARTUP, STREAM};
use crate::{
    env::IsolatedHome,
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, Step},
    PtySize,
};

const ENV: &[(&str, &str)] = &[
    ("OPENAI_API_KEY", "sk-test-matrix"),
    ("XAI_API_KEY", "fixture-xai-key"),
];
const ROOT_TITLE: &str = "Config · saves automatically";
/// Zen's stand-in for the fixture tool's card.
const ZEN_SUMMARY: &str = "⋯ 1 tool call";

/// Opens `/config`, then the settings category whose row `filter` finds.
pub(super) fn open_category(harness: &mut PtyHarness, filter: &str, row: &str) -> Result<()> {
    harness.submit_text("/config")?;
    harness.wait_for_text(ROOT_TITLE, SETTLE)?;
    harness.type_into_field(filter)?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text(row, SETTLE)
}

/// Back out of a category page and the root.
pub(super) fn close_config(harness: &mut PtyHarness) -> Result<()> {
    harness.inject_key(&Key::Esc)?;
    harness.wait_for_text(ROOT_TITLE, SETTLE)?;
    harness.inject_key(&Key::Esc)?;
    harness.wait_for_text_gone(ROOT_TITLE, SETTLE)
}

/// Flips the Display setting `filter` finds with Enter (Space would type
/// into the filter); `status` is the status the write reports.
pub(super) fn toggle_display_setting(
    harness: &mut PtyHarness,
    filter: &str,
    status: &str,
) -> Result<()> {
    open_category(harness, "display", "Zen mode")?;
    harness.type_into_field(filter)?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text(status, SETTLE)?;
    close_config(harness)
}

fn zen_condenses_the_tool_card(harness: &mut PtyHarness) -> Result<()> {
    ensure!(
        !harness.screen().contains_text(ZEN_SUMMARY),
        "zen is off, so the tool card shows in full:\n{}",
        harness.screen().contents()
    );
    open_category(harness, "display", "Zen mode")?;
    harness.type_into_field("zen")?;
    // Its own flips leave the row selected.
    for state in ["on", "off", "on"] {
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_screen("the zen row shows the flip", SETTLE, |screen| {
            (screen.rows_text().iter())
                .any(|row| row.contains("Zen mode") && row.trim_end().ends_with(state))
        })?;
    }
    close_config(harness)?;
    // Only the daemon's change notification applies the setting, so this
    // fails unless the write round-trips and re-renders the transcript.
    harness.wait_for_text(ZEN_SUMMARY, SETTLE)
}

/// The threshold's editor, while no target is set.
const EDIT_THRESHOLD: &str = "edit compact threshold (1–100 %, empty for Automatic)";

fn compact_threshold_shows(harness: &mut PtyHarness, value: &str) -> Result<()> {
    harness.wait_for_screen("the threshold row shows its value", SETTLE, |screen| {
        (screen.rows_text().iter())
            .any(|row| row.contains("Compact threshold") && row.contains(value))
    })
}

fn set_compact_threshold(harness: &mut PtyHarness) -> Result<()> {
    open_category(harness, "context", "Compact threshold")?;
    compact_threshold_shows(harness, "Automatic")?;
    harness.type_into_field("threshold")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text(EDIT_THRESHOLD, SETTLE)?;
    harness.type_into_field("61")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("compact threshold: 61%; applies next turn", SETTLE)?;
    // The row's own badge changes with the daemon's notification.
    compact_threshold_shows(harness, "61%")?;
    // A value past the range reaches the daemon, which refuses it.
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text(EDIT_THRESHOLD, SETTLE)?;
    harness.inject_key(&Key::End)?;
    for _ in 0..2 {
        harness.inject_key(&Key::Backspace)?;
    }
    harness.type_into_field("101")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text(
        "could not save compact threshold: must be at most 100",
        SETTLE,
    )?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text(EDIT_THRESHOLD, SETTLE)?;
    harness.inject_key(&Key::End)?;
    for _ in 0..2 {
        harness.inject_key(&Key::Backspace)?;
    }
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("compact threshold: Automatic; applies next turn", SETTLE)?;
    compact_threshold_shows(harness, "Automatic")?;
    close_config(harness)
}

fn turn_the_agent_cap_off(harness: &mut PtyHarness) -> Result<()> {
    // Every agent page matches "agent"; only this one has Delegation, and only
    // the open page shows its Subagents section.
    open_category(harness, "delegation", "Subagents")?;
    harness.type_into_field("concurrent agents")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("edit concurrent agents (1–512 or unlimited)", SETTLE)?;
    harness.inject_key(&Key::End)?;
    for _ in 0..2 {
        harness.inject_key(&Key::Backspace)?;
    }
    harness.type_into_field("unlimited")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_screen("the agents row shows no cap", SETTLE, |screen| {
        screen
            .rows_text()
            .iter()
            // The help beside the row quotes the word; its badge does not.
            .map(|row| row.replace("\"unlimited\"", ""))
            .any(|row| row.contains("Concurrent agents") && row.contains("unlimited"))
    })?;
    close_config(harness)
}

/// The composer rule's vim mode marker.
const VIM_INSERT: &str = "INSERT";

fn editing_mode_and_its_default(harness: &mut PtyHarness) -> Result<()> {
    open_category(harness, "display", "Zen mode")?;
    harness.type_into_field("editing")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("Editing mode · Type to search", SETTLE)?;
    harness.type_into_field("vim")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("editing mode: Vim", SETTLE)?;
    close_config(harness)?;
    harness.wait_for_text(VIM_INSERT, SETTLE)?;

    // The page opens on the value in force, so Enter keeps vim.
    open_category(harness, "display", "Zen mode")?;
    harness.type_into_field("editing")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("Default (Default)", SETTLE)?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("editing mode: Vim", SETTLE)?;
    close_config(harness)?;
    harness.wait_for_text(VIM_INSERT, SETTLE)?;

    // Once the file sets it, the page offers the default back.
    open_category(harness, "display", "Zen mode")?;
    harness.type_into_field("editing")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("Default (Default)", SETTLE)?;
    // `default` leaves the plain choice, then the reset row below it.
    harness.type_into_field("default")?;
    harness.inject_key(&Key::Down)?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("editing mode: default", SETTLE)?;
    close_config(harness)?;
    harness.wait_for_text_gone(VIM_INSERT, SETTLE)
}

fn lowering_prompt_history_asks_first(harness: &mut PtyHarness) -> Result<()> {
    // Opens the limit's editor on the selected row and enters 10.
    let lower = |harness: &mut PtyHarness| -> Result<()> {
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text("edit prompt history limit", SETTLE)?;
        harness.inject_key(&Key::End)?;
        for _ in 0..4 {
            harness.inject_key(&Key::Backspace)?;
        }
        harness.type_into_field("10")?;
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text("Keep only the newest 10 prompts?", SETTLE)
    };
    open_category(harness, "display", "Zen mode")?;
    // A space in the filter types, rather than toggling a matching row.
    harness.type_into_field("prompt history")?;
    lower(harness)?;
    harness.inject_key(&Key::Char('n'))?;
    harness.wait_for_text_gone("Keep only the newest 10 prompts?", SETTLE)?;
    ensure!(
        !harness.screen().contains_text("prompt history limit: 10"),
        "declining sends nothing:\n{}",
        harness.screen().contents()
    );
    // Back on the page, filter and selection kept.
    lower(harness)?;
    harness.inject_key(&Key::Char('y'))?;
    harness.wait_for_text("prompt history limit: 10", SETTLE)?;

    // Raised past the default, an empty entry resets it to the default,
    // which lowers it again and so asks too.
    let enter_limit = |harness: &mut PtyHarness, text: &str| -> Result<()> {
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text("edit prompt history limit", SETTLE)?;
        harness.inject_key(&Key::End)?;
        for _ in 0..8 {
            harness.inject_key(&Key::Backspace)?;
        }
        if !text.is_empty() {
            harness.type_into_field(text)?;
        }
        harness.inject_key(&Key::Enter)
    };
    enter_limit(harness, "2000")?;
    // Only the daemon's change notification moves the limit in force.
    harness.wait_for_screen("the limit row shows 2000", SETTLE, |screen| {
        screen
            .rows_text()
            .iter()
            .any(|row| row.contains("Prompt history limit") && row.contains("2000"))
    })?;
    enter_limit(harness, "")?;
    harness.wait_for_text("Keep only the newest 1000 prompts?", SETTLE)?;
    harness.inject_key(&Key::Char('y'))?;
    harness.wait_for_text("prompt history limit: default", SETTLE)?;
    close_config(harness)
}

// Covers: a `tui` client setting changed in `/config` saves through the daemon
// and takes effect live (zen re-renders the transcript; vim mode turns on, and
// off again from the page's default row); an agent setting shows its saved
// value once the daemon confirms it, reads as automatic without one, before
// and after, and one the daemon refuses says why;
// the agent cap takes "unlimited" where the daemon says it does;
// lowering the prompt history limit asks before deleting prompts, a reset
// to a lower default included. Fails if
// `/config` edits only local state, or if a change never comes back from the
// daemon.
// Owner: interactive TUI settings screen as a daemon client
pub(super) const DAEMON_CONFIG: Scenario = Scenario::new(
    "daemon_config",
    "Toggle zen live and set the compact threshold through the daemon's settings",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "Bypass ·",
            timeout: STARTUP,
        },
        Step::SubmitText("fixture tool"),
        Step::WaitText {
            text: "tool lifecycle complete with one result",
            timeout: STREAM,
        },
        super::TURN_IDLE,
        Step::Phase("zen_through_the_daemon"),
        Step::Custom(zen_condenses_the_tool_card),
        Step::Phase("compact_threshold"),
        Step::Custom(set_compact_threshold),
        Step::Custom(turn_the_agent_cap_off),
        Step::Phase("editing_mode"),
        Step::Custom(editing_mode_and_its_default),
        Step::Phase("prompt_history_limit"),
        Step::Custom(lowering_prompt_history_asks_first),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(write_daemon_config)
.with_env(ENV);

// Covers: `/advisor on` with no advisor model asks for one, Space typing into
// that page's filter rather than choosing a model, then turns the advisor on
// with it in one write, and the loaded session's next turn gets it;
// resetting its model mid-turn turns it off in the same write, never leaving
// it on with no model, and its notice outlives the turn's end; `/advisor off`
// turns it off. Fails if the change never reaches the session, or if the turn
// resting wipes the notice of a change made during it.
// Owner: interactive TUI `/advisor` as a daemon client
pub(super) const DAEMON_ADVISOR: Scenario = Scenario::new(
    "daemon_advisor",
    "Turn the advisor on with a model through the daemon and see the next turn take it",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "Bypass ·",
            timeout: STARTUP,
        },
        // A first prompt opens the session, so the change below reaches one
        // the daemon has loaded.
        Step::SubmitText("hello"),
        Step::WaitText {
            text: "fixture response: hello",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "Type a message",
            timeout: SETTLE,
        },
        Step::SubmitText("/advisor on"),
        Step::WaitText {
            text: "Advisor model · Type to search",
            timeout: SETTLE,
        },
        Step::Phase("space_filters_a_model_page"),
        Step::Custom(space_types_into_the_model_filter),
        Step::TypeIntoField("grok-4.5"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "advisor: on; applies next turn",
            timeout: SETTLE,
        },
        // The turn holds until the scenario releases it, so the reset below
        // lands mid-turn and its notice must outlive the turn's end.
        Step::SubmitText("fixture gated reply"),
        Step::WaitText {
            text: "advisor mode on",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "reply waiting for release",
            timeout: STREAM,
        },
        Step::Phase("advisor_model_reset_during_the_turn"),
        Step::SubmitText("/advisor model"),
        Step::WaitText {
            text: "Advisor model · Type to search",
            timeout: SETTLE,
        },
        // Only the reset row reads `not set`; `default` also finds models.
        Step::TypeIntoField("not set"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: RESET_NOTICE,
            timeout: SETTLE,
        },
        Step::Custom(reset_notice_outlives_the_turn),
        // An open page re-renders once the daemon reports the write, and
        // the model and the mode change in that one report.
        Step::SubmitText("/advisor model"),
        Step::WaitText {
            text: "Advisor model · Type to search",
            timeout: SETTLE,
        },
        Step::WaitTextGone {
            text: "Default (not set)",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        // Off with no model, so turning it on asks for one; left on, the
        // toggle would turn it off instead.
        Step::SubmitText("/advisor"),
        Step::WaitText {
            text: "Advisor model · Type to search",
            timeout: SETTLE,
        },
        Step::Key(Key::Esc),
        Step::Phase("advisor_off"),
        Step::SubmitText("/advisor off"),
        Step::WaitText {
            text: "advisor mode: off; applies next turn",
            timeout: SETTLE,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(write_daemon_config)
.with_env(ENV);

const RESET_NOTICE: &str = "advisor: off, model reset; applies next turn";

/// Ends the gated turn the reset ran during. The idle composer and
/// `ready` arrive in one frame, so this fails if resting drops the notice.
fn reset_notice_outlives_the_turn(harness: &mut PtyHarness) -> Result<()> {
    super::release_fixture(harness, ".rho-fixture-release-reply")?;
    harness.wait_for_screen(
        "the turn rests with the reset notice still up",
        SETTLE,
        |screen| {
            screen.turn_ended_after("reply completed after release")
                && screen.contains_text(RESET_NOTICE)
        },
    )
}

/// Space on a model page types into its filter rather than choosing the
/// highlighted model, then the filter clears again.
fn space_types_into_the_model_filter(harness: &mut PtyHarness) -> Result<()> {
    harness.type_into_field("grok ")?;
    ensure!(
        harness.screen().contains_text("Advisor model")
            && !harness.screen().contains_text("advisor: on"),
        "Space chose a model:\n{}",
        harness.screen().contents()
    );
    for _ in 0.."grok ".len() {
        harness.inject_key(&Key::Backspace)?;
    }
    Ok(())
}

const CHORDS: &str = "# mine\n[keybindings]\nsearch_transcript = \"ctrl+f\" # keep\n";

fn setup_broken_theme(home: &IsolatedHome) -> Result<()> {
    write_daemon_config(home)?;
    let themes = home.rho_home().join("themes");
    std::fs::create_dir_all(&themes)?;
    std::fs::write(themes.join("broken.json"), "{bad")?;
    std::fs::write(&home.tui_path, CHORDS)?;
    Ok(())
}

fn a_refusal_shows_on_the_page(harness: &mut PtyHarness) -> Result<()> {
    // Hidden row data holds "agent" too; only the category shows it.
    open_category(harness, "Agent", "Permission mode")?;
    harness.wait_for_text("Agent · Type to search", SETTLE)?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("Permission mode · Type to search", SETTLE)?;
    harness.type_into_field("Auto")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_screen("the open page says why", SETTLE, |screen| {
        let rows = screen.rows_text();
        let row = |text: &str| rows.iter().position(|row| row.contains(text));
        row("Permission classifier model")
            .zip(row("could not save permission mode: auto needs"))
            .zip(row("Agent · Type to search"))
            .is_some_and(|((setting, error), footer)| setting < error && error < footer)
    })?;
    ensure!(
        !harness.screen().contains_text("permission mode: Auto"),
        "a refused change reads as saved:\n{}",
        harness.screen().contents()
    );
    close_config(harness)
}

fn the_status_line_follows_the_default_model(harness: &mut PtyHarness) -> Result<()> {
    open_category(harness, "^models", "Conversation model")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("Conversation model · Type to search", SETTLE)?;
    harness.type_into_field("grok-4.5")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("Models · Type to search", SETTLE)?;
    close_config(harness)?;
    harness.wait_for_screen("the status line names the new default", SETTLE, |screen| {
        screen
            .rows_text()
            .iter()
            .any(|row| row.contains("Bypass ·") && row.contains("grok-4.5"))
    })
}

fn a_theme_is_saved(harness: &mut PtyHarness) -> Result<()> {
    let tui_toml = harness
        .working_directory()
        .and_then(std::path::Path::parent)
        .ok_or_else(|| anyhow::anyhow!("matrix workspace has no isolated home parent"))?
        .join("home/.rho/tui.toml");
    harness.submit_text("/theme")?;
    harness.wait_for_text("Enter apply", SETTLE)?;
    // Raw text on the terminal is on no frame, so the bytes tell.
    ensure!(
        !String::from_utf8_lossy(harness.raw_output()).contains("broken.json"),
        "the broken theme file printed over the screen:\n{}",
        harness.screen().contents()
    );
    harness.type_into_field("broken")?;
    harness.wait_for_text("Enter unavailable", SETTLE)?;
    harness.wait_for_text("invalid", SETTLE)?;
    for _ in 0.."broken".len() {
        harness.inject_key(&Key::Backspace)?;
    }
    harness.type_into_field("dracula")?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("theme: Dracula", SETTLE)?;
    let saved = std::fs::read_to_string(&tui_toml)?;
    ensure!(
        saved == format!("theme = \"dracula\"\n{CHORDS}"),
        "tui.toml after choosing a theme:\n{saved}"
    );
    Ok(())
}

// Covers: a change the daemon refuses shows why on the open page at 80x24
// and never reads as saved; `/config` search finds the category it names;
// the status line of a session without a prompt follows the default model;
// `/theme` saves its choice and marks a broken theme file instead of
// printing over the screen.
// Owner: interactive TUI settings screen
pub(super) const CONFIG_FEEDBACK: Scenario = Scenario::new(
    "config_feedback",
    "Show refused settings, the new default model, and a saved theme as they are",
    PtySize { rows: 24, cols: 80 },
    &[
        Step::WaitText {
            text: "Bypass ·",
            timeout: STARTUP,
        },
        Step::Phase("refused_change"),
        Step::Custom(a_refusal_shows_on_the_page),
        Step::Phase("default_model"),
        Step::Custom(the_status_line_follows_the_default_model),
        Step::Phase("theme"),
        Step::Custom(a_theme_is_saved),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(setup_broken_theme)
.with_env(ENV);
