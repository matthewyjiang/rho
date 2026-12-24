use ratatui::{
    style::Style,
    text::{Line, Span},
};
use rho_protocol::{QueuedMessage, SessionQueue};

use super::*;
use crate::presentation::label::plural;
use crate::tui::{
    idle_input::HeldOrigin,
    message_history::render_user_entry,
    render::{display_width, truncate_one_line},
    sent_message::sender_name,
    theme::Theme,
};

/// How many rows each of the held turns, the steers and the queue shows.
const MAX_VISIBLE_ITEMS: usize = 3;

const FOCUSED_HINT: &str = "  ↑↓ select · Enter edit · Backspace remove · Esc close";

impl App {
    pub(in crate::tui) fn pending_input_height(&self) -> usize {
        // Under a header each.
        let section = |count: usize| match count {
            0 => 0,
            count => 1 + count.min(MAX_VISIBLE_ITEMS),
        };
        let listed = section(self.pending.steers()) + section(self.pending.queue().messages.len());
        let hint = usize::from(listed > 0 && self.pending.input_panel().focused);
        self.held_turns.len().min(MAX_VISIBLE_ITEMS) + listed + hint
    }

    pub(in crate::tui) fn pending_input_lines(&mut self, width: usize) -> Vec<Line<'static>> {
        let mut lines = self.held_input_lines(width);
        let items = self.pending_input_refs();
        if items.is_empty() {
            self.pending.input_panel_mut().focused = false;
            return lines;
        }
        self.clamp_pending_input_selection(items.len());
        let PendingInputPanel { focused, selected } = *self.pending.input_panel();
        let keybindings = &self.info.runtime.keybindings;
        // On the first header; with the keys, the panel's own go below.
        let mut hint = (!focused).then(|| {
            format!(
                "{} edit · {} manage",
                keybindings.edit_pending_input.chrome_label(),
                keybindings.manage_pending_input.chrome_label()
            )
        });
        let (steers, messages) = items.split_at(self.pending.steers());
        if !steers.is_empty() {
            let header = format!("  pending input · {}", plural(steers.len(), "steer"));
            lines.push(header_line(
                width,
                &header,
                Theme::text_strong(),
                hint.take(),
            ));
            for index in visible(selected, steers.len()) {
                lines.push(self.pending_item_line(width, steers[index], index == selected));
            }
        }
        if !messages.is_empty() {
            let queue = self.pending.queue();
            let (header, style) = queue_header(queue);
            lines.push(header_line(width, &header, style, hint.take()));
            // A steer is selected otherwise, and the first goes next.
            let selected = selected.checked_sub(steers.len());
            for index in visible(selected.unwrap_or(0), messages.len()) {
                lines.push(message_line(
                    width,
                    index + 1,
                    &queue.messages[index],
                    selected == Some(index),
                ));
            }
        }
        if focused {
            lines.push(Line::styled(
                truncate_one_line(FOCUSED_HINT, width),
                Theme::dim(),
            ));
        }
        lines
    }

    fn held_input_lines(&self, width: usize) -> Vec<Line<'static>> {
        let start = self.held_turns.len().saturating_sub(MAX_VISIBLE_ITEMS);
        self.held_turns
            .iter()
            .skip(start)
            .map(|held| {
                pending_item_line(
                    width,
                    "  ",
                    "HOLD",
                    match held.origin {
                        HeldOrigin::Composer => "Esc edit",
                        HeldOrigin::WorkflowHub => "Esc cancel",
                    },
                    &held.turn.display,
                    Theme::warning(),
                    /*selected*/ false,
                )
            })
            .collect()
    }

    fn pending_item_line(
        &self,
        width: usize,
        item: PendingInputRef,
        selected: bool,
    ) -> Line<'static> {
        let marker = if selected { "▸ " } else { "  " };
        let (label, context, prompt, label_style) = match item {
            PendingInputRef::AcceptedSteering(index) => {
                let entry = &self.pending.accepted_steering()[index];
                let context = if entry.delivered {
                    "delivered"
                } else {
                    "current run"
                };
                ("STEER", context, &entry.prompt, Theme::warning())
            }
            PendingInputRef::LocalSteering(index) => (
                "STEER",
                "sending",
                &self.pending.steering_prompts()[index],
                Theme::warning(),
            ),
            PendingInputRef::Queued(_) => unreachable!("the queue has rows of its own"),
        };
        // A steer shows its attachments as the composer labelled them.
        let prompt = render_user_entry(&prompt.display_prompt, &prompt.media);
        pending_item_line(
            width,
            marker,
            label,
            context,
            &prompt,
            label_style,
            selected,
        )
    }
}

