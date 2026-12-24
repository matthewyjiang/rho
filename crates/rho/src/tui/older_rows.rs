//! Measures a long transcript from its end, so its last screen shows at once.
//!
//! Opening a session, or changing the window's width, wraps every row anew.
//! The first frame wraps what it shows; each frame after it wraps older
//! entries for one [`MEASURE_SLICE`], with keys read in between. Those rows
//! come in above the view, so [`App::measure_older_rows`] moves everything
//! that counts rows from the top along with them.
//!
//! Minimal mode writes every row to the terminal's scrollback, so there
//! everything is measured at once.

use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyEventKind, MouseEventKind};
use ratatui::layout::Rect;

use super::{
    frame_context::FrameContext,
    history_cache::{HistoryLineCache, HistoryRenderSettings},
    markdown_image::MarkdownImageSource,
    App, ComposerMode, HistoryScroll,
};

/// Measuring time per frame while older rows are missing: one 60 Hz frame, so
/// keys typed meanwhile still land within a frame or so. One entry can overrun
/// it; the slowest measured on a real 957-entry resume took 14 ms (release).
pub(super) const MEASURE_SLICE: Duration = Duration::from_millis(16);

/// What a key asked for that may be in rows not measured yet. Each frame looks
/// again, after its slice; another key, or scrolling, gives it up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Wanted {
    /// The card to move the keyboard to.
    Card,
    /// The card before the selected one.
    OlderCard,
    PreviousMessage,
}

/// What keeps its place while every row is measured again.
#[derive(Clone, Copy, Debug)]
pub(super) enum Anchor {
    /// The view counts its rows from the start, so all of them are needed.
    Start,
    /// The entry at the top of the view, or the last one: its first row in
    /// the document, and how many it has.
    Entry {
        index: usize,
        line: usize,
        rows: usize,
    },
}

impl App {
    /// Rows to measure, or folded cards for find to look into. The event loops
    /// keep painting frames until this clears.
    pub(super) fn measuring_transcript(&self) -> bool {
        self.history.older_rows_due() || self.folded_cards_due()
    }

    /// Measures what the next frame shows, before its layout is known. When
    /// no measured row can stay, starts over from the end.
    pub(super) fn ensure_measured_history_suffix(
        &mut self,
        settings: HistoryRenderSettings,
        viewport: usize,
    ) {
        let needed_entry = if self.terminal_owns_scrollback() {
            0
        } else {
            self.entry_in_use().unwrap_or(usize::MAX)
        };
        // One extra pane so wheel/page-up does not wrap on the first notch.
        let min_lines = viewport.saturating_add(viewport.max(1));
        let enough = |min_entry: usize| {
            move |cache: &HistoryLineCache, added: usize| {
                cache.total_lines() + added >= min_lines && cache.measured_from() <= min_entry
            }
        };
        let held = self.history.take_held_anchor();
        if !self.history.lines().starts_over(settings)
            // Its matches count rows: the measured ones are measured again.
            || matches!(self.input_ui.composer(), ComposerMode::TranscriptSearch(_))
        {
            self.measure_older_rows(settings, enough(needed_entry));
            return;
        }
        let width = self.history.lines().width();
        let anchor = match self.history.scroll() {
            HistoryScroll::Manual { .. } if held.is_some() => held,
            _ => width.and_then(|width| self.history_anchor(width)),
        };
        let min_entry = match anchor {
            Some(Anchor::Start) => 0,
            Some(Anchor::Entry { index, .. }) => needed_entry.min(index),
            None => needed_entry,
        };
        let entries = self.history.len();
        self.history.lines_mut().mark_unmeasured(entries);
        self.history.set_scrollbar_drag(None);
        self.grow_measured_rows(settings, enough(min_entry));
        if let Some(Anchor::Entry { index, line, rows }) = anchor {
            let Some(range) = self.history.lines().entry_line_range(index) else {
                return;
            };
            let header = self.visible_session_header_len(settings.width);
            let moved = (header + range.start) as isize - line as isize;
            let within = match self.history.scroll() {
                HistoryScroll::Manual { top_line } => {
                    let row = top_line.saturating_sub(line);
                    let rewrapped = width != Some(settings.width);
                    same_part(row, rows, range.len(), rewrapped) as isize - row as isize
                }
                HistoryScroll::Top | HistoryScroll::Bottom => 0,
            };
            self.move_history_rows(moved, moved + within);
            self.let_go_of_card_above_view();
        }
    }

    /// The entry the keyboard is on, whose rows every frame needs.
    fn entry_in_use(&self) -> Option<usize> {
        self.selected_entry()
            .or_else(|| self.surfaces.operated_entry(self.history.entries()))
    }

    /// Keeps the place of a view scrolled up for the next layout, as its rows
    /// are about to go and the same entries to come in again.
    pub(super) fn hold_history_anchor(&mut self) {
        if self.history.lines().last_measured_entry().is_none() {
            return;
        }
        let width = self.history.lines().width();
        if let Some(anchor) = width.and_then(|width| self.history_anchor(width)) {
            self.history.hold_anchor(anchor);
        }
    }

