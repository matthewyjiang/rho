//! Minimal mode: the transcript scrolls into the terminal's own scrollback.
//!
//! Frames still fill the main screen, with history pinned to the bottom of
//! its pane. Before a frame scrolls committed rows off the top of the pane,
//! [`App::paint`] writes them into scrollback, oldest first, and repaints the
//! screen. From then on the terminal owns those rows: native wheel
//! scrolling, selection, and search reach them, and Rho never redraws them.
//! Live rows (stream previews, running tools) are never written. A committed
//! entry that changes later, such as a reasoning entry gaining its "Thought
//! for" line, changes only the rows still on screen.
//!
//! The feed remembers how far it wrote as a header or entry line rather than
//! a row number, so re-rendering an entry or changing width keeps its place.
//! The pane never starts above that mark, so rows already in scrollback do
//! not show twice. Wherever the feed cannot tell what the terminal holds, it
//! repeats rows rather than risk losing any.

use std::io;

use ratatui::{
    buffer::Buffer,
    layout::{Rect, Size},
    text::Line,
    widgets::{Paragraph, Widget},
};

use super::{
    history_cache::{HistoryLineCache, HistoryLineSlice, HistoryRenderSettings},
    render::entry_lines,
    screen_layout::terminal_meets_minimum,
    synced_backend::repaint_every_row,
    text_links::LinkedLines,
    transcript_links::screen_links,
    App, DefaultTerminal,
};

/// How much of the history document is in scrollback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FeedMark {
    /// The first `n` header rows; past the header's end means all of it.
    Header(usize),
    /// The header, every entry before `index`, and the first `line` rows of
    /// entry `index`. Past the entry's end means all of it, so rows the entry
    /// grows by land after the mark.
    Entry { index: usize, line: usize },
}

impl FeedMark {
    /// The mark after the transcript changed under rows already written.
    ///
    /// `left_surface` is the entry of a surface the keyboard just left: it
    /// may have changed in rows already written, so it is written again from
    /// its start. `removed_from` is the first entry removed or moved: indices
    /// from it on no longer mean what was written, so the mark steps back
    /// before it. What was written of either stays in scrollback.
    fn rewound(self, left_surface: Option<usize>, removed_from: Option<usize>) -> Self {
        let Self::Entry { index, .. } = self else {
            return self;
        };
        let mark = match left_surface {
            Some(surface) if surface <= index => Self::Entry {
                index: surface,
                line: 0,
            },
            Some(_) | None => self,
        };
        match (mark, removed_from) {
            (Self::Entry { index, .. }, Some(removed)) if index >= removed => {
                match removed.checked_sub(1) {
                    Some(kept) => Self::Entry {
                        index: kept,
                        line: usize::MAX,
                    },
                    None => Self::Header(usize::MAX),
                }
            }
            _ => mark,
        }
    }

    /// The mark after its entry, rendered as `old` rows at the last paint's
    /// width, is rendered as `new` rows.
    ///
    /// Rows do not map across widths, so the boundary is found by content:
    /// the unwritten rows' text, whitespace aside, must end the new rows, and
    /// the mark goes to the last row before it, then back over blank rows.
    /// When the entry renders other text at the new width, such as a table
    /// that switches layout, the whole entry is written again: a repeated
    /// row is better than a lost one. A whole written entry stays whole.
    fn rewrapped(self, old: &[Line<'_>], new: &[Line<'_>]) -> Self {
        let Self::Entry { index, line } = self else {
            return self;
        };
        if old.is_empty() || line >= old.len() {
            let line = if old.is_empty() { line } else { new.len() };
            return Self::Entry { index, line };
        }
        let unwritten = rows_text(&old[line..]);
        let rows: Vec<String> = new
            .iter()
            .map(|row| rows_text(std::slice::from_ref(row)))
            .collect();
        let text = rows.concat();
        let Some(written_text) = text.strip_suffix(unwritten.as_str()) else {
            return Self::Entry { index, line: 0 };
        };
        // Rows wholly within the written text, then back over blank rows.
        let mut end = 0;
        let mut row = 0;
        for row_text in &rows {
            end += row_text.len();
            if end > written_text.len() {
                break;
            }
            row += 1;
        }
        while row > 0 && rows[row - 1].is_empty() {
            row -= 1;
        }
        Self::Entry { index, line: row }
    }
}

