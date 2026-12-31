//! Tab labels wrap with their own rule so selection survives a line break.
use super::{
    ink::{accent, secondary},
    wrapped, Painter, Theme,
};
use ratatui::{
    style::Modifier,
    text::{Line, Span},
};
impl Painter<'_> {
    pub(super) fn tabs(
        &self,
        focus: usize,
        titles: &[String],
        active: usize,
        outer: usize,
    ) -> Vec<Line<'static>> {
        let width = self.inset(outer);
        let mut lines = Vec::new();
        let mut bar = Line::default();
        let mut rule = Line::default();
        for (index, title) in titles.iter().enumerate() {
            let selected = index == active;
            let tab_focus = selected.then_some(focus);
            let style = if selected {
                accent().add_modifier(Modifier::BOLD)
            } else {
                secondary()
            };
            let parts = wrapped(title, width, self.label(tab_focus, style));
            for (part, mut title) in parts.into_iter().enumerate() {
                let size = title.width();
                let gap = if bar.spans.is_empty() { 0 } else { 1 };
                if bar.width() + gap + self.gutter() + size > outer && !bar.spans.is_empty() {
                    finish_bar(
                        &mut lines,
                        std::mem::take(&mut bar),
                        std::mem::take(&mut rule),
                        outer,
                    );
                }
                if !bar.spans.is_empty() {
                    bar.spans.push(Span::raw(" "));
                    rule.spans.push(Span::styled("─", Theme::dim()));
                }
                bar.spans.push(self.marker(tab_focus.filter(|_| part == 0)));
                bar.spans.append(&mut title.spans);
                rule.spans.push(if rule.spans.is_empty() {
                    self.marker(/*focus*/ None)
                } else {
                    Span::styled("─".repeat(self.gutter()), Theme::dim())
                });
                rule.spans.push(if selected {
                    Span::styled("━".repeat(size), accent())
                } else {
                    Span::styled("─".repeat(size), Theme::dim())
                });
            }
        }
        finish_bar(&mut lines, bar, rule, outer);
        lines
    }
}
fn finish_bar(
    lines: &mut Vec<Line<'static>>,
    bar: Line<'static>,
    mut rule: Line<'static>,
    width: usize,
) {
    if !bar.spans.is_empty() {
        rule.spans.push(Span::styled(
            "─".repeat(width.saturating_sub(rule.width())),
            Theme::dim(),
        ));
        lines.extend([bar, rule]);
    }
}
