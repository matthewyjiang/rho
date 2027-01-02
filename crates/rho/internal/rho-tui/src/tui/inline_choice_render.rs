//! Compact choice groups with a distinct focus marker and wrapped explanations.

use ratatui::{
    layout::Position,
    style::Modifier,
    text::{Line, Span},
};

use super::{ChoiceLayout, InlineChoice, InlineChoiceOption};
use crate::tui::{
    composer_chrome::{wrap_footer_parts, SELECTION_MARKER_ACTIVE, SELECTION_MARKER_INACTIVE},
    composer_pointer::{ComposerChoice, ComposerHit},
    display_width,
    panel_text::indented_wrapped_lines,
    render::{truncate_to_display_width, wrap_line_at_whitespace},
    view_composer::ComposerFrame,
    Theme,
};

/// Choice rows plus one click target per available option, spanning its
/// label and detail rows but not the blank rows between groups. A description
/// of a yes-or-no question that doesn't fit in `room` rows is shown by page.
pub(in crate::tui) fn inline_choice_frame(
    choice: &InlineChoice,
    width: usize,
    room: usize,
    return_to_parent: bool,
) -> ComposerFrame {
    let width = width.max(1);
    let mut lines = indented_wrapped_lines(
        &choice.title,
        /*indent*/ 0,
        width,
        Theme::text().add_modifier(Modifier::BOLD),
    );
    let title_rows = lines.len();
    // Each line keeps the spaces it begins with, as a list under a heading does.
    lines.extend(choice.description.lines().flat_map(|line| {
        let indent = line.len() - line.trim_start_matches(' ').len();
        indented_wrapped_lines(line, indent, width, Theme::dim())
    }));
    lines.push(Line::default());
    let hint = choice.escape_verb.map(|verb| format!("Esc {verb}"));
    let esc = hint.as_deref().unwrap_or(if return_to_parent {
        "Esc back"
    } else {
        "Esc cancel"
    });
    match &choice.layout {
        ChoiceLayout::Options => {}
        ChoiceLayout::Confirm { verb, hints, page } => {
            let enter = format!("Enter {verb}");
            let footer = |scroll: &[&'static str]| {
                let mut footer = vec![Line::default()];
                let keys = std::iter::once(enter.as_str())
                    .chain(hints.iter().map(String::as_str))
                    .chain(scroll.iter().copied())
                    .chain([esc]);
                push_footer(&mut footer, keys, width);
                footer
            };
            // The blank row above the keys comes with them.
            lines.pop();
            let mut keys = footer(&[]);
            if lines.len() + keys.len() > room {
                keys = footer(&["↓ more", "↑ top"]);
                let text = lines.split_off(title_rows);
                let rows = room.saturating_sub(title_rows + keys.len()).max(1);
                let start = page
                    .saturating_mul(rows)
                    .min(text.len().saturating_sub(rows));
                lines.extend(text.into_iter().skip(start).take(rows));
            }
            lines.extend(keys);
            return ComposerFrame::new(lines, Position { x: 0, y: 0 });
        }
        ChoiceLayout::Progress => {
            lines.pop();
            return ComposerFrame::new(lines, Position::default());
        }
        ChoiceLayout::Notice => {
            push_footer(&mut lines, [esc], width);
            return ComposerFrame::new(lines, Position { x: 0, y: 0 });
        }
    }

    let mut focused_row = 0;
    let mut previous_wrapped = false;
    let mut choice_hits = Vec::new();
    for (index, option) in choice.options.iter().enumerate() {
        let group = option_lines(option, index == choice.active, width);
        let wrapped = group.len() > 1 + usize::from(!option.detail.is_empty());
        // Single-line labels/details stay compact; separate multiline groups.
        if index > 0 && (previous_wrapped || wrapped) {
            lines.push(Line::default());
        }
        if index == choice.active {
            focused_row = lines.len();
        }
        // Unavailable options paint but take no clicks.
        if option.available {
            choice_hits.push(
                ComposerHit::rows(
                    lines.len()..lines.len() + group.len(),
                    ComposerChoice::InlineChoice(index),
                )
                .with_active(index == choice.active),
            );
        }
        lines.extend(group);
        previous_wrapped = wrapped;
    }

    let shortcuts = choice
        .options
        .iter()
        .filter(|option| option.available)
        .filter_map(|option| option.shortcut)
        .map(String::from)
        .collect::<Vec<_>>()
        .join("/");
    let shortcut_hint = format!("{shortcuts} choose");
    lines.push(Line::default());
    if shortcuts.is_empty() {
        push_footer(&mut lines, ["↑↓ move", "Enter choose", esc], width);
    } else {
        push_footer(
            &mut lines,
            ["↑↓ move", "Enter/Space choose", &shortcut_hint, esc],
            width,
        );
    }
    // The composer viewport follows this row even though choices hide the caret.
    ComposerFrame {
        choice_hits,
        ..ComposerFrame::new(
            lines,
            Position {
                x: 0,
                y: u16::try_from(focused_row).unwrap_or(u16::MAX),
            },
        )
    }
}

/// The key hints `parts`, dim, wrapped to `width` as footers wrap.
fn push_footer<'a>(
    lines: &mut Vec<Line<'static>>,
    parts: impl IntoIterator<Item = &'a str>,
    width: usize,
) {
    for part in wrap_footer_parts(parts, width) {
        lines.extend(indented_wrapped_lines(
            &part,
            /*indent*/ 0,
            width,
            Theme::dim(),
        ));
    }
}

fn option_lines(option: &InlineChoiceOption, focused: bool, width: usize) -> Vec<Line<'static>> {
    let focused = focused && option.available;
    let marker = if focused {
        SELECTION_MARKER_ACTIVE
    } else if option.available {
        SELECTION_MARKER_INACTIVE
    } else {
        "·"
    };
    let style = if focused {
        Theme::text_strong()
    } else if option.available {
        Theme::text()
    } else {
        Theme::dim()
    };
    // Reserve at least one cell for the label, even in a tiny terminal.
    let prefix = option.shortcut.map_or_else(
        || format!("{marker} "),
        |shortcut| format!("{marker} {shortcut}  "),
    );
    let prefix = truncate_to_display_width(&prefix, width.saturating_sub(1));
    let indent = display_width(&prefix);
    let mut lines = Vec::new();
    for (index, part) in wrap_line_at_whitespace(&option.label, width - indent)
        .into_iter()
        .enumerate()
    {
        let mut spans = if index == 0 {
            let mut chars = prefix.chars();
            vec![
                Span::styled(
                    chars.next().map(String::from).unwrap_or_default(),
                    if focused {
                        Theme::input_prompt()
                    } else {
                        Theme::dim()
                    },
                ),
                Span::styled(chars.as_str().to_owned(), Theme::dim()),
            ]
        } else {
            vec![Span::raw(" ".repeat(indent))]
        };
        spans.push(Span::styled(part.trim_start().to_owned(), style));
        lines.push(Line::from(spans));
    }
    if !option.detail.is_empty() {
        lines.extend(indented_wrapped_lines(
            &option.detail,
            indent,
            width,
            Theme::dim(),
        ));
    }
    lines
}
