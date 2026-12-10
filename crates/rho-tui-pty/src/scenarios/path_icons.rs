//! `icons` in `clients/tui.toml` puts a Nerd Font file-type icon before
//! linked transcript paths: always with `nerd`, never with `plain`, and with
//! `auto` when the terminal names itself as one that ships the symbols.

use std::{fs::OpenOptions, io::Write};

use anyhow::{ensure, Context, Result};

use crate::{
    env::IsolatedHome,
    harness::{PtyHarness, WaitTimeout},
    keys::MouseButton,
    pty::PtySize,
    scenario::{Scenario, Step},
    screen::ScreenModel,
};

use super::{path_links::text_positions, STARTUP, STREAM};

const SIZE: PtySize = PtySize { rows: 24, cols: 80 };
const PROMPT: &str = "see src/linked.rs:3 now";
const LINKED: &str = "src/linked.rs:3";
/// `nf-dev-rust`, the icon of a `.rs` file.
const RUST_ICON: char = '\u{e7a8}';
/// The complete OSC 52 write of `src/linked.rs:3`: a drag over the icon and
/// the path copies the path alone.
const PATH_COPY: &[u8] = b"\x1b]52;c;c3JjL2xpbmtlZC5yczoz\x1b\\";
/// A remote session copies through OSC 52 only. A local one tries the host
/// clipboard first, which accepts on a macOS runner, so no OSC 52 is written.
const OSC52_CLIPBOARD: &[(&str, &str)] = &[("SSH_TTY", "rho-pty-clipboard")];

const STEPS_SHOWN: &[Step] = &[
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Custom(assert_icon_shown),
    Step::ExitCommand,
];

const STEPS_HIDDEN: &[Step] = &[
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Custom(assert_icon_hidden),
    Step::ExitCommand,
];

// Covers: `icons = "nerd"` draws the file's icon and a no-break space before
// a linked path, outside its link, in a terminal not known to ship Nerd Font
// symbols; a drag over icon and path copies the path alone.
// Owner: interactive TUI.
pub(super) const PATH_ICONS_NERD_SCENARIO: Scenario = Scenario::new(
    "path_icons_nerd",
    "Draw file-type icons before linked paths when icons are set to nerd",
    SIZE,
    STEPS_SHOWN,
    /* smoke */ false,
)
.with_setup(setup_nerd)
.with_env(OSC52_CLIPBOARD);

// Covers: `icons = "plain"` draws no icon, even in a terminal that ships
// Nerd Font symbols; the path still links.
// Owner: interactive TUI.
pub(super) const PATH_ICONS_PLAIN_SCENARIO: Scenario = Scenario::new(
    "path_icons_plain",
    "Draw no icons when icons are set to plain, even in Ghostty",
    SIZE,
    STEPS_HIDDEN,
    /* smoke */ false,
)
.with_setup(setup_plain)
.with_env(&[("TERM_PROGRAM", "ghostty")]);

// Covers: `icons = "auto"`, the default, draws icons when the terminal's
// XTVERSION reply names kitty 0.36, which bundles the symbols, with no
// `TERM_PROGRAM`, as over SSH. Unit tests cover the rest of the rules.
// Owner: interactive TUI (startup probe to render).
pub(super) const PATH_ICONS_AUTO_SCENARIO: Scenario = Scenario::new(
    "path_icons_auto",
    "Draw icons by default when the terminal names itself kitty 0.36",
    SIZE,
    STEPS_SHOWN,
    /* smoke */ false,
)
.with_setup(setup_auto)
.with_env(OSC52_CLIPBOARD)
.with_xtversion("kitty(0.36.0)");

// Covers: minimal mode draws no icons even with `icons = "nerd"`: rows it
// wrote to scrollback cannot reflow when a path check adds an icon.
// Owner: interactive TUI (minimal mode).
pub(super) const PATH_ICONS_MINIMAL_SCENARIO: Scenario = Scenario::new(
    "path_icons_minimal",
    "Draw no icons in minimal mode, even when icons are set to nerd",
    SIZE,
    STEPS_HIDDEN,
    /* smoke */ false,
)
.with_setup(setup_minimal_nerd);

fn setup_minimal_nerd(home: &IsolatedHome) -> Result<()> {
    setup(home, Some("nerd"))?;
    writeln!(
        OpenOptions::new()
            .append(true)
            .open(&home.client_settings_path)?,
        "minimal_mode = true"
    )?;
    Ok(())
}

