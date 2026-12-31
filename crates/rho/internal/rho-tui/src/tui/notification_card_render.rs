//! Notification cards. Routing and task selection belong to the presenter.

use ratatui::text::{Line, Span};

use rho_protocol::display::{
    NotificationCard, NotificationDelivery, NotificationInfo, NotificationPreview,
    NotificationSubject, NotificationTone, NotificationUrgency,
};

use super::{
    markdown::{push_wrapped_markdown_without_copy_button, CodeFenceState, StreamLineStart},
    render::{push_wrapped_text, truncate_one_line, LineFill},
    theme::Theme,
    tool_card_render::CardSections,
    CardFold,
};

/// Whether a card about `info` shows as its title until opened: routine news
/// about nothing that opens elsewhere asks for nothing and leads nowhere, so
/// its title is all the reader needs.
pub(super) fn fits_its_title(info: &NotificationInfo) -> bool {
    info.urgency == NotificationUrgency::Routine
        && matches!(
            info.subject,
            NotificationSubject::Answer
                | NotificationSubject::Reminder
                | NotificationSubject::Other
        )
}

pub(super) fn notification_card_sections(
    message: &NotificationCard,
    width: usize,
    preview_lines: usize,
    expanded: bool,
    fold: CardFold,
) -> CardSections {
    if fold == CardFold::Line {
        return line_card_sections(message, width, expanded);
    }
    let received = matches!(message.delivery, NotificationDelivery::Received);
    let rail_width = if received { 2 } else { 0 };
    let content_width = width.saturating_sub(rail_width + 2).max(1);
    let tone = match message.tone {
        NotificationTone::Neutral => Theme::tool_primary(),
        NotificationTone::Accent => Theme::accent(),
        NotificationTone::Success => Theme::success(),
        NotificationTone::Warning => Theme::warning(),
        NotificationTone::Error => Theme::error(),
        // `Unknown`, or a tone a newer protocol adds.
        _ => Theme::tool_primary(),
    };
    let mut lines = vec![Line::from(vec![
        Span::styled(if received { "↰ " } else { "↳ " }, tone),
        Span::styled(
            truncate_one_line(&safe_message_text(&message.title), content_width),
            tone,
        ),
    ])];
    let subtitle = message.subtitle.clone().unwrap_or_else(|| {
        let delivery = match message.delivery {
            NotificationDelivery::Queued => "queued",
            NotificationDelivery::Received => "received",
            // `Unknown`, or a delivery a newer protocol adds.
            _ => "delivered",
        };
        let mut routing = format!("{} → {} · {delivery}", message.sender, message.recipient);
        if let Some(reference) = &message.reference {
            routing.push_str(&format!(" · {reference}"));
        }
        routing
    });
    push_indented(&mut lines, &subtitle, content_width, Theme::dim());

    let mut body = Vec::new();
    push_markdown_body(&mut body, message, content_width);
    let budget = preview_lines.max(1);
    let hidden = body.len().saturating_sub(budget);
    let show_full_body = expanded || matches!(message.preview, NotificationPreview::Full);
    if !show_full_body {
        body.truncate(budget);
    }
    if expanded {
        for detail in &message.details {
            push_indented(&mut body, detail, content_width, Theme::dim());
        }
    }
    // Keybinds live in the help window; the card only says what is hidden.
    let mut hidden_at = body.len()..body.len();
    if hidden > 0 && !show_full_body {
        push_indented(
            &mut body,
            &format!("… {hidden} more line{}", super::plural_suffix(hidden)),
            content_width,
            Theme::dim(),
        );
        hidden_at.end = body.len();
    }
    if received {
        for line in lines.iter_mut().chain(body.iter_mut()) {
            line.spans.insert(0, Span::styled("│ ", tone));
        }
    }
    CardSections {
        header: lines,
        header_links: Vec::new(),
        facts: Vec::new(),
        body,
        last_fact_is_end: false,
        hidden_at,
    }
}

/// A card that shows as its title line until expanded, as a message
/// relayed into the conversation and one that [`fits_its_title`] do:
/// `↳ <title>`, then, expanded, its
/// subtitle and whole body.
fn line_card_sections(message: &NotificationCard, width: usize, expanded: bool) -> CardSections {
    let content_width = width.saturating_sub(2).max(1);
    let header = vec![Line::from(vec![
        Span::styled("↳ ", Theme::accent()),
        Span::styled(
            truncate_one_line(&safe_message_text(&message.title), content_width),
            Theme::tool_primary(),
        ),
    ])];
    let mut body = Vec::new();
    if expanded {
        if let Some(subtitle) = &message.subtitle {
            push_indented(&mut body, subtitle, content_width, Theme::dim());
        }
        push_markdown_body(&mut body, message, content_width);
    }
    CardSections {
        header,
        header_links: Vec::new(),
        facts: Vec::new(),
        hidden_at: body.len()..body.len(),
        body,
        last_fact_is_end: false,
    }
}

/// Pushes `message`'s body as Markdown, indented, wrapped to `width`;
/// nothing for an empty body (e.g. a silent process), which would otherwise
/// render a blank row.
fn push_markdown_body(lines: &mut Vec<Line<'static>>, message: &NotificationCard, width: usize) {
    let markdown = message.markdown_body();
    if markdown.trim().is_empty() {
        return;
    }
    let start = lines.len();
    push_wrapped_markdown_without_copy_button(
        lines,
        &safe_message_text(&markdown),
        width,
        &mut CodeFenceState::default(),
        StreamLineStart::Fresh,
    );
    for line in &mut lines[start..] {
        line.spans.insert(0, Span::raw("  "));
    }
}

fn push_indented(
    lines: &mut Vec<Line<'static>>,
    text: &str,
    width: usize,
    style: ratatui::style::Style,
) {
    let start = lines.len();
    push_wrapped_text(
        lines,
        &safe_message_text(text),
        width,
        style,
        LineFill::Natural,
    );
    for line in &mut lines[start..] {
        line.spans.insert(0, Span::raw("  "));
    }
}

/// Keep message line breaks and ordinary Unicode, but make terminal and bidi
/// controls visible so they cannot hide content or alter its apparent direction.
fn safe_message_text(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for ch in text.chars() {
        if (ch.is_control() && ch != '\n')
            || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            safe.extend(ch.escape_default());
        } else {
            safe.push(ch);
        }
    }
    safe
}

#[cfg(test)]
#[path = "notification_card_render_tests.rs"]
mod tests;