/// What the queue waits for, and how many when not all show.
fn queue_header(queue: &SessionQueue) -> (String, Style) {
    if let Some(problem) = &queue.problem {
        return (format!("  {problem}"), Theme::error());
    }
    let waits_for = if queue.held {
        "Waiting for your next message"
    } else {
        "After this turn"
    };
    let count = queue.messages.len();
    let header = if count > MAX_VISIBLE_ITEMS {
        format!("  {waits_for} · {count} messages")
    } else {
        format!("  {waits_for}")
    };
    (header, Theme::text_strong())
}

/// `left`, with `hint` at the right end where both fit.
fn header_line(width: usize, left: &str, style: Style, hint: Option<String>) -> Line<'static> {
    let left_width = display_width(left);
    let hint = hint.filter(|hint| left_width + display_width(hint) + 2 <= width);
    let mut spans = vec![Span::styled(truncate_one_line(left, width), style)];
    if let Some(hint) = hint {
        spans.push(Span::raw(
            " ".repeat(width - left_width - display_width(&hint)),
        ));
        spans.push(Span::styled(hint, Theme::dim()));
    }
    Line::from(spans)
}

/// Message `number` of the queue: who sent it unless the person did, the
/// start of its text, and how many attachments it has.
fn message_line(
    width: usize,
    number: usize,
    message: &QueuedMessage,
    selected: bool,
) -> Line<'static> {
    let marker = if selected { "▸ " } else { "  " };
    let number = format!("{number}  ");
    let sender = message.from.as_ref().and_then(sender_name);
    let sender = sender.map(|name| format!("From {name} · "));
    let attachments = match message.attachments {
        0 => String::new(),
        count => plural(count as usize, "attachment"),
    };
    let attachments = if message.text.is_empty() || attachments.is_empty() {
        attachments
    } else {
        format!(" · {attachments}")
    };
    let left = width.saturating_sub(display_width(marker) + display_width(&number));
    // At most half for who sent it, so what it says still shows.
    let sender = sender.map(|sender| truncate_one_line(&sender, left / 2));
    let left = left.saturating_sub(sender.as_deref().map_or(0, display_width));
    let text = truncate_one_line(
        &message.text,
        left.saturating_sub(display_width(&attachments)),
    );
    let (marker_style, text_style) = if selected {
        (Theme::accent(), Theme::text_strong())
    } else {
        (Theme::dim(), Theme::text())
    };
    Line::from(vec![
        Span::styled(marker, marker_style),
        Span::styled(number, Theme::dim()),
        Span::styled(sender.unwrap_or_default(), Theme::dim()),
        Span::styled(text, text_style),
        Span::styled(truncate_one_line(&attachments, left), Theme::dim()),
    ])
}

fn pending_item_line(
    width: usize,
    marker: &str,
    label: &str,
    context: &str,
    prompt: &str,
    label_style: Style,
    selected: bool,
) -> Line<'static> {
    let compact = width < 34;
    let context = if compact { "" } else { context };
    let prefix = if context.is_empty() {
        format!("{marker}{label:<6} ")
    } else {
        format!("{marker}{label:<6} · {context:<11} ")
    };
    let prefix_width = display_width(&prefix);
    if prefix_width >= width {
        return Line::styled(
            truncate_one_line(&format!("{marker}{label} {prompt}"), width),
            label_style,
        );
    }
    let prompt = truncate_one_line(prompt, width - prefix_width);
    let marker_style = if selected {
        Theme::accent()
    } else {
        Theme::dim()
    };
    let context_prefix = if context.is_empty() {
        format!("{label:<6} ")
    } else {
        format!("{label:<6} · {context:<11} ")
    };
    Line::from(vec![
        Span::styled(marker.to_string(), marker_style),
        Span::styled(label.to_string(), label_style),
        Span::styled(context_prefix[label.len()..].to_string(), Theme::dim()),
        Span::styled(
            prompt,
            if selected {
                Theme::text_strong()
            } else {
                Theme::text()
            },
        ),
    ])
}

/// The rows that show of `count`, `selected` among them.
fn visible(selected: usize, count: usize) -> std::ops::Range<usize> {
    let shown = count.min(MAX_VISIBLE_ITEMS);
    let start = selected.saturating_sub(shown - 1).min(count - shown);
    start..start + shown
}
