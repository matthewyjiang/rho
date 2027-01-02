//! Pointer geometry belongs to the frame on screen, not the next frame a
//! background update, a clock tick or a key would produce.

use std::sync::Arc;

use crossterm::event::KeyCode;
use ratatui::layout::Rect;

use rho_sessions::commands::CommandId;

use super::{
    composer_pointer::{ComposerChoice, ComposerHit},
    conversation::Conversation,
    copy_interaction::CopyHit,
    frame_context::FrameContext,
    history_cache::HistoryRenderSettings,
    mouse::SessionRailPointer,
    overlay_panel::OverlayPanelFrame,
    palette::PaletteRow,
    panel_host::DockHits,
    picker::OverlayHits,
    screen_layout::ScreenLayout,
    side_chat::SideOverlayFrame,
    tool_card_hover::{ToolCardHit, ToolCardTarget},
    tool_output_ui::expandable_tool_entry,
};

/// A modal owns the whole window, including the space outside its border.
#[derive(Clone)]
pub(super) enum PointerMap {
    Session(Arc<SessionHits>),
    Dock(Arc<DockHits>),
    Setup {
        body: Rect,
        copy: Option<Arc<CopyHit>>,
    },
    Picker(Arc<OverlayHits>),
    Panel(Arc<OverlayPanelFrame>),
    Side(Arc<SideOverlayFrame>),
}

pub(super) struct SessionHits {
    pub(super) columns: super::window::Columns,
    pub(super) docks: Vec<DockHits>,
    pub(super) layout: ScreenLayout,
    pub(super) settings: HistoryRenderSettings,
    pub(super) history_start: usize,
    pub(super) scrollbar_visible: bool,
    pub(super) rails: Hits<SessionRailPointer>,
    pub(super) palette: Vec<ComposerHit<PaletteRow>>,
    pub(super) choices: Vec<ComposerHit<ComposerChoice>>,
    pub(super) request_above: bool,
    pub(super) copy: Option<CopyHit>,
}

impl PointerMap {
    pub(super) fn docks(&self) -> &[DockHits] {
        match self {
            Self::Session(hits) => &hits.docks,
            Self::Dock(hits) => std::slice::from_ref(hits),
            Self::Setup { .. } | Self::Picker(_) | Self::Panel(_) | Self::Side(_) => &[],
        }
    }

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
            Self::Dock(_) | Self::Picker(_) | Self::Panel(_) | Self::Side(_) => None,
        }
    }
}

pub(super) use rho_tui_parts::Hits;

pub(super) struct CopyLine(pub(super) usize);

impl rho_tui_parts::Action for CopyLine {
    type Key = KeyCode;

    fn key(&self) -> KeyCode {
        KeyCode::Char('c')
    }
}

impl rho_tui_parts::Action for ToolCardHit {
    type Key = KeyCode;

    fn key(&self) -> KeyCode {
        KeyCode::Enter
    }
}

/// What a rail row opens, its command lists too.
impl rho_tui_parts::Action for SessionRailPointer {
    type Key = CommandId;

    fn key(&self) -> CommandId {
        match self {
            Self::Agent(_) => CommandId::Attach,
            Self::Process(_) | Self::Workflow(_) => CommandId::Background,
        }
    }
}

#[derive(Default)]
pub(super) struct HistoryHits {
    pub(super) cards: Hits<ToolCardHit>,
    pub(super) copies: Hits<CopyLine>,
}

impl Conversation {
    /// Only project visible targets. In particular, don't materialize the text
    /// of a streaming code block until someone actually presses Copy.
    pub(super) fn history_hits(&self, ctx: &FrameContext, start: usize) -> HistoryHits {
        let mut hits = HistoryHits::default();
        let area = ctx.layout.history_content;
        let end = start + usize::from(area.height);
        let header = ctx.header_len;
        let window = start.saturating_sub(header)..end.saturating_sub(header);
        let work = ctx.settings.shows_work();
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
        for (index, range, cached) in self.lines().visible_entries(window) {
            let top = header + range.start;
            if work
                && self.get(index).is_some_and(|entry| {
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
                            CopyLine(line),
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
