//! Pointer geometry belongs to the frame on screen, not the next frame a
//! background update, a clock tick or a key would produce.

use std::sync::Arc;

use ratatui::layout::{Position, Rect};

use super::{
    composer_pointer::{ComposerChoice, ComposerHit},
    copy_interaction::CopyHit,
    frame_context::FrameContext,
    history_cache::HistoryRenderSettings,
    mouse::SessionRailPointer,
    overlay_panel::OverlayPanelFrame,
    palette::PaletteRow,
    picker::OverlayHits,
    screen_layout::ScreenLayout,
    side_chat::SideOverlayFrame,
    tool_card_hover::{ToolCardHit, ToolCardTarget},
    tool_output_ui::expandable_tool_entry,
    App,
};

/// A modal owns the whole window, including the space outside its border.
#[derive(Clone)]
pub(super) enum PointerMap {
    Session(Arc<SessionHits>),
    Setup {
        body: Rect,
        copy: Option<Arc<CopyHit>>,
    },
    Picker(Arc<OverlayHits>),
    Panel(Arc<OverlayPanelFrame>),
    Side(Arc<SideOverlayFrame>),
}

pub(super) struct SessionHits {
    pub(super) area: Rect,
    pub(super) layout: ScreenLayout,
    pub(super) settings: HistoryRenderSettings,
    pub(super) history_start: usize,
    pub(super) scrollbar_visible: bool,
    pub(super) history: HistoryHits,
    pub(super) rails: Hits<SessionRailPointer>,
    pub(super) palette: Vec<ComposerHit<PaletteRow>>,
    pub(super) choices: Vec<ComposerHit<ComposerChoice>>,
    pub(super) request_above: bool,
    pub(super) copy: Option<CopyHit>,
}

impl PointerMap {
    pub(super) fn copy_at(&self, column: u16, row: u16) -> Option<&str> {
        match self {
            Self::Session(hits) => hits.copy.as_ref()?.text_at(
                hits.layout.composer,
                hits.layout.composer_start,
                column,
                row,
            ),
            Self::Setup { body, copy } => {
                copy.as_ref()?.text_at(*body, /*start*/ 0, column, row)
            }
            Self::Picker(_) | Self::Panel(_) | Self::Side(_) => None,
        }
    }
}

/// Targets are recorded in paint order, so the last one covering a cell wins.
#[derive(Clone, Debug)]
pub(super) struct Hits<T>(Vec<(Rect, T)>);

impl<T> Default for Hits<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> Hits<T> {
    pub(super) fn push_row(&mut self, area: Rect, row: usize, target: T) {
        if row < usize::from(area.height) {
            self.push(
                Rect::new(area.x, area.y + row as u16, area.width, 1),
                target,
            );
        }
    }

    pub(super) fn push(&mut self, area: Rect, target: T) {
        self.0.push((area, target));
    }

    pub(super) fn at(&self, position: Position) -> Option<&T> {
        self.0
            .iter()
            .rev()
            .find(|(area, _)| area.contains(position))
            .map(|(_, target)| target)
    }
}

#[derive(Default)]
pub(super) struct HistoryHits {
    pub(super) cards: Hits<ToolCardHit>,
    pub(super) copies: Hits<usize>,
}

impl App {
    /// Only project visible targets. In particular, don't materialize the text
    /// of a streaming code block until someone actually presses Copy.
    pub(super) fn history_hits(&self, ctx: &FrameContext, start: usize) -> HistoryHits {
        let mut hits = HistoryHits::default();
        if self.terminal_owns_scrollback() {
            return hits;
        }
        let area = ctx.layout.history_content;
        let end = start + usize::from(area.height);
        let header = ctx.header_len;
        let window = start.saturating_sub(header)..end.saturating_sub(header);
        let work = self.info.runtime.shows_work_chrome();
        let mut card = |target, lines: std::ops::Range<usize>| {
            let first = start.max(lines.start);
            let last = end.min(lines.end);
            if first < last {
                let rect = Rect::new(
                    area.x,
                    area.y + (first - start) as u16,
                    area.width,
                    (last - first) as u16,
                );
                hits.cards.push(rect, ToolCardHit { target, lines });
            }
        };
        for (index, range, cached) in self.history.lines().visible_entries(window) {
            let top = header + range.start;
            if work
                && self.history.get(index).is_some_and(|entry| {
                    expandable_tool_entry(entry, ctx.settings.max_tool_output_lines, ctx.width)
                })
            {
                card(ToolCardTarget::Transcript(index), top..header + range.end);
            }
            for block in &cached.code_blocks {
                let line = top + block.line;
                if (start..end).contains(&line) {
                    let columns = &block.copy_columns;
                    let right = columns.end.min(usize::from(area.width));
                    if columns.start < right {
                        hits.copies.push(
                            Rect::new(
                                area.x + columns.start as u16,
                                area.y + (line - start) as u16,
                                (right - columns.start) as u16,
                                1,
                            ),
                            line,
                        );
                    }
                }
            }
        }
        if work {
            let base = ctx.history_len.saturating_sub(ctx.live_history.lines.len());
            for live in &ctx.live_history.cards {
                if live.openable {
                    card(
                        live.target.clone(),
                        base + live.lines.start..base + live.lines.end,
                    );
                }
            }
        }
        hits
    }
}
