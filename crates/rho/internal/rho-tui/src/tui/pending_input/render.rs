use ratatui::{
    style::Style,
    text::{Line, Span},
};
use rho_protocol::{QueuedMessage, SessionQueue};

use super::*;
use crate::tui::{
    idle_input::HeldOrigin,
    render::{display_width, truncate_one_line},
    sent_message::sender_name,
    theme::Theme,
};
use rho_sessions::presentation::label::plural;

/// How many rows each of the held turns, the steers and the queue shows.
const MAX_VISIBLE_ITEMS: usize = 3;

const FOCUSED_HINT: &str = "  ↑↓ select · Enter edit · Backspace remove · Esc close";

/// [`FOCUSED_HINT`] on a message the person did not send.
const REMOVE_HINT: &str = "  ↑↓ select · Backspace remove · Esc close";

impl App {
    pub(in crate::tui) fn pending_input_height(&self) -> usize {
        let selected = self.pending.input_panel().selected;
        let section = |start, count| {
            if count == 0 {
                return 0;
            }
            let rows = visible(selected.saturating_sub(start), count);
            let quotes = self
                .pending_rows()
                .skip(start + rows.start)
                .take(rows.len())
                .filter(|message| quote(message).is_some())
                .count();
            1 + rows.len() + quotes
        };
        let steers = self.pending_steers();
        let listed = section(0, steers) + section(steers, self.pending_rows().count() - steers);
        let hint = usize::from(listed > 0 && self.pending.input_panel().focused);
        self.held_turns.len().min(MAX_VISIBLE_ITEMS) + listed + hint
    }

    pub(in crate::tui) fn pending_input_lines(&mut self, width: usize) -> Vec<Line<'static>> {
        let mut lines = self.held_input_lines(width);
        let count = self.pending_rows().count();
        if count == 0 {
            self.pending.input_panel_mut().focused = false;
            return lines;
        }
        self.clamp_pending_input_selection(count);
        let PendingInputPanel { focused, selected } = *self.pending.input_panel();
        let keybindings = &self.info.runtime.keybindings;
        // On the first header; with the keys, the panel's own go below.
        let mut hint = (!focused).then(|| {
            let manage = keybindings.manage_pending_input.chrome_label();
            if self.selects_anothers() {
                return format!("{manage} manage");
            }
            let edit = keybindings.edit_pending_input.chrome_label();
            format!("{edit} edit · {manage} manage")
        });
        let steers = self.pending_steers();
        if steers > 0 {
            let header = format!("  pending input · {}", plural(steers, "steer"));
            lines.push(header_line(
                width,
                &header,
                Theme::text_strong(),
                hint.take(),
            ));
            let rows = visible(selected, steers);
            for (index, message) in rows.clone().zip(self.pending_rows().skip(rows.start)) {
                lines.extend(
                    quote(message).map(|text| crate::tui::message_render::quote_line(text, width)),
                );
                lines.push(self.steer_line(width, message, index == selected));
            }
        }
        let queue = self.pending.queue();
        let after = count - steers;
        if after > 0 {
            let (header, style) = queue_header(queue, after);
            lines.push(header_line(width, &header, style, hint.take()));
            // A steer is selected otherwise, and the first goes next.
            let selected = selected.checked_sub(steers);
            let rows = visible(selected.unwrap_or(0), after);
            for (index, message) in rows
                .clone()
                .zip(self.pending_rows().skip(steers + rows.start))
            {
                lines.extend(
                    quote(message).map(|text| crate::tui::message_render::quote_line(text, width)),
                );
                lines.push(message_line(
                    width,
                    index + 1,
                    message,
                    selected == Some(index),
                ));
            }
        }
        if focused {
            let hint = match self.selects_anothers() {
                true => REMOVE_HINT,
                false => FOCUSED_HINT,
            };
            lines.push(Line::styled(truncate_one_line(hint, width), Theme::dim()));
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

    fn steer_line(&self, width: usize, message: &QueuedMessage, selected: bool) -> Line<'static> {
        let context = if self.pending.is_delivered(message) {
            "delivered"
        } else {
            "current run"
        };
        pending_item_line(
            width,
            if selected { "▸ " } else { "  " },
            "STEER",
            context,
            &whole_line(message),
            Theme::warning(),
            selected,
        )
    }
}

fn quote(message: &QueuedMessage) -> Option<&str> {
    let about = message.about.as_deref()?;
    matches!(about.act, rho_protocol::AboutAct::Reply).then_some(&about.text)
}

/// `message` as a steer's row says it.
fn whole_line(message: &QueuedMessage) -> String {
    let attachments =
        (message.attachments > 0).then(|| plural(message.attachments as usize, "attachment"));
    let text = (!message.text.is_empty()).then(|| message.text.clone());
    let parts: Vec<_> = text.into_iter().chain(attachments).collect();
    parts.join(" · ")
}

/// What the `count` messages for later wait for, and how many when not all
/// show.
fn queue_header(queue: &SessionQueue, count: usize) -> (String, Style) {
    if let Some(problem) = &queue.problem {
        return (format!("  {problem}"), Theme::error());
    }
    let waits_for = if queue.held {
        "Waiting for your next message"
    } else {
        "After this turn"
    };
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
    let sender = message
        .from
        .as_ref()
        .map(|origin| match sender_name(origin) {
            Some(name) => format!("From {name} · "),
            // A kind a newer daemon sends.
            None => "Not from you · ".to_owned(),
        });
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
