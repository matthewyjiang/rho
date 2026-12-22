//! Frames on the main screen, for minimal mode: the rows that keep the
//! terminal's own scrollback in step with the session.
//!
//! Every clear here erases row by row. On the main screen an erase-display
//! can push the rows into scrollback first (tmux `scroll-on-clear`),
//! duplicating rows Rho already placed there; erase-line never does.

use std::{io, ops::Range};

use crossterm::{
    cursor::{MoveTo, Show},
    queue,
    style::Print,
    terminal::{self, BeginSynchronizedUpdate},
};
use ratatui::{
    backend::Backend,
    buffer::{Buffer, Cell, CellDiffOption, CellWidth},
    layout::Position,
    style::{Color, Modifier},
};

use super::{
    hyperlinks::{draw_linked, ScreenLink},
    repaint_every_row, write_covered_cells_first, DefaultTerminal, SyncedBackend, TerminalScreen,
};

/// Takes the main screen for session frames: scrolls the rows the shell, or a
/// program the session handed the terminal to, printed into scrollback, and
/// makes the next draw paint every row.
///
/// `cursor` is where that output ended. Query it while no event reader takes
/// stdin, and with `terminal_events::cursor_after_reader` once one has.
pub(crate) fn claim_main_screen(
    terminal: &mut DefaultTerminal,
    cursor: Option<Position>,
) -> io::Result<()> {
    terminal.backend_mut().scroll_used_rows(cursor)?;
    repaint_every_row(terminal)
}

/// Queues an erase of each screen row in `rows`.
pub(crate) fn queue_erase_rows(writer: &mut impl io::Write, rows: Range<u16>) -> io::Result<()> {
    for row in rows {
        queue!(
            writer,
            MoveTo(0, row),
            terminal::Clear(terminal::ClearType::CurrentLine)
        )?;
    }
    Ok(())
}

/// Whether `cell` paints nothing a reader could see past the end of a row:
/// a space on the terminal's own background.
fn is_blank_tail(cell: &Cell) -> bool {
    cell.symbol() == " "
        && matches!(cell.bg, Color::Reset)
        && !cell
            .modifier
            .intersects(Modifier::REVERSED | Modifier::UNDERLINED | Modifier::CROSSED_OUT)
}

/// Cells of `buffer` row `row`, painted on screen row `screen_row`, without
/// trailing blanks. Scrollback keeps what is written; trailing blanks would
/// wrap into empty rows when a reflowing terminal narrows.
fn row_cells(buffer: &Buffer, row: u16, screen_row: u16) -> Vec<(u16, u16, &Cell)> {
    let area = buffer.area;
    let mut cells = Vec::new();
    // Like ratatui's diff, skip the cells a wide glyph covers.
    let mut covered = 0;
    for x in area.left()..area.right() {
        let cell = &buffer[(x, row)];
        if covered > 0 {
            covered -= 1;
            continue;
        }
        if cell.diff_option != CellDiffOption::Skip {
            cells.push((x - area.left(), screen_row, cell));
        }
        covered = cell.cell_width().saturating_sub(1);
    }
    while cells.last().is_some_and(|(_, _, cell)| is_blank_tail(cell)) {
        cells.pop();
    }
    write_covered_cells_first(&mut cells);
    cells
}

impl SyncedBackend {
    /// Erases every visible row; see the module docs.
    pub(super) fn clear_rows(&mut self) -> io::Result<()> {
        let height = self.size()?.height;
        queue_erase_rows(&mut self.inner, 0..height)
    }

    /// Paints `buffer` rows `rows` on the screen rows from the top, with
    /// `links`, whose rows are `buffer` rows, as hyperlinks.
    fn paint_rows(
        &mut self,
        buffer: &Buffer,
        rows: Range<u16>,
        links: &[ScreenLink],
    ) -> io::Result<()> {
        for (screen_row, row) in (0..).zip(rows) {
            queue_erase_rows(&mut self.inner, screen_row..screen_row + 1)?;
            let cells = row_cells(buffer, buffer.area.top() + row, screen_row);
            let row_links: Vec<ScreenLink> = links
                .iter()
                .filter(|link| link.y == row)
                .map(|link| ScreenLink {
                    y: screen_row,
                    ..link.clone()
                })
                .collect();
            draw_linked(&mut self.inner, cells, &row_links)?;
        }
        Ok(())
    }

    /// Scrolls the top `rows` screen rows into scrollback with line feeds on
    /// the bottom row, which every terminal keeps as history.
    fn scroll_up(&mut self, rows: u16) -> io::Result<()> {
        if rows == 0 {
            return Ok(());
        }
        let height = self.size()?.height;
        queue!(self.inner, MoveTo(0, height.saturating_sub(1)))?;
        for _ in 0..rows {
            queue!(self.inner, Print("\n"))?;
        }
        Ok(())
    }

    /// Writes every row of `rows` into the terminal's scrollback below
    /// whatever scrolled there before, a screen at a time.
    ///
    /// The height is read again for each slice, so a screen that shrank
    /// since the caller sized `rows` never gets rows painted past its bottom
    /// row, where they would overwrite each other.
    ///
    /// Leaves the visible rows undefined: the caller repaints every row
    /// ([`repaint_every_row`]) and draws a full frame in the same update.
    pub(crate) fn push_to_scrollback(
        &mut self,
        rows: &Buffer,
        links: &[ScreenLink],
    ) -> io::Result<()> {
        debug_assert_eq!(self.screen, TerminalScreen::Main);
        queue!(self.inner, BeginSynchronizedUpdate)?;
        let mut start = 0;
        while start < rows.area.height {
            let count = (rows.area.height - start).min(self.size()?.height.max(1));
            self.paint_rows(rows, start..start + count, links)?;
            self.scroll_up(count)?;
            start += count;
        }
        Ok(())
    }

    /// Scrolls the rows above `cursor` into scrollback, so frames can take
    /// the whole main screen without painting over them. `None`, when the
    /// terminal did not say where the cursor is, treats every row as used.
    fn scroll_used_rows(&mut self, cursor: Option<Position>) -> io::Result<()> {
        let height = self.size()?.height;
        let used = cursor.map_or(height, |cursor| {
            cursor.y.saturating_add(u16::from(cursor.x > 0))
        });
        self.push_screen_top(used.min(height))
    }

    /// Scrolls the top `rows` visible rows into scrollback as they are. The
    /// caller repaints every row in the same update.
    pub(crate) fn push_screen_top(&mut self, rows: u16) -> io::Result<()> {
        debug_assert_eq!(self.screen, TerminalScreen::Main);
        queue!(self.inner, BeginSynchronizedUpdate)?;
        self.scroll_up(rows)
    }

    /// Leaves `tail` as the last lines on the main screen, with the cursor
    /// on the row below them for whatever the shell prints next. Replaces
    /// every visible row; `tail` must leave that row free.
    pub(crate) fn finish_main_screen(
        &mut self,
        tail: &Buffer,
        links: &[ScreenLink],
    ) -> io::Result<()> {
        debug_assert_eq!(self.screen, TerminalScreen::Main);
        let height = self.size()?.height;
        queue!(self.inner, BeginSynchronizedUpdate)?;
        self.paint_rows(tail, 0..tail.area.height, links)?;
        queue_erase_rows(&mut self.inner, tail.area.height..height)?;
        queue!(self.inner, MoveTo(0, tail.area.height), Show)?;
        Backend::flush(self)
    }
}
