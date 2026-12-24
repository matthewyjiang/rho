//! Draws a `Facts`.

use ratatui::text::{Line, Span};
use rho_a2ui::Fact;

use super::{display_width, list::cell, side_by_side, wrapped, Painter, Theme, ROW_GAP};

impl Painter<'_> {
    /// Labelled values, in two columns where all of them have room.
    pub(super) fn facts(&self, facts: &[Fact], width: usize) -> Vec<Line<'static>> {
        let label = facts.iter().map(|fact| display_width(&fact.label));
        let label = label.max().unwrap_or(0).min(width / 2);
        let widest = facts.iter().map(|fact| display_width(&fact.value)).max();
        let column = width.saturating_sub(ROW_GAP) / 2;
        if facts.len() > 3 && label + 1 + widest.unwrap_or(0) <= column {
            let (left, right) = facts.split_at(facts.len().div_ceil(2));
            let side = |facts: &[Fact]| (column, fact_lines(facts, label, column));
            return side_by_side(vec![side(left), side(right)]);
        }
        fact_lines(facts, label, width)
    }
}

fn fact_lines(facts: &[Fact], label: usize, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for fact in facts {
        let value = wrapped(
            &fact.value,
            width.saturating_sub(label + 1).max(1),
            Theme::text(),
        );
        for (row, value) in value.into_iter().enumerate() {
            let name = if row == 0 { fact.label.as_str() } else { "" };
            let mut spans = cell(name, label, Theme::dim());
            spans.push(Span::raw(" "));
            spans.extend(value.spans);
            lines.push(Line::from(spans));
        }
    }
    lines
}
