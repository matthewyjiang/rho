//! Virtual terminal screen reconstructed from PTY output.

use std::num::NonZeroU16;

use vt100::Parser;

/// Rows the main screen keeps after they scroll off the top. The longest
/// scenario transcript (`fixture bulk one`, about 200 rows) fits several
/// times over; a scenario that outgrows it loses its oldest rows and fails
/// on them.
const SCROLLBACK_ROWS: usize = 4096;

/// What the empty composer says while no turn runs: `Esc twice to stop` replaces it
/// during one. Not in vim insert mode, where Esc has another job and this
/// text stays, so there it says nothing about the turn.
pub(crate) const IDLE_COMPOSER: &str = "Type a message";

/// Visible terminal state driven by a VT100 parser.
pub struct ScreenModel {
    parser: Parser<TerminalReplies>,
}

#[derive(Default)]
struct TerminalReplies {
    bytes: Vec<u8>,
    /// The last presented screen while a DEC 2026 synchronized update is open.
    /// A real terminal keeps showing it until the frame ends, so every reader
    /// sees whole frames rather than a half-written one.
    presented: Option<vt100::Screen>,
    /// OSC 8 hyperlinks written since the open synchronized update began,
    /// or, outside one, since the last ended.
    hyperlinks: Vec<HyperlinkWrite>,
    /// The hyperlinks the last completed synchronized update wrote; `None`
    /// before one completes.
    presented_hyperlinks: Option<Vec<HyperlinkWrite>>,
    /// The hyperlink opened and not closed yet: its URL and where it opened.
    open_hyperlink: Option<(String, (u16, u16))>,
}

/// Cells written inside one OSC 8 hyperlink: row `row`, columns `columns`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HyperlinkWrite {
    pub row: u16,
    pub columns: std::ops::Range<u16>,
    pub url: String,
}

impl vt100::Callbacks for TerminalReplies {
    /// OSC 8 `8;params;url` opens a hyperlink and an empty URL closes it.
    /// A link written over one row records the columns between the two.
    fn unhandled_osc(&mut self, screen: &mut vt100::Screen, params: &[&[u8]]) {
        let [b"8", _, url @ ..] = params else {
            return;
        };
        // A URL may itself hold `;`, which the parser split on.
        let url = String::from_utf8_lossy(&url.join(&b';')).into_owned();
        let cursor = screen.cursor_position();
        if let Some((open_url, (row, column))) = self.open_hyperlink.take() {
            if row == cursor.0 && column < cursor.1 {
                self.hyperlinks.push(HyperlinkWrite {
                    row,
                    columns: column..cursor.1,
                    url: open_url,
                });
            }
        }
        if !url.is_empty() {
            self.open_hyperlink = Some((url, cursor));
        }
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        intermediate1: Option<u8>,
        intermediate2: Option<u8>,
        params: &[&[u16]],
        command: char,
    ) {
        if intermediate1 == Some(b'?')
            && intermediate2.is_none()
            && matches!(command, 'h' | 'l')
            && params.contains(&&[2026][..])
        {
            // A begin inside an open update keeps the frame saved at the
            // first begin; Rho's synced backend sends one for a queued clear
            // and another for the draw that follows.
            if command == 'l' {
                if self.presented.take().is_some() {
                    self.presented_hyperlinks = Some(std::mem::take(&mut self.hyperlinks));
                }
            } else if self.presented.is_none() {
                self.presented = Some(screen.clone());
                self.hyperlinks.clear();
            }
        }
        // DSR 6 requests the current cursor in one-based terminal coordinates.
        // ConPTY's INHERIT_CURSOR startup waits for this reply before painting.
        if intermediate1.is_none()
            && intermediate2.is_none()
            && command == 'n'
            && params == [&[6][..]]
        {
            let (row, column) = screen.cursor_position();
            self.bytes.extend_from_slice(
                format!("\x1b[{};{}R", u32::from(row) + 1, u32::from(column) + 1).as_bytes(),
            );
        }
    }
}

/// Terminal color as recovered from the VT stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CellColor {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// One reconstructed cell, owned and free of the `vt100` type surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScreenCell {
    pub contents: String,
    pub wide: bool,
    pub wide_continuation: bool,
    pub fg: CellColor,
    pub bg: CellColor,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}

impl ScreenModel {
    pub fn new(rows: u16, cols: u16) -> Self {
        let (rows, cols) = vt100_size(rows, cols);
        Self {
            parser: Parser::new_with_callbacks(
                rows,
                cols,
                /*scrollback_len*/ SCROLLBACK_ROWS,
                TerminalReplies::default(),
            ),
        }
    }