/// Whether a paint writes rows to scrollback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FeedRows {
    /// The session view is on screen, and rows leave it as it scrolls.
    Write,
    /// A screen that replaces the session (setup, attach, peek) is up: the
    /// session's rows are not on screen, and its layout under that screen
    /// would push rows the session view shows once it returns. A resize is
    /// still reconciled, so rows a reflowing terminal pulled back are not
    /// lost.
    Hold,
}

/// Minimal mode's link between the history pane and native scrollback.
#[derive(Debug)]
pub(super) struct ScrollbackFeed {
    mark: FeedMark,
    /// `mark` as a document row at the last paint. The pane starts no higher.
    mark_row: usize,
    /// Unwritten rows of a transcript replaced since the last paint, for it
    /// to write. `Some` until then, so a second replacement before it does
    /// not write the new header early.
    retired: Option<LinkedLines>,
    /// `None` before the first paint.
    last_paint: Option<LastPaint>,
    /// The transcript entry of the surface the keyboard was on at the last
    /// paint. The pane shows all of it, rows in scrollback too, since the
    /// user must see what they operate.
    operated_surface: Option<usize>,
    /// Set by a resize, for the next paint to repaint every row once rows a
    /// reflowing terminal pulled back onto the screen are back in scrollback.
    repaint_pending: bool,
}

#[derive(Clone, Copy, Debug)]
struct LastPaint {
    size: Size,
    /// To render rows between paints.
    settings: HistoryRenderSettings,
}

/// What a resize does to the feed.
#[derive(Debug, PartialEq, Eq)]
struct ResizeRewind {
    /// The mark's row from now on.
    mark_row: usize,
    /// Rows at the top of the screen to push back into scrollback first.
    foreign_rows: u16,
}

impl ScrollbackFeed {
    pub(super) fn new() -> Self {
        Self {
            mark: FeedMark::Header(0),
            mark_row: 0,
            retired: None,
            last_paint: None,
            operated_surface: None,
            repaint_pending: false,
        }
    }

    /// `start`, the pane's first row of `history_len`, moved past rows the
    /// feed already wrote, so none shows twice, unless a surface has the
    /// keyboard.
    pub(super) fn clamp_start(&self, start: usize, history_len: usize) -> usize {
        match self.operated_surface {
            Some(_) => start,
            None => start.max(self.mark_row.min(history_len)),
        }
    }

    /// Defers the repaint a resize needs to the next paint. Erasing now
    /// would blank rows a reflowing terminal pulled back from scrollback
    /// before the paint pushes them back there.
    pub(super) fn repaint_after_resize(&mut self) {
        self.repaint_pending = true;
    }

    /// How the feed follows the screen going from `previous` to `size`.
    ///
    /// Terminals that reflow on resize pull scrollback rows back onto a
    /// taller screen, where the next frame would paint over them. The mark
    /// steps back over the document rows among them, so those show again and
    /// later scroll out as usual. With a new width the pulled-back rows no
    /// longer line up with the document's rows, so the mark steps back twice
    /// as far. Rows pulled back from before the document, the shell's or a
    /// replaced transcript's, go back into scrollback. A terminal that pulls
    /// nothing back repeats rows in scrollback instead: a repeated row is
    /// better than a lost one. A shorter screen keeps the mark, for the same
    /// reason.
    fn rewind_after_resize(mark_row: usize, previous: Size, size: Size) -> ResizeRewind {
        if size.height <= previous.height {
            return ResizeRewind {
                mark_row,
                foreign_rows: 0,
            };
        }
        let grown = size.height - previous.height;
        let pulled_back = mark_row.min(usize::from(grown));
        let rewound = if previous.width == size.width {
            pulled_back
        } else {
            mark_row.min(2 * usize::from(grown))
        };
        ResizeRewind {
            mark_row: mark_row - rewound,
            // `pulled_back` is at most `grown`, a `u16`.
            foreign_rows: grown - pulled_back as u16,
        }
    }

    /// The mark as a document row. Valid while `lines` is current.
    fn mark_row(&self, lines: &HistoryLineCache, document: FeedDocument) -> usize {
        match self.mark {
            FeedMark::Header(line) => line.min(document.header_len),
            // An entry the cache does not hold is past the measured end.
            FeedMark::Entry { index, line } => lines
                .entry_line_range(index)
                .map_or(document.committed_len, |range| {
                    document.header_len + range.start + line.min(range.len())
                }),
        }
    }

