//! The keyboard on the transcript's cards, from `select_card` (Alt+O by
//! default): one tool card or code block is selected, and keys open it, copy
//! it, or go to the next.
//!
//! Every frame finds the selected card's rows again and puts its first row
//! back on the screen row it had, so text that streams in, or another card
//! that closes, doesn't move it. A move of the view gives it a new row.

use std::{ops::Range, time::Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    backend::Backend,
    buffer::Buffer,
    layout::{Position, Rect},
    Terminal,
};
use rho_sdk::ToolCallId;

use super::{
    composer_chrome::join_footer_parts,
    frame_context::FrameContext,
    older_rows::Wanted,
    render::{styled_line, truncate_one_line, LineFill},
    tool_card_hover::ToolCardTarget,
    tool_output_ui::{card_has_output, card_output, tool_output_toggleable},
    transcript_search::TranscriptSearch,
    view_composer::ComposerFrame,
    App, ComposerMode, Entry, HistoryScroll, Theme,
};

/// The mark beside the selected card, in the transcript's empty first column.
const MARK: &str = "▌";

/// What the keyboard can be on.
#[derive(Clone, Debug, PartialEq, Eq)]
enum CardTarget {
    Tool(ToolCardTarget),
    /// The `nth` copyable block of a transcript entry.
    Block {
        entry: usize,
        nth: usize,
    },
}

/// What `Enter` does to the selected card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Toggle {
    #[default]
    Nothing,
    Open,
    Close,
}

impl Toggle {
    fn of(openable: bool, expanded: bool) -> Self {
        match (openable, expanded) {
            (false, _) => Self::Nothing,
            (true, false) => Self::Open,
            (true, true) => Self::Close,
        }
    }
}

/// A card and the rows it has in the scrolled document.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Card {
    target: CardTarget,
    lines: Range<usize>,
    toggle: Toggle,
}

/// Where the last frame drew the selected card.
#[derive(Clone, Debug)]
struct Place {
    lines: Range<usize>,
    /// Rows from the top of the view, negative above it.
    row: isize,
    /// Rows the view had, as [`shown_rows`] counts them.
    shown: usize,
    scroll: HistoryScroll,
}

/// How much of the selected card the next frame must show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reveal {
    /// Its first row, with some of what follows.
    Start,
    /// All of it, or as much as fits.
    Whole,
}

impl Reveal {
    /// The first row to show, for a view of `height` rows that starts at
    /// `top`: as little movement as shows the card.
    fn top(self, lines: &Range<usize>, top: usize, height: usize) -> usize {
        let bottom = top.saturating_add(height);
        if lines.start < top {
            // Some of what comes before it, too.
            return lines.start.saturating_sub(height / 3);
        }
        match self {
            Self::Start if lines.start + 1 < bottom => top,
            Self::Start => lines.start.saturating_sub(height / 3),
            Self::Whole if lines.end <= bottom => top,
            Self::Whole => lines.end.saturating_sub(height).min(lines.start),
        }
    }
}

/// Composer state while the keyboard is on the cards.
#[derive(Clone, Debug)]
pub(super) struct CardSelection {
    target: CardTarget,
    toggle: Toggle,
    place: Option<Place>,
    reveal: Option<Reveal>,
    /// The person was at the end of the transcript and hasn't moved from
    /// it, so leaving the cards follows it again, whatever came in since.
    follow_end: bool,
}

impl CardSelection {
    fn new(card: Card, follow_end: bool) -> Self {
        let reveal = match card.target {
            CardTarget::Tool(_) => Reveal::Whole,
            // Its rows are only the header; the code follows.
            CardTarget::Block { .. } => Reveal::Start,
        };
        Self {
            target: card.target,
            toggle: card.toggle,
            place: None,
            reveal: Some(reveal),
            follow_end,
        }
    }