fn setup_nerd(home: &IsolatedHome) -> Result<()> {
    setup(home, Some("nerd"))
}

fn setup_plain(home: &IsolatedHome) -> Result<()> {
    setup(home, Some("plain"))
}

fn setup_auto(home: &IsolatedHome) -> Result<()> {
    setup(home, None)
}

/// Writes the linked file, and `icons` when set.
fn setup(home: &IsolatedHome, icons: Option<&str>) -> Result<()> {
    std::fs::create_dir_all(home.workspace.join("src"))?;
    std::fs::write(home.workspace.join("src/linked.rs"), "fn main() {}\n")?;
    if let Some(icons) = icons {
        writeln!(
            OpenOptions::new()
                .append(true)
                .open(&home.client_settings_path)?,
            "icons = \"{icons}\""
        )?;
    }
    Ok(())
}

/// Submits the prompt and waits until the reply's path links, in the last
/// frame, over exactly its text.
fn submit_and_wait_for_link(harness: &mut PtyHarness) -> Result<(u16, u16)> {
    harness.submit_text(PROMPT)?;
    harness.wait_for_screen("the reply's path linked", STREAM, |screen| {
        reply_path(screen).is_some_and(|(row, column)| linked_at(screen, row, column))
    })?;
    reply_path(harness.screen()).context("the reply shows the path")
}

fn assert_icon_shown(harness: &mut PtyHarness) -> Result<()> {
    let (row, column) = submit_and_wait_for_link(harness)?;
    let screen = harness.screen();
    // The user bar and the reply each show the whole prompt, icon included:
    // an icon must not push the row's tail out of view.
    let iconed = format!("see {RUST_ICON}\u{a0}{LINKED} now");
    let shown = text_positions(screen, &iconed).len();
    ensure!(
        shown == 2,
        "the prompt with its icon should show in the bar and the reply, not {shown} times:\n{}",
        screen.debug_dump()
    );
    let before = |offset: u16| {
        column
            .checked_sub(offset)
            .and_then(|at| screen.cell(row, at))
            .map(|cell| cell.contents)
    };
    ensure!(
        (before(2), before(1)) == (Some(RUST_ICON.to_string()), Some("\u{a0}".into())),
        "the path's icon and gap should come before it:\n{}",
        screen.debug_dump()
    );

    // SGR mouse coordinates are one-based; drag from the icon to the path's
    // last cell.
    let width = u16::try_from(LINKED.len())?;
    let copies = harness.raw_sequence_occurrences(PATH_COPY);
    harness.mouse(MouseButton::Left, column - 1, row + 1, true)?;
    harness.mouse_drag(column + width, row + 1)?;
    harness.mouse(MouseButton::Left, column + width, row + 1, false)?;
    harness.wait_for_raw_sequence_occurrences(
        PATH_COPY,
        copies + 1,
        WaitTimeout::secs(10, "the path copied without its icon"),
    )
}

fn assert_icon_hidden(harness: &mut PtyHarness) -> Result<()> {
    let (row, column) = submit_and_wait_for_link(harness)?;
    let screen = harness.screen();
    let shown = screen.rows_text().concat();
    ensure!(
        !shown.contains(RUST_ICON) && !shown.contains('\u{a0}'),
        "an icon was drawn where none should be:\n{}",
        screen.debug_dump()
    );
    let before = column
        .checked_sub(1)
        .and_then(|at| screen.cell(row, at))
        .map(|cell| cell.contents);
    // vt100 reports a written space as an empty cell.
    ensure!(
        matches!(before.as_deref(), Some("" | " ")),
        "the path should follow a plain space:\n{}",
        screen.debug_dump()
    );
    Ok(())
}

/// Where the reply's path starts: its row is the one after the prompt's.
fn reply_path(screen: &ScreenModel) -> Option<(u16, u16)> {
    let replies = text_positions(screen, "fixture response:");
    let &(reply_row, _) = replies.last()?;
    text_positions(screen, LINKED)
        .into_iter()
        .find(|&(row, _)| row == reply_row)
}

/// Whether the last frame's link on `row` covers exactly [`LINKED`] from
/// `column`.
fn linked_at(screen: &ScreenModel, row: u16, column: u16) -> bool {
    let width = u16::try_from(LINKED.len()).unwrap_or(u16::MAX);
    screen
        .hyperlinks()
        .iter()
        .any(|link| link.row == row && link.columns == (column..column + width))
}