    /// What to keep in place, by the rows measured at `width`. `None` at the
    /// end of a transcript with no measured rows.
    fn history_anchor(&mut self, width: usize) -> Option<Anchor> {
        let header = self.visible_session_header_len(width);
        let all_measured = !self.history.has_unmeasured_prefix();
        let lines = self.history.lines();
        let last_measured = lines.last_measured_entry();
        let index = match self.history.scroll() {
            HistoryScroll::Top if all_measured => return Some(Anchor::Start),
            HistoryScroll::Manual { top_line } if top_line < header || last_measured.is_none() => {
                return Some(Anchor::Start);
            }
            // Below the transcript, in the live rows, the last entry's end
            // keeps the place.
            HistoryScroll::Manual { top_line } => lines
                .entry_at_cached_line(top_line - header)
                .map(|(index, _)| index)
                .or(last_measured)?,
            HistoryScroll::Top | HistoryScroll::Bottom => last_measured?,
        };
        // Entries may have been removed since these rows were measured.
        let index = index.min(self.history.len().checked_sub(1)?);
        let range = lines.entry_line_range(index)?;
        Some(Anchor::Entry {
            index,
            line: header + range.start,
            rows: range.len(),
        })
    }

    /// Measures older entries until `enough` of the cache and the rows added
    /// so far, or the transcript starts, and keeps everything in place.
    /// Returns how many rows came in above, with the session header, which
    /// joins the document once every entry is measured.
    pub(super) fn measure_older_rows(
        &mut self,
        settings: HistoryRenderSettings,
        enough: impl Fn(&HistoryLineCache, usize) -> bool,
    ) -> usize {
        if !self.history.has_unmeasured_prefix() {
            return 0;
        }
        let added = self.grow_measured_rows(settings, enough)
            + self.visible_session_header_len(settings.width);
        self.move_history_rows(added as isize, added as isize);
        added
    }

    /// Measures older entries until `enough`, and moves nothing.
    fn grow_measured_rows(
        &mut self,
        settings: HistoryRenderSettings,
        enough: impl Fn(&HistoryLineCache, usize) -> bool,
    ) -> usize {
        let cwd = &self.info.runtime.cwd;
        self.history
            .with_lines_and_images_mut(|cache, entries, images| {
                let images = |index, sources: &[MarkdownImageSource]| {
                    images.ready_images(index, sources, cwd)
                };
                cache.grow_prefix(entries, settings, &images, enough)
            })
    }

    /// Moves what counts rows from the top: marks in the text by `rows`, and
    /// the view by `view`. Find follows by itself, as it scans new rows too.
    fn move_history_rows(&mut self, rows: isize, view: isize) {
        self.history.move_rows(rows, view);
        self.move_selected_card(rows, view);
    }

    /// Gives up what an earlier key still waits for once the person does
    /// something else.
    pub(super) fn give_up_wanted(&mut self, event: &Event) {
        let acts = match event {
            Event::Key(key) => key.kind != KeyEventKind::Release,
            Event::Mouse(mouse) => mouse.kind != MouseEventKind::Moved,
            Event::Paste(_) | Event::Resize(..) => true,
            Event::FocusGained | Event::FocusLost => false,
        };
        if acts {
            self.history.set_wanted(None);
        }
    }

    /// Goes to what a key asked for, now or, while older rows are missing, once
    /// a frame has measured it.
    pub(super) fn go_to(&mut self, wanted: Wanted, area: Rect) {
        let ctx = self.frame_context(area);
        let reached = match wanted {
            Wanted::Card => self.reach_card(&ctx, area),
            Wanted::OlderCard => self.reach_older_card(&ctx, area),
            Wanted::PreviousMessage => self.reach_previous_message(&ctx),
        };
        let waits = !reached && self.history.has_unmeasured_prefix();
        self.history.set_wanted(waits.then_some(wanted));
    }

    /// Whether the rows above `line` that a view of it shows are measured.
    pub(super) fn measured_above(&self, ctx: &FrameContext, line: usize) -> bool {
        !self.history.has_unmeasured_prefix()
            || line >= usize::from(ctx.layout.history_content.height)
    }

    /// Frame context for one paint, which measures older rows for what is left
    /// of one slice.
    pub(super) fn paint_context(&mut self, area: Rect) -> FrameContext {
        let deadline = Instant::now() + MEASURE_SLICE;
        let mut ctx = self.frame_context(area);
        if self.history.has_unmeasured_prefix() {
            // At least one entry, so that repeated slices finish.
            self.measure_older_rows(ctx.settings, |_, added| {
                added > 0 && Instant::now() >= deadline
            });
            ctx = self.frame_context(area);
        }
        if let Some(wanted) = self.history.wanted() {
            self.go_to(wanted, area);
            ctx = self.frame_context(area);
        }
        self.history
            .set_older_rows_due(self.history.has_unmeasured_prefix());
        ctx
    }
}

/// Where row `row` of an entry of `old` rows is now that it has `new` ones.
/// Past its end it stays as far past; `rewrapped` to another width, it shows
/// the same part of the text.
fn same_part(row: usize, old: usize, new: usize, rewrapped: bool) -> usize {
    if row >= old {
        new + row - old
    } else if rewrapped {
        ((row * new + old / 2) / old).min(new.saturating_sub(1))
    } else {
        row.min(new.saturating_sub(1))
    }
}

#[cfg(test)]
#[path = "older_rows_tests.rs"]
mod tests;