    pub fn process(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.parser.process(bytes);
        }
    }

    /// Whether a synchronized update is still open, so readers see the frame
    /// before it rather than the bytes written since.
    pub(crate) fn frame_open(&self) -> bool {
        self.parser.callbacks().presented.is_some()
    }

    /// What a terminal honoring synchronized output would show right now.
    fn presented(&self) -> &vt100::Screen {
        self.parser
            .callbacks()
            .presented
            .as_ref()
            .unwrap_or_else(|| self.parser.screen())
    }

    /// The OSC 8 hyperlinks on the presented screen, oldest first: those the
    /// last completed synchronized update wrote, or every one written when
    /// none has completed. Rho rewrites each linked cell in every frame, so
    /// a frame's writes are the links shown, and a path redrawn plain loses
    /// its link here too.
    pub fn hyperlinks(&self) -> &[HyperlinkWrite] {
        let replies = self.parser.callbacks();
        replies
            .presented_hyperlinks
            .as_deref()
            .unwrap_or(&replies.hyperlinks)
    }

    pub(crate) fn take_terminal_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.parser.callbacks_mut().bytes)
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        let (rows, cols) = vt100_size(rows, cols);
        self.parser.screen_mut().set_size(rows, cols);
        if let Some(presented) = &mut self.parser.callbacks_mut().presented {
            presented.set_size(rows, cols);
        }
    }

    pub fn rows(&self) -> u16 {
        self.presented().size().0.get()
    }

    pub fn cols(&self) -> u16 {
        self.presented().size().1.get()
    }

    /// Full visible contents with trailing spaces trimmed per row.
    pub fn contents(&self) -> String {
        self.presented().contents()
    }

    /// Every row a user could scroll to, oldest first: the main screen's
    /// scrollback, then the visible rows. Trailing spaces are trimmed.
    pub fn history_rows(&self) -> Vec<String> {
        let mut screen = self.presented().clone();
        let cols = screen.size().1.get();
        let scrollback = screen.scrollback_len();
        let mut rows = Vec::with_capacity(scrollback + usize::from(self.rows()));
        // Offset `n` puts scrollback row `len - n` at the top of the view.
        for offset in (1..=scrollback).rev() {
            screen.set_scrollback(offset);
            rows.extend(screen.rows(0, cols).next());
        }
        screen.set_scrollback(0);
        rows.extend(screen.rows(0, cols));
        for row in &mut rows {
            row.truncate(row.trim_end().len());
        }
        rows
    }

    /// Visible rows as individual strings with trailing spaces trimmed.
    pub fn rows_text(&self) -> Vec<String> {
        let contents = self.contents();
        if contents.is_empty() {
            return Vec::new();
        }
        contents.lines().map(|line| line.to_string()).collect()
    }

    pub fn cursor(&self) -> (u16, u16) {
        self.presented().cursor_position()
    }

    /// Text on the cursor row left of the cursor, where an input field shows
    /// what was just typed.
    pub(crate) fn text_before_cursor(&self) -> String {
        let (row, col) = self.cursor();
        self.presented().contents_between(row, 0, row, col)
    }

    /// Whether the reconstructed terminal has hidden the caret (`DECTCEM` off).
    pub fn hide_cursor(&self) -> bool {
        self.presented().hide_cursor()
    }

    /// Cell at `(row, col)`, if the coordinates fall inside the screen.
    pub(crate) fn cell(&self, row: u16, col: u16) -> Option<ScreenCell> {
        let cell = self.presented().cell(row, col)?;
        Some(ScreenCell {
            contents: cell.contents().to_string(),
            wide: cell.is_wide(),
            wide_continuation: cell.is_wide_continuation(),
            fg: map_color(cell.fgcolor()),
            bg: map_color(cell.bgcolor()),
            bold: cell.bold(),
            dim: cell.dim(),
            italic: cell.italic(),
            underline: cell.underline(),
            inverse: cell.inverse(),
        })
    }

    /// Columns in `row` rendered with the inverse (reverse-video) attribute.
    pub fn inverse_columns(&self, row: u16) -> Vec<u16> {
        (0..self.cols())
            .filter(|&col| self.cell(row, col).is_some_and(|cell| cell.inverse))
            .collect()
    }

    /// Whether the turn that showed `reply` is over: the reply alone is not
    /// enough, as the turn still runs for a moment after it.
    pub fn turn_ended_after(&self, reply: &str) -> bool {
        self.contains_text(reply) && self.contains_text(IDLE_COMPOSER)
    }

    pub fn contains_text(&self, needle: &str) -> bool {
        self.contents().contains(needle)
    }

    /// Compact one-line debug dump of the visible screen.
    pub fn debug_dump(&self) -> String {
        let mut lines = self.rows_text();
        while lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.pop();
        }
        if lines.is_empty() {
            return "<empty screen>".into();
        }
        lines.join("\n")
    }
}

/// vt100 rejects zero-sized screens by type; a zero size here is a scenario
/// authoring bug, so fail loudly with the requested size.
fn vt100_size(rows: u16, cols: u16) -> (NonZeroU16, NonZeroU16) {
    match (NonZeroU16::new(rows), NonZeroU16::new(cols)) {
        (Some(rows), Some(cols)) => (rows, cols),
        _ => panic!("terminal size must be non-zero, got {rows}x{cols}"),
    }
}

fn map_color(color: vt100::Color) -> CellColor {
    match color {
        vt100::Color::Default => CellColor::Default,
        vt100::Color::Idx(index) => CellColor::Indexed(index),
        vt100::Color::Rgb(r, g, b) => CellColor::Rgb(r, g, b),
    }
}

#[cfg(test)]
#[path = "screen_query_tests.rs"]
mod query_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    // Covers: readers see the last whole frame while a synchronized update is
    // still being written, as a terminal honoring DEC 2026 would.
    #[test]
    fn holds_presented_frame_during_synchronized_update() {
        let mut screen = ScreenModel::new(3, 10);
        let mut shown = Vec::new();
        // A clear and the draw after it each begin the update.
        for chunk in [
            &b"old"[..],
            b"\x1b[?20",
            b"26h\x1b[2J",
            b"\x1b[?2026h\x1b[Hnew",
            b"\x1b[?2026l",
        ] {
            screen.process(chunk);
            shown.push(screen.contents());
        }
        assert_eq!(shown, ["old", "old", "old", "old", "new"]);
    }

    // Covers: history reads rows scrolled off the top in order, ahead of the
    // visible rows, as a minimal-mode transcript leaves them.
    #[test]
    fn history_rows_lists_scrollback_before_the_visible_rows() {
        let mut screen = ScreenModel::new(2, 10);
        screen.process(b"one\r\ntwo\r\nthree\r\nfour");
        assert_eq!(screen.history_rows(), ["one", "two", "three", "four"]);
    }
}