    pub(super) fn frame(&self, width: usize) -> ComposerFrame {
        let toggle = match self.toggle {
            Toggle::Nothing => "",
            Toggle::Open => "Enter open",
            Toggle::Close => "Enter close",
        };
        let hints = join_footer_parts(["↑↓ card", toggle, "c copy", "Esc back"]);
        ComposerFrame::new(
            vec![styled_line(
                truncate_one_line(&hints, width),
                width,
                Theme::dim(),
                LineFill::Natural,
            )],
            Position { x: 0, y: 0 },
        )
    }
}

impl App {
    /// Moves the keyboard to the lowest card on screen, or else to the
    /// nearest one above, or below.
    pub(super) fn select_card<B: Backend>(
        &mut self,
        terminal: &mut Terminal<B>,
    ) -> Result<(), B::Error> {
        // In minimal mode the terminal owns most of the transcript.
        if self.terminal_owns_scrollback()
            || !matches!(self.input_ui.composer(), ComposerMode::Input)
        {
            return Ok(());
        }
        // Keys still pending as a paste belong to the message.
        self.flush_pending_paste_burst();
        if self.history.scroll() == HistoryScroll::Top {
            // The rows in view stay, not the place at the top.
            self.history
                .scroll_chrome_mut()
                .restore(HistoryScroll::Manual { top_line: 0 });
        }
        self.go_to(Wanted::Card, terminal_area(terminal)?);
        Ok(())
    }

    /// Selects the lowest card on screen or the nearest one above, or, with
    /// every row measured, below. Returns false while older rows may have it.
    pub(super) fn reach_card(&mut self, ctx: &FrameContext, area: Rect) -> bool {
        if !matches!(self.input_ui.composer(), ComposerMode::Input) {
            return true;
        }
        let height = view_height(ctx);
        let bottom = self.visible_history_start(ctx.history_len, height) + height;
        let above = self.cards(ctx).rev().find(|card| card.lines.start < bottom);
        let above = above.filter(|card| self.measured_above(ctx, card.lines.start));
        if above.is_none() && self.history.has_unmeasured_prefix() {
            return false;
        }
        let Some(card) = above.or_else(|| self.cards(ctx).next()) else {
            self.set_status("no cards yet");
            return true;
        };
        let follow_end = self.history.scroll() == HistoryScroll::Bottom;
        self.show_card(card, follow_end, area);
        true
    }

    /// Selects the card before the selected one. Returns false when no
    /// measured row has it.
    pub(super) fn reach_older_card(&mut self, ctx: &FrameContext, area: Rect) -> bool {
        // What happened since the last frame may have moved it.
        self.sync_card_selection(ctx);
        let ComposerMode::Cards(CardSelection {
            place: Some(place),
            follow_end,
            ..
        }) = self.input_ui.composer()
        else {
            return true;
        };
        let (line, follow_end) = (place.lines.start, *follow_end);
        let card = self.cards(ctx).rev().find(|card| card.lines.start < line);
        let card = card.filter(|card| self.measured_above(ctx, card.lines.start));
        let Some(card) = card else {
            return false;
        };
        self.show_card(card, follow_end, area);
        true
    }

    fn show_card(&mut self, card: Card, follow_end: bool, area: Rect) {
        self.input_ui
            .set_composer(ComposerMode::Cards(CardSelection::new(card, follow_end)));
        let ctx = self.frame_context(area);
        self.sync_card_selection(&ctx);
    }