    /// Moves the mark to document row `row`, at most the committed length,
    /// naming the entry of the last row written so that entry's growth is
    /// written too. `entries` is the transcript's length.
    fn set_mark(
        &mut self,
        row: usize,
        lines: &HistoryLineCache,
        entries: usize,
        document: FeedDocument,
    ) {
        self.mark = if row <= document.header_len {
            FeedMark::Header(row)
        } else {
            let last = row - document.header_len - 1;
            match lines.entry_at_cached_line(last) {
                Some((index, start)) => FeedMark::Entry {
                    index,
                    line: last + 1 - start,
                },
                None => {
                    debug_assert!(false, "committed row {row} is not in the line cache");
                    // All of it: repeating nothing beats a mark that rewinds.
                    FeedMark::Entry {
                        index: entries.saturating_sub(1),
                        line: usize::MAX,
                    }
                }
            }
        };
        self.mark_row = row;
    }
}

/// Lengths of the parts of the history document Rho can write to scrollback.
#[derive(Clone, Copy, Debug)]
struct FeedDocument {
    header_len: usize,
    /// Header and transcript rows; live rows follow.
    committed_len: usize,
}

/// Rows [`App::take_unwritten_rows`] took, and screen rows to push back
/// into scrollback before them.
struct UnwrittenRows {
    rows: LinkedLines,
    foreign_rows: u16,
}

/// The document and the mark's row in it, from [`App::settle_feed_mark`].
struct SettledFeed {
    document: FeedDocument,
    /// The mark's row, after any resize rewind.
    mark_row: usize,
    /// Rows at the top of the screen to push back into scrollback first.
    foreign_rows: u16,
    /// Whether entries were measured, which changes the frame's history.
    measured: bool,
}

impl App {
    /// Whether the terminal's own scrollback holds the transcript (minimal
    /// mode), which leaves scrolling and search to the terminal.
    pub(super) fn terminal_owns_scrollback(&self) -> bool {
        self.scrollback.is_some()
    }

    /// Writes to scrollback any committed rows the next frame would scroll
    /// off the top of the history pane, as `feed_rows` allows. See
    /// [`App::paint`].
    pub(super) fn feed_scrollback(
        &mut self,
        terminal: &mut DefaultTerminal,
        feed_rows: FeedRows,
    ) -> io::Result<()> {
        let size = terminal.size()?;
        let area = Rect::new(0, 0, size.width, size.height);
        if !terminal_meets_minimum(area) {
            // No layout to feed from, but a resize is still reconciled at the
            // last paint's settings, so the notice's repaint does not erase
            // rows a reflowing terminal pulled back.
            let foreign_rows = match self.feed_mut().last_paint {
                Some(last) => {
                    let settled = self.settle_feed_mark(last.settings, size);
                    self.set_feed_mark(settled.mark_row, settled.document);
                    settled.foreign_rows
                }
                None => 0,
            };
            let repaint = std::mem::take(&mut self.feed_mut().repaint_pending);
            if foreign_rows > 0 {
                terminal.backend_mut().push_screen_top(foreign_rows)?;
            }
            return if repaint || foreign_rows > 0 {
                repaint_every_row(terminal)
            } else {
                Ok(())
            };
        }
        // Rows above the mark are in scrollback; in-app scrolling is off.
        if !self.surfaces.has_keyboard() {
            self.scroll_history_to_bottom();
        }
        let mut ctx = self.frame_context(area);
        let settings = ctx.settings;
        let settled = self.settle_feed_mark(settings, size);
        if settled.measured {
            ctx = self.frame_context(area);
        }
        let document = settled.document;
        let (mut rows, end) = match feed_rows {
            FeedRows::Write => {
                let pane_height = usize::from(ctx.layout.history_content.height);
                let pane_start = ctx.history_len.saturating_sub(pane_height);
                let end = pane_start.min(document.committed_len).max(settled.mark_row);
                (self.feed_mut().retired.take().unwrap_or_default(), end)
            }
            FeedRows::Hold => (LinkedLines::default(), settled.mark_row),
        };
        rows.append(self.feed_rows(settings, settled.mark_row..end));
        self.set_feed_mark(end, document);
        let repaint = std::mem::take(&mut self.feed_mut().repaint_pending);
        if rows.lines.is_empty() && settled.foreign_rows == 0 {
            return if repaint {
                repaint_every_row(terminal)
            } else {
                Ok(())
            };
        }
        terminal
            .backend_mut()
            .push_screen_top(settled.foreign_rows)?;
        write_to_scrollback(terminal, &rows, 0..rows.lines.len(), size)?;
        repaint_every_row(terminal)
    }

