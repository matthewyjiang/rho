//! The one look of a surface's buttons, in a form and in a list.

use super::{
    block_width, display_width, spans_display_width, wrapped, Button, ButtonVariant, Control,
    Painter, Theme,
};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

/// Cells on each side of a button's label. Every state uses them all, so
/// focus and an answer move nothing.
pub(super) const EDGE: usize = 2;

impl Painter<'_> {
    /// Draws every button, in a form and on a board. The label wraps within
    /// `width`; the button is as wide as its label, but at least `least`.
    pub(super) fn button(
        &self,
        focus: usize,
        label: &str,
        variant: ButtonVariant,
        least: usize,
        width: usize,
    ) -> Vec<Line<'static>> {
        let button = match self.view.tree.focusables.get(focus).map(|f| &f.control) {
            Some(Control::Button(button)) => button,
            _ => &Button::Invalid,
        };
        let strong = Theme::accent().add_modifier(Modifier::BOLD);
        let (mut edge, mut style) = match (button, variant) {
            (Button::Sent, _) | (Button::Ready { .. }, ButtonVariant::Primary) => (strong, strong),
            (Button::Ready { .. }, ButtonVariant::Default) => (Theme::dim(), Theme::text()),
            (Button::Ready { .. }, ButtonVariant::Borderless) => (
                Theme::dim(),
                Theme::accent().add_modifier(Modifier::UNDERLINED),
            ),
            (Button::Invalid, _) => (Theme::dim(), Theme::dim()),
            (Button::Locked, _) => (
                Theme::dim(),
                Theme::dim().add_modifier(Modifier::CROSSED_OUT),
            ),
        };
        if self.is_focused(Some(focus)) {
            // Reversed, not a background color, which NO_COLOR would drop.
            edge = strong.add_modifier(Modifier::REVERSED);
            style = style.patch(edge);
        }
        let (open, close) = match (button, variant) {
            (Button::Sent, _) => ("✓ ", "  "),
            (_, ButtonVariant::Primary) => ("[[", "]]"),
            (_, ButtonVariant::Default) => ("[ ", " ]"),
            (_, ButtonVariant::Borderless) => ("  ", "  "),
        };
        enclosed((open, close), edge, label, style, least, width)
    }
}

/// `label` wrapped within `width` between `open` and `close`, which stand on
/// its first and its last line. It is at least `least` wide.
pub(super) fn enclosed(
    (open, close): (&str, &str),
    edge: Style,
    label: &str,
    style: Style,
    least: usize,
    width: usize,
) -> Vec<Line<'static>> {
    let (before, after) = (display_width(open), display_width(close));
    let edges = before + after;
    let mut lines = wrapped(label, width.saturating_sub(edges).max(1), style);
    if lines.is_empty() {
        lines.push(Line::default());
    }
    let inner = block_width(&lines).max(least.saturating_sub(edges));
    let last = lines.len() - 1;
    for (index, line) in lines.iter_mut().enumerate() {
        let pad = inner - spans_display_width(&line.spans);
        let open = if index == 0 { open } else { "" };
        let close = if index == last { close } else { "" };
        line.spans
            .insert(0, Span::styled(format!("{open:<before$}"), edge));
        line.spans
            .push(Span::styled(format!("{:pad$}{close:<after$}", ""), edge));
    }
    lines
}
