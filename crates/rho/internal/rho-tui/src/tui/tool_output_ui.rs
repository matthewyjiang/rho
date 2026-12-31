//! Expand and collapse truncated tool output in live batches and transcript history.

use ratatui::{backend::Backend, Terminal};

use super::{
    render::padded_content_width, tool_call_batch::LiveToolKey, tool_card_hover::ToolCardTarget,
    tool_card_render::card_is_toggleable, App, Entry,
};

/// Default history width used when a toggle check has no live terminal size yet.
const TOGGLE_WIDTH_FALLBACK: usize = 80;

pub(super) fn expandable_tool_entry(
    entry: &Entry,
    max_tool_output_lines: usize,
    width: usize,
) -> bool {
    matches!(
        entry,
        Entry::Tool(tool) if tool_output_toggleable(tool, max_tool_output_lines, width)
    )
}

/// Whether ctrl+o / click should toggle this tool's expanded body.
pub(super) fn tool_output_toggleable(
    tool: &super::ToolEntry,
    max_tool_output_lines: usize,
    width: usize,
) -> bool {
    let width = width.max(1);
    if let Some(toggleable) = tool.cached_output_toggleable(width, max_tool_output_lines) {
        return toggleable;
    }
    match &tool.presentation {
        rho_protocol::display::Presentation::Notification(_) => true,
        rho_protocol::display::Presentation::Card(card) => {
            card_is_toggleable(card, padded_content_width(width), max_tool_output_lines)
        }
        rho_protocol::display::Presentation::SummaryCard(card) => !card.body.is_empty(),
    }
}

/// All the output `tool`'s card holds, open or not; its error when that is
/// all there is.
pub(super) fn card_output(tool: &super::ToolEntry) -> Option<String> {
    use rho_protocol::display::{Presentation, ToolFact};
    let output = match &tool.presentation {
        Presentation::Notification(message) => message.plain_body(),
        Presentation::Card(card) | Presentation::SummaryCard(card) if card.body.is_empty() => card
            .facts
            .iter()
            .filter_map(|fact| match fact {
                ToolFact::Error { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Presentation::Card(card) | Presentation::SummaryCard(card) => {
            card.body.plain_lines().join("\n")
        }
    };
    (!output.trim().is_empty()).then_some(output)
}

/// Whether [`card_output`] is anything, without building it.
pub(super) fn card_has_output(tool: &super::ToolEntry) -> bool {
    use rho_protocol::display::{Presentation, ToolFact};
    match &tool.presentation {
        Presentation::Notification(message) => {
            !message.body.trim().is_empty() || message.output.is_some()
        }
        Presentation::Card(card) | Presentation::SummaryCard(card) => {
            !card.body.is_empty()
                || card
                    .facts
                    .iter()
                    .any(|fact| matches!(fact, ToolFact::Error { .. }))
        }
    }
}

impl App {
    /// Opens or closes the card at `target`, transcript or live.
    pub(super) fn toggle_tool_card(&mut self, target: ToolCardTarget) {
        // What it opens is there to read.
        self.stay_after_cards();
        if let ToolCardTarget::Transcript(index) = target {
            return self.toggle_transcript_tool_output(index);
        }
        let expanded = self.live_card_mut(&target).is_some_and(|pending| {
            pending.expanded = !pending.expanded;
            pending.expanded
        });
        self.set_status(if expanded {
            "tool output expanded"
        } else {
            "tool output collapsed"
        });
    }

    /// The card at `target` while its call has not ended.
    pub(super) fn live_card_mut(
        &mut self,
        target: &ToolCardTarget,
    ) -> Option<&mut super::ToolEntry> {
        let key = match target {
            ToolCardTarget::Transcript(_) => return None,
            ToolCardTarget::Preview(index) => LiveToolKey::Preview(*index),
            ToolCardTarget::Running(call_id) => LiveToolKey::Running(call_id.clone()),
        };
        self.turn.tool_calls_mut().get_mut(&key)
    }

    /// Opens or folds the card at `target` and no other, for find.
    pub(super) fn set_card_open(&mut self, target: &ToolCardTarget, open: bool) {
        if let ToolCardTarget::Transcript(index) = target {
            if let Some(Entry::Tool(tool)) = self.history.entries_mut().get_mut(*index) {
                if tool.expanded != open {
                    tool.expanded = open;
                    self.history.lines_mut().resplice_entries([*index]);
                }
            }
        } else if let Some(tool) = self.live_card_mut(target) {
            tool.expanded = open;
        }
    }

    pub(super) fn toggle_latest_tool_output<B: Backend>(
        &mut self,
        terminal: &mut Terminal<B>,
    ) -> std::io::Result<()> {
        if self.toggle_bot_details() {
            return self
                .clamp_history_scroll_for_terminal(terminal)
                .map_err(|err| std::io::Error::other(err.to_string()));
        }
        let width = terminal
            .size()
            .map(|size| size.width as usize)
            .unwrap_or(TOGGLE_WIDTH_FALLBACK);
        let zen_mode = self.info.runtime.is_zen();
        let status = if let Some(pending) = self
            .turn
            .latest_tool_mut()
            .filter(|tool| !zen_mode || tool.visible_in_zen())
        {
            if !tool_output_toggleable(pending, self.info.runtime.max_tool_output_lines, width) {
                Some("no truncated tool output")
            } else {
                pending.expanded = !pending.expanded;
                Some(if pending.expanded {
                    "tool output expanded"
                } else {
                    "tool output collapsed"
                })
            }
        } else {
            None
        };
        if let Some(status) = status {
            self.set_status(status);
            return Ok(());
        }

        let Some(index) = self.history.entries().iter().rposition(|entry| {
            matches!(entry, Entry::Tool(tool) if !zen_mode || tool.visible_in_zen())
                && expandable_tool_entry(entry, self.info.runtime.max_tool_output_lines, width)
        }) else {
            self.set_status("no truncated tool output");
            return Ok(());
        };

        self.toggle_transcript_tool_output(index);
        self.clamp_history_scroll_for_terminal(terminal)
            .map_err(|err| std::io::Error::other(err.to_string()))
    }

    pub(super) fn toggle_transcript_tool_output(&mut self, index: usize) {
        let expand = !matches!(self.history.get(index), Some(Entry::Tool(tool)) if tool.expanded);
        let mut changed = Vec::new();
        for (entry_index, entry) in self.history.entries_mut().iter_mut().enumerate() {
            if let Entry::Tool(tool) = entry {
                // Accordion: at most one tool body expanded. Only entries whose
                // expanded bit actually flips need a cache resplice.
                let next = expand && entry_index == index;
                if tool.expanded != next {
                    tool.expanded = next;
                    changed.push(entry_index);
                }
            }
        }
        if !changed.is_empty() {
            // Surgical height update — do not rebuild assistant markdown (etc.)
            // after the toggled tool(s).
            self.history.lines_mut().resplice_entries(changed);
        }
        self.set_status(if expand {
            "tool output expanded"
        } else {
            "tool output collapsed"
        });
    }
}
