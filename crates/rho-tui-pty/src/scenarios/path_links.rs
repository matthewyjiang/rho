//! Workspace file paths in the transcript link to their files.

use anyhow::{ensure, Context, Result};

use crate::{
    harness::PtyHarness,
    pty::PtySize,
    scenario::{Scenario, Step},
    screen::ScreenModel,
};

use super::{STARTUP, STREAM};

const LINKED: &str = "src/linked.rs:3";
const MISSING: &str = "src/missing.rs";

// Covers: a path naming a workspace file is drawn as an OSC 8 `file://`
// link over exactly its text, in the user message and in the reply once it
// ends, with its folders and line dimmer than its name; a path naming no
// file stays plain.
// Owner: interactive TUI; unit tests cover parsing, layout, and the OSC 8
// writer, not the check, re-render, and frame handoff between them.
pub(super) const PATH_LINKS_SCENARIO: Scenario = Scenario::new(
    "transcript_path_links",
    "Link transcript paths that name workspace files",
    PtySize { rows: 24, cols: 80 },
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::Custom(assert_path_links),
        Step::ExitCommand,
    ],
    /* smoke */ false,
);

fn assert_path_links(harness: &mut PtyHarness) -> Result<()> {
    let workspace = harness
        .working_directory()
        .context("the session runs in a workspace")?
        .to_path_buf();
    std::fs::create_dir_all(workspace.join("src"))?;
    std::fs::write(workspace.join("src/linked.rs"), "fn main() {}\n")?;
    let url_end = "/src/linked.rs";

    harness.submit_text(&format!("see `{LINKED}` and {MISSING}"))?;
    harness.wait_for_screen(
        "the path linked in the message and the reply",
        STREAM,
        |screen| {
            let mentions = text_positions(screen, LINKED);
            mentions.len() == 2
                && mentions
                    .iter()
                    .all(|&(row, column)| linked_at(screen, row, column, url_end))
        },
    )?;

    let screen = harness.screen();
    ensure!(
        screen
            .hyperlinks()
            .iter()
            .all(|link| !link.url.contains("missing")),
        "a path naming no file was linked:\n{}",
        screen.debug_dump()
    );
    let &(row, column) = text_positions(screen, LINKED)
        .last()
        .context("the reply mentions the path")?;
    let dim = |offset: u16| screen.cell(row, column + offset).map(|cell| cell.dim);
    // `src/` and `:3` are dimmer than `linked.rs`.
    ensure!(
        (dim(0), dim(4), dim(13)) == (Some(true), Some(false), Some(true)),
        "folders and line should be dim, the name not:\n{}",
        screen.debug_dump()
    );
    Ok(())
}

/// Where `needle` starts on each screen row showing it.
pub(super) fn text_positions(screen: &ScreenModel, needle: &str) -> Vec<(u16, u16)> {
    screen
        .rows_text()
        .iter()
        .enumerate()
        .filter_map(|(row, text)| {
            let start = text.find(needle)?;
            let column = text[..start].chars().count();
            Some((u16::try_from(row).ok()?, u16::try_from(column).ok()?))
        })
        .collect()
}

/// Whether the latest hyperlink written on `row` covers exactly [`LINKED`]
/// from `column`, with a URL ending in `url_end`.
fn linked_at(screen: &ScreenModel, row: u16, column: u16, url_end: &str) -> bool {
    let width = u16::try_from(LINKED.len()).unwrap_or(u16::MAX);
    screen
        .hyperlinks()
        .iter()
        .rev()
        .find(|link| link.row == row && link.columns.contains(&column))
        .is_some_and(|link| {
            link.columns == (column..column + width)
                && link.url.starts_with("file://")
                && link.url.ends_with(url_end)
        })
}