    /// Writes the rows still on screen as plain lines and leaves the cursor
    /// below them, so the transcript stays where the session ended. Called
    /// once, as the session view closes.
    pub(super) fn release_main_screen(&mut self, terminal: &mut DefaultTerminal) -> io::Result<()> {
        let Some(feed) = self.scrollback.as_mut() else {
            return Ok(());
        };
        let mut rows = feed.retired.take().unwrap_or_default();
        let last_settings = feed.last_paint.map(|last| last.settings);
        let size = terminal.size()?;
        let mut foreign_rows = 0;
        let area = Rect::new(0, 0, size.width, size.height);
        // Too small a screen lays out no frame; the last paint's settings
        // still render the rows.
        let settings = if terminal_meets_minimum(area) {
            Some(self.frame_context(area).settings)
        } else {
            last_settings
        };
        if let Some(settings) = settings {
            let unwritten = self.take_unwritten_rows(settings, size);
            rows.append(unwritten.rows);
            foreign_rows = unwritten.foreign_rows;
        }
        // A resize since the last paint, such as during shutdown, is
        // reconciled as a paint would.
        terminal.backend_mut().push_screen_top(foreign_rows)?;
        let kept = rows
            .lines
            .len()
            .min(usize::from(size.height.saturating_sub(1)));
        let head = rows.lines.len() - kept;
        write_to_scrollback(terminal, &rows, 0..head, size)?;
        let tail = rows_buffer(&rows.lines[head..], size.width);
        let links = screen_links(&rows.links_in(head..rows.lines.len()), tail.area);
        terminal.backend_mut().finish_main_screen(&tail, &links)
    }

    /// Keeps the rows of the transcript about to be replaced that are not in
    /// scrollback yet, for the next paint to write, and starts the feed over
    /// at the new transcript's header. Call before replacing the transcript.
    pub(super) fn retire_scrollback_document(&mut self) {
        let Some(last) = self
            .scrollback
            .as_ref()
            .filter(|feed| feed.retired.is_none())
            .and_then(|feed| feed.last_paint)
        else {
            return;
        };
        // At the last paint's size, so there is no resize to reconcile.
        let unwritten = self.take_unwritten_rows(last.settings, last.size);
        let feed = self.feed_mut();
        feed.retired = Some(unwritten.rows);
        feed.mark = FeedMark::Header(0);
        feed.mark_row = 0;
    }

    /// Every committed row after the mark, which moves to the document's end.
    fn take_unwritten_rows(
        &mut self,
        settings: HistoryRenderSettings,
        size: Size,
    ) -> UnwrittenRows {
        let settled = self.settle_feed_mark(settings, size);
        let document = settled.document;
        let rows = self.feed_rows(settings, settled.mark_row..document.committed_len);
        self.set_feed_mark(document.committed_len, document);
        UnwrittenRows {
            rows,
            foreign_rows: settled.foreign_rows,
        }
    }

