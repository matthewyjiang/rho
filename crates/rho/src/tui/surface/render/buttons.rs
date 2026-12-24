//! The one look of a surface's buttons, in a form and in a list.

use super::{
    block_width, spans_display_width, wrapped, Button, ButtonVariant, Control, Painter, Theme,
};
use ratatui::{
    style::Modifier,
    text::{Line, Span},
};

/// Cells on each side of a button's label. Every state uses them all, so
/// focus and an answer move nothing.
pub(super) const EDGE: usize = 2;

#[derive(Clone, Copy)]
enum Look {
    Ready,
    Sent,
    /// Another button of its group sent the answer.
    Locked,
    Invalid,
}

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
        let look = match self.view.tree.focusables.get(focus).map(|f| &f.control) {
            Some(Control::Button(Button::Ready { .. })) => Look::Ready,
            Some(Control::Button(Button::Sent) | Control::Answer { sent: true, .. }) => Look::Sent,
            Some(Control::Button(Button::Locked) | Control::Answer { action: None, .. }) => {
                Look::Locked
            }
            Some(Control::Answer { .. }) => Look::Ready,
            _ => Look::Invalid,
        };
        let strong = Theme::accent().add_modifier(Modifier::BOLD);
        let (mut edge, mut style) = match (look, variant) {
            (Look::Sent, _) | (Look::Ready, ButtonVariant::Primary) => (strong, strong),
            (Look::Ready, ButtonVariant::Default) => (Theme::dim(), Theme::text()),
            (Look::Ready, ButtonVariant::Borderless) => (
                Theme::dim(),
                Theme::accent().add_modifier(Modifier::UNDERLINED),
            ),
            (Look::Invalid, _) => (Theme::dim(), Theme::dim()),
            (Look::Locked, _) => (
                Theme::dim(),
                Theme::dim().add_modifier(Modifier::CROSSED_OUT),
            ),
        };
        if self.is_focused(Some(focus)) {
            // Reversed, not a background color, which NO_COLOR would drop.
            edge = strong.add_modifier(Modifier::REVERSED);
            style = style.patch(edge);
        }
        let (open, close) = match (look, variant) {
            (Look::Sent, _) => ("✓ ", "  "),
            (_, ButtonVariant::Primary) => ("[[", "]]"),
            (_, ButtonVariant::Default) => ("[ ", " ]"),
            (_, ButtonVariant::Borderless) => ("  ", "  "),
        };
        let mut lines = wrapped(label, width.saturating_sub(2 * EDGE).max(1), style);
        if lines.is_empty() {
            lines.push(Line::default());
        }
        let inner = block_width(&lines).max(least.saturating_sub(2 * EDGE));
        let last = lines.len() - 1;
        for (index, line) in lines.iter_mut().enumerate() {
            let pad = " ".repeat(inner - spans_display_width(&line.spans));
            let open = if index == 0 { open } else { "  " };
            let close = if index == last { close } else { "  " };
            line.spans.insert(0, Span::styled(open, edge));
            line.spans.push(Span::styled(format!("{pad}{close}"), edge));
        }
        lines
    }
}