    /// Keys while the keyboard is on the cards. Scrolling keys are routed
    /// earlier, and no other key does anything, so none edits the message
    /// or answers a request that waits. Returns false in any other mode, and
    /// for the key that opens the background list.
    pub(super) fn handle_card_key<B: Backend>(
        &mut self,
        key: KeyEvent,
        terminal: &mut Terminal<B>,
    ) -> Result<bool, B::Error> {
        if !matches!(self.input_ui.composer(), ComposerMode::Cards(_)) {
            return Ok(false);
        }
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let keys = &self.info.runtime.keybindings;
        if keys.open_background_matches(key) {
            // The message box's own handler opens it.
            self.leave_cards();
            return Ok(false);
        }
        if keys.toggle_tool_output.matches(key) || (plain && key.code == KeyCode::Enter) {
            self.toggle_selected_card();
        } else if keys.select_card_matches(key)
            || key.code == KeyCode::Esc
            || (key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c'))
        {
            self.leave_cards();
            self.input_ui.resume_request();
        } else if plain {
            match key.code {
                KeyCode::Up => self.go_to(Wanted::OlderCard, terminal_area(terminal)?),
                KeyCode::Down => self.select_newer_card(terminal_area(terminal)?),
                KeyCode::Char('c') => self.copy_selected_card(terminal)?,
                // To a request that waits, as from the message.
                KeyCode::Tab if self.input_ui.request_above_message().is_some() => {
                    self.go_to_waiting_request(Instant::now());
                }
                _ => {}
            }
        }
        self.input_ui.clear_paste_burst();
        self.ctrl_c_streak = 0;
        Ok(true)
    }

    /// Finds the selected card's rows in this frame's document and keeps
    /// them in place. Returns true when that moved the view or changed the
    /// key hints, so the caller must rebuild the frame context.
    pub(super) fn sync_card_selection(&mut self, ctx: &FrameContext) -> bool {
        let ComposerMode::Cards(selection) = self.input_ui.composer() else {
            return false;
        };
        let mut selection = selection.clone();
        let hinted = selection.toggle;
        let Some(card) = self.card(ctx, &selection.target).or_else(|| {
            self.card_near(
                ctx,
                selection
                    .place
                    .as_ref()
                    .map_or(usize::MAX, |place| place.lines.start),
            )
        }) else {
            // No key chose this, so a request that waits stays beside.
            self.leave_cards();
            return true;
        };
        selection.target = card.target;
        selection.toggle = card.toggle;

        let height = view_height(ctx);
        let shown_rows = shown_rows(ctx);
        let line = card.lines.start;
        let current = self.visible_history_start(ctx.history_len, height);
        let scroll = self.history.scroll();
        let mut top = current;
        let mut cut_off = false;
        if let Some(place) = selection.place.take() {
            if place.scroll != scroll {
                // The person scrolled.
                selection.follow_end = false;
            } else if matches!(scroll, HistoryScroll::Manual { .. }) {
                top = line.saturating_add_signed(-place.row);
                // A request that opened, or a smaller window, took its row.
                let row = usize::try_from(place.row).ok();
                cut_off = row.is_some_and(|row| (shown_rows..place.shown).contains(&row));
            }
        }
        let chosen = selection.reveal.take();
        let reveal = chosen.or(cut_off.then_some(Reveal::Start));
        if let Some(reveal) = reveal {
            top = reveal.top(&card.lines, top, shown_rows);
        }
        // A document that got shorter can leave the held line past the last
        // one that fits, which would follow the end: hold the new line.
        let held = HistoryScroll::Manual {
            top_line: top.min(ctx.history_len.saturating_sub(height)),
        };
        let moved =
            reveal.is_some() || (matches!(scroll, HistoryScroll::Manual { .. }) && scroll != held);
        if chosen.is_some() && top != current {
            // The person went to a card elsewhere.
            selection.follow_end = false;
        }
        if moved {
            self.history
                .scroll_chrome_mut()
                .hold_top_line(ctx.history_len, height, top);
        }
        let start = self.visible_history_start(ctx.history_len, height);
        selection.place = Some(Place {
            lines: card.lines,
            row: line as isize - start as isize,
            shown: shown_rows,
            scroll: self.history.scroll(),
        });
        selection.follow_end |= start.saturating_add(height) >= ctx.history_len;
        let changed = moved || selection.toggle != hinted;
        *self.input_ui.composer_mut() = ComposerMode::Cards(selection);
        changed
    }

    /// The row of the selected code block's `COPY`, which shows as hovered.
    pub(super) fn selected_code_block(&self) -> Option<usize> {
        match self.input_ui.composer() {
            ComposerMode::Cards(CardSelection {
                target: CardTarget::Block { .. },
                place: Some(place),
                ..
            }) => Some(place.lines.start),
            _ => None,
        }
    }

    /// The transcript entry of the selected card.
    pub(super) fn selected_entry(&self) -> Option<usize> {
        match self.input_ui.composer() {
            ComposerMode::Cards(CardSelection {
                target:
                    CardTarget::Tool(ToolCardTarget::Transcript(entry))
                    | CardTarget::Block { entry, .. },
                ..
            }) => Some(*entry),
            _ => None,
        }
    }

    /// Moves the selected card's place by `rows`, and the view it was in by
    /// `view`.
    pub(super) fn move_selected_card(&mut self, rows: isize, view: isize) {
        if let ComposerMode::Cards(CardSelection {
            place: Some(place), ..
        }) = self.input_ui.composer_mut()
        {
            place.lines.start = place.lines.start.saturating_add_signed(rows);
            place.lines.end = place.lines.end.saturating_add_signed(rows);
            place.scroll = place.scroll.moved(view);
        }
    }

    /// Every row was measured again, and the view kept the text at its top. A
    /// selected card that starts above it may be another number of rows away
    /// now, so the next frame takes its new place. Not if the person scrolled
    /// since the last frame, which its old place still tells.
    pub(super) fn let_go_of_card_above_view(&mut self) {
        let scroll = self.history.scroll();
        if let ComposerMode::Cards(selection) = self.input_ui.composer_mut() {
            (selection.place).take_if(|place| place.row < 0 && place.scroll == scroll);
        }
    }

    /// Marks the selected card's rows.
    pub(super) fn paint_selected_card(&self, buffer: &mut Buffer, area: Rect, first_line: usize) {
        let ComposerMode::Cards(CardSelection {
            place: Some(place), ..
        }) = self.input_ui.composer()
        else {
            return;
        };
        let shown = place.lines.start.max(first_line)
            ..place
                .lines
                .end
                .min(first_line.saturating_add(area.height as usize));
        for line in shown {
            let y = area.y.saturating_add((line - first_line) as u16);
            buffer[(area.x, y)]
                .set_symbol(MARK)
                .set_style(Theme::accent());
        }
    }

    /// `call_id` starts: the preview that showed it becomes its running card.
    pub(super) fn card_started(&mut self, call_id: &ToolCallId) {
        if let Some(index) = self.turn.tool_calls().preview_of(call_id) {
            let running = ToolCardTarget::Running(call_id.clone());
            self.card_moved(&ToolCardTarget::Preview(index), running);
        }
    }

    /// `call_id` ends: its card is about to become the transcript's last entry.
    pub(super) fn card_finished(&mut self, call_id: &ToolCallId) {
        let ended = ToolCardTarget::Transcript(self.history.len());
        if let Some(index) = self.turn.tool_calls().preview_of(call_id) {
            self.card_moved(&ToolCardTarget::Preview(index), ended.clone());
        }
        self.card_moved(&ToolCardTarget::Running(call_id.clone()), ended);
    }

    /// Keeps the selection, and the card find opened, on a card that moves.
    pub(super) fn card_moved(&mut self, from: &ToolCardTarget, to: ToolCardTarget) {
        match self.input_ui.composer_mut() {
            ComposerMode::Cards(CardSelection {
                target: CardTarget::Tool(target),
                ..
            })
            | ComposerMode::TranscriptSearch(TranscriptSearch {
                opened: Some(target),
                ..
            }) if target == from => *target = to,
            _ => {}
        }
    }

    /// Keeps the selection, and the card find opened, on theirs as a row is
    /// inserted in the transcript `at`.
    pub(super) fn row_inserted(&mut self, at: usize) {
        let row = match self.input_ui.composer_mut() {
            ComposerMode::Cards(CardSelection {
                target:
                    CardTarget::Tool(ToolCardTarget::Transcript(row))
                    | CardTarget::Block { entry: row, .. },
                ..
            })
            | ComposerMode::TranscriptSearch(TranscriptSearch {
                opened: Some(ToolCardTarget::Transcript(row)),
                ..
            }) => row,
            _ => return,
        };
        if *row >= at {
            *row += 1;
        }
    }

    /// Moves the keyboard from the cards, if it is on them, to the message
    /// box.
    pub(super) fn leave_cards(&mut self) {
        let ComposerMode::Cards(selection) = self.input_ui.composer() else {
            return;
        };
        let follow_end = selection.follow_end;
        self.input_ui.set_composer(ComposerMode::Input);
        if follow_end {
            self.scroll_history_to_bottom();
        }
    }

    fn select_newer_card(&mut self, area: Rect) {
        let ctx = self.frame_context(area);
        // What happened since the last frame may have moved it.
        self.sync_card_selection(&ctx);
        let ComposerMode::Cards(CardSelection {
            place: Some(place),
            follow_end,
            ..
        }) = self.input_ui.composer()
        else {
            return;
        };
        let (line, follow_end) = (place.lines.start, *follow_end);
        let next = self.cards(&ctx).find(|card| card.lines.start > line);
        if let Some(card) = next {
            self.show_card(card, follow_end, area);
        }
    }

    /// Leaving the cards, if the keyboard is on them, keeps the view where it
    /// is instead of following the end again.
    pub(super) fn stay_after_cards(&mut self) {
        if let ComposerMode::Cards(selection) = self.input_ui.composer_mut() {
            selection.follow_end = false;
        }
    }

    fn toggle_selected_card(&mut self) {
        let ComposerMode::Cards(selection) = self.input_ui.composer_mut() else {
            return;
        };
        if selection.toggle == Toggle::Nothing {
            return;
        }
        if let CardTarget::Tool(target) = selection.target.clone() {
            // Closing a long one from further down leaves its place empty.
            selection.reveal = Some(Reveal::Start);
            self.toggle_tool_card(target);
        }
    }

    fn copy_selected_card<B: Backend>(
        &mut self,
        terminal: &mut Terminal<B>,
    ) -> Result<(), B::Error> {
        let ComposerMode::Cards(selection) = self.input_ui.composer() else {
            return Ok(());
        };
        let text = match selection.target.clone() {
            CardTarget::Tool(ToolCardTarget::Transcript(index)) => {
                match self.history.entries().get(index) {
                    Some(Entry::Tool(tool)) => card_output(tool),
                    _ => None,
                }
            }
            CardTarget::Tool(target) => self
                .turn
                .tool_calls()
                .live_cards()
                .find(|(key, _)| ToolCardTarget::from(key.clone()) == target)
                .and_then(|(_, tool)| card_output(tool)),
            block @ CardTarget::Block { .. } => {
                let ctx = self.card_context(terminal)?;
                self.card(&ctx, &block)
                    .and_then(|card| {
                        self.code_block_copy_target_at_line(
                            ctx.width,
                            ctx.settings,
                            card.lines.start,
                        )
                    })
                    .map(|target| target.text.to_string())
            }
        };
        if let Some(text) = text {
            self.copy_text(&text, Instant::now());
        }
        Ok(())
    }

    fn card_context<B: Backend>(
        &mut self,
        terminal: &mut Terminal<B>,
    ) -> Result<FrameContext, B::Error> {
        Ok(self.frame_context(terminal_area(terminal)?))
    }

    /// The card at `line`, or the closest before it, or else the first.
    fn card_near(&self, ctx: &FrameContext, line: usize) -> Option<Card> {
        self.cards(ctx)
            .rev()
            .find(|card| card.lines.start <= line)
            .or_else(|| self.cards(ctx).next())
    }

    /// Every card of the document `ctx` was laid out from, in the order of
    /// its rows.
    fn cards<'a>(&'a self, ctx: &'a FrameContext) -> impl DoubleEndedIterator<Item = Card> + 'a {
        (0..self.history.len())
            .flat_map(move |index| self.entry_cards(ctx, index))
            .chain(live_cards(ctx))
    }

    /// The card at `target` while the document has it.
    fn card(&self, ctx: &FrameContext, target: &CardTarget) -> Option<Card> {
        let index = match target {
            CardTarget::Tool(ToolCardTarget::Transcript(index))
            | CardTarget::Block { entry: index, .. } => *index,
            CardTarget::Tool(ToolCardTarget::Preview(_) | ToolCardTarget::Running(_)) => {
                return live_cards(ctx).find(|card| card.target == *target);
            }
        };
        self.entry_cards(ctx, index)
            .into_iter()
            .find(|card| card.target == *target)
    }

    /// The cards of transcript entry `index`, whose cached rows are current.
    fn entry_cards(&self, ctx: &FrameContext, index: usize) -> Vec<Card> {
        let rows = self.history.lines();
        let (Some(entry), Some(range)) = (self.history.get(index), rows.entry_line_range(index))
        else {
            return Vec::new();
        };
        if ctx.settings.hides_entry(entry) {
            return Vec::new();
        }
        let start = ctx.header_len + range.start;
        match entry {
            Entry::Tool(tool) => {
                let openable =
                    tool_output_toggleable(tool, ctx.settings.max_tool_output_lines, ctx.width);
                (openable || card_has_output(tool))
                    .then(|| Card {
                        target: CardTarget::Tool(ToolCardTarget::Transcript(index)),
                        lines: without_spacer(start..ctx.header_len + range.end),
                        toggle: Toggle::of(openable, tool.expanded),
                    })
                    .into_iter()
                    .collect()
            }
            Entry::User(_)
            | Entry::Assistant(_)
            | Entry::Said(_)
            | Entry::Reasoning(_)
            | Entry::Notice(_)
            | Entry::Alert(_)
            | Entry::Changelog(_)
            | Entry::Error(_) => rows
                .entry_code_block_rows(index)
                .enumerate()
                .map(|(nth, row)| Card {
                    target: CardTarget::Block { entry: index, nth },
                    lines: start + row..start + row + 1,
                    toggle: Toggle::Nothing,
                })
                .collect(),
            // It has keys of its own (`Alt+U`).
            Entry::Surface(_) => Vec::new(),
        }
    }
}

fn terminal_area<B: Backend>(terminal: &Terminal<B>) -> Result<Rect, B::Error> {
    let size = terminal.size()?;
    Ok(Rect::new(0, 0, size.width, size.height))
}

/// The cards of the live batch, whose rows end the document.
fn live_cards(ctx: &FrameContext) -> impl DoubleEndedIterator<Item = Card> + '_ {
    let live_from = ctx.history_len - ctx.live_history.lines.len();
    ctx.live_history
        .cards
        .iter()
        .filter(|card| card.openable || card.has_output)
        .map(move |card| Card {
            target: CardTarget::Tool(card.target.clone()),
            lines: without_spacer(live_from + card.lines.start..live_from + card.lines.end),
            toggle: Toggle::of(card.openable, card.expanded),
        })
}

/// A card's rows without the blank one that separates it from the next.
fn without_spacer(lines: Range<usize>) -> Range<usize> {
    lines.start..lines.end.saturating_sub(1).max(lines.start + 1)
}

fn view_height(ctx: &FrameContext) -> usize {
    ctx.layout.history_content.height as usize
}

/// The view's rows above the activity line, which covers its last one while
/// the view is held.
fn shown_rows(ctx: &FrameContext) -> usize {
    let height = view_height(ctx);
    ctx.layout.activity_rail.map_or(height, |rail| {
        height.min(rail.y.saturating_sub(ctx.layout.history_content.y) as usize)
    })
}

#[cfg(test)]
#[path = "card_selection_tests.rs"]
mod tests;