    /// Brings the mark up to date with the transcript ([`FeedMark::rewound`])
    /// and the last paint's width ([`FeedMark::rewrapped`]), measures every
    /// entry from it on, so its rows have numbers, then follows a resize
    /// since the last paint ([`ScrollbackFeed::rewind_after_resize`]). Takes
    /// `size` and `settings` as the last paint's from then on.
    fn settle_feed_mark(&mut self, settings: HistoryRenderSettings, size: Size) -> SettledFeed {
        let operated = self.surfaces.operated_entry(self.history.entries());
        let removed_from = self.history.take_removed_from();
        let feed = self.feed_mut();
        let left_surface = feed.operated_surface.filter(|&last| operated != Some(last));
        feed.operated_surface = operated;
        feed.mark = feed.mark.rewound(left_surface, removed_from);
        let last_paint = feed.last_paint.replace(LastPaint { size, settings });
        let rewrap_from = last_paint
            .map(|last| last.settings)
            .filter(|previous| previous.width != settings.width);
        if let (Some(previous), FeedMark::Entry { index, .. }) = (rewrap_from, feed.mark) {
            if let Some(entry) = self.history.get(index) {
                let rows = |settings: HistoryRenderSettings| {
                    entry_lines(
                        entry,
                        settings.width,
                        settings.max_tool_output_lines,
                        settings.max_image_height,
                    )
                };
                let (old, new) = (rows(previous), rows(settings));
                let feed = self.feed_mut();
                feed.mark = feed.mark.rewrapped(&old, &new);
            }
        }
        let first = match self.feed_mut().mark {
            FeedMark::Entry { index, .. } => index,
            FeedMark::Header(_) => 0,
        };
        let measured = self.history.measured_from() > first;
        if measured {
            // In one pass: each prepend rebuilds the cache's ranges.
            self.grow_measured_history_prefix(settings, /*extra_lines*/ usize::MAX);
        }
        let header_len = self.visible_session_header_len(settings.width);
        let document = FeedDocument {
            header_len,
            committed_len: header_len.saturating_add(self.cached_transcript_line_count(settings)),
        };
        let mark_row = self
            .scrollback
            .as_ref()
            .expect("minimal mode has a feed")
            .mark_row(self.history.lines(), document);
        let rewind = match last_paint.map(|last| last.size) {
            Some(previous) if previous != size => {
                ScrollbackFeed::rewind_after_resize(mark_row, previous, size)
            }
            Some(_) | None => ResizeRewind {
                mark_row,
                foreign_rows: 0,
            },
        };
        SettledFeed {
            document,
            mark_row: rewind.mark_row,
            foreign_rows: rewind.foreign_rows,
            measured,
        }
    }

    fn set_feed_mark(&mut self, row: usize, document: FeedDocument) {
        let feed = self.scrollback.as_mut().expect("minimal mode has a feed");
        feed.set_mark(row, self.history.lines(), self.history.len(), document);
    }

    /// History rows `rows` and the links on them.
    fn feed_rows(
        &mut self,
        settings: HistoryRenderSettings,
        rows: std::ops::Range<usize>,
    ) -> LinkedLines {
        let (start, count) = (rows.start, rows.len());
        LinkedLines {
            lines: self.visible_history_lines_with_live(
                settings.width,
                settings,
                start,
                count,
                &[],
            ),
            links: self.history_links(settings, HistoryLineSlice { start, count }),
        }
    }

    fn feed_mut(&mut self) -> &mut ScrollbackFeed {
        self.scrollback.as_mut().expect("minimal mode has a feed")
    }
}

/// The text of `rows` without whitespace, which wrapping adds and removes.
fn rows_text(rows: &[Line<'_>]) -> String {
    rows.iter()
        .flat_map(|row| row.spans.iter())
        .flat_map(|span| span.content.chars())
        .filter(|ch| !ch.is_whitespace())
        .collect()
}

/// Writes rows `written` of `rows`, with their links, to scrollback a
/// screen at a time.
fn write_to_scrollback(
    terminal: &mut DefaultTerminal,
    rows: &LinkedLines,
    written: std::ops::Range<usize>,
    size: Size,
) -> io::Result<()> {
    let screen = usize::from(size.height.max(1));
    for start in written.clone().step_by(screen) {
        let chunk = start..(start + screen).min(written.end);
        let buffer = rows_buffer(&rows.lines[chunk.clone()], size.width);
        let links = screen_links(&rows.links_in(chunk), buffer.area);
        terminal.backend_mut().push_to_scrollback(&buffer, &links)?;
    }
    Ok(())
}

/// `rows`, at most a screen of them, painted as the history pane paints
/// them, one buffer row each.
fn rows_buffer(rows: &[Line<'static>], width: u16) -> Buffer {
    let height = u16::try_from(rows.len()).expect("at most a screen of rows");
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::empty(area);
    Paragraph::new(rows.to_vec()).render(area, &mut buffer);
    buffer
}

#[cfg(test)]
#[path = "scrollback_feed_tests.rs"]
mod tests;
