//! Controls use the same focus gutter in a form, a row and a card.
use super::{
    buttons::enclosed,
    hanging,
    ink::{self, accent, secondary},
    number_text, wrapped, Block, Painter, Theme,
};
use crate::tui::{render::display_width, surface::tree::ChoiceOption};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

/// A check box, or one option of a picker.
#[derive(Clone, Copy)]
pub(super) struct Choosable<'a> {
    pub(super) focus: Option<usize>,
    pub(super) label: &'a str,
    pub(super) selected: bool,
    /// Whether others can be selected beside it.
    pub(super) multiple: bool,
}

impl Painter<'_> {
    /// An option in a list's block of actions, at least `least` wide and with
    /// the keyboard's gutter before it. Only a choice that was made has the
    /// chips' fill there: filled ones above each other would look like a group.
    pub(super) fn chip(&self, option: Choosable<'_>, least: usize, width: usize) -> Block {
        let Choosable {
            focus,
            label,
            selected,
            multiple,
        } = option;
        let fill = self.chip_style(focus, selected, Theme::text());
        let style = self.option_label(focus, selected, fill);
        let open = format!(" {} ", option_mark(multiple, selected).content);
        let lines = enclosed((&open, " "), fill, label, style, least, width);
        self.control(self.lead(lines, focus, /*at*/ 0), focus)
    }

    /// The style of an option; `open` is for one neither chosen nor locked.
    fn chip_style(&self, focus: Option<usize>, selected: bool, open: Style) -> Style {
        if self.is_locked(focus) {
            ink::sent(Theme::text())
        } else if selected {
            ink::legible(ink::wash().patch(accent()))
        } else {
            open
        }
    }

    /// The style of an option's label, struck through where the option was not
    /// chosen and can't be any more.
    fn option_label(&self, focus: Option<usize>, selected: bool, style: Style) -> Style {
        let style = self.label(focus, style);
        if self.is_locked(focus) && !selected {
            style.add_modifier(Modifier::CROSSED_OUT)
        } else {
            style
        }
    }

    /// Options side by side, on as many lines as they need.
    pub(super) fn chips(&self, options: &[ChoiceOption], multiple: bool, outer: usize) -> Block {
        let width = self.inset(outer);
        let mut lines = Vec::new();
        let mut tags = Line::default();
        for o in options {
            let mark = option_mark(multiple, o.selected);
            let style = self.chip_style(o.focus, o.selected, ink::wash());
            let style = self.option_label(o.focus, o.selected, style);
            let text = format!(" {} {} ", mark.content, o.label);
            if !tags.spans.is_empty()
                && tags.width() + 1 + self.gutter() + display_width(&text) > outer
            {
                lines.push(std::mem::take(&mut tags));
            }
            if display_width(&text) > width {
                lines.extend(self.lead(
                    hanging(mark, &o.label, width, style),
                    o.focus,
                    /*at*/ 0,
                ));
            } else {
                if !tags.spans.is_empty() {
                    tags.spans.push(Span::raw(" "));
                }
                tags.spans.push(self.marker(o.focus));
                tags.spans.push(Span::styled(text, style));
            }
        }
        if !tags.spans.is_empty() {
            lines.push(tags);
        }
        let mut stops = options.iter().map(|o| o.focus);
        let focus = stops.find(|focus| self.is_focused(*focus)).flatten();
        self.control(lines, focus)
    }

    /// Options below each other.
    pub(super) fn options(&self, options: &[ChoiceOption], multiple: bool, width: usize) -> Block {
        let mut list = Block::default();
        for o in options {
            let lines = hanging(
                option_mark(multiple, o.selected),
                &o.label,
                width,
                self.option_label(o.focus, o.selected, Theme::text()),
            );
            list.append(self.control(self.lead(lines, o.focus, /*at*/ 0), o.focus));
        }
        list
    }

    pub(super) fn slider(
        &self,
        focus: Option<usize>,
        label: &str,
        value: f64,
        min: f64,
        max: f64,
        width: usize,
    ) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        let (start, end, number) = (number_text(min), number_text(max), number_text(value));
        if !label.is_empty() {
            lines = wrapped(label, width, self.label(focus, Theme::text_strong()));
        }
        if let Some(last) = lines
            .last_mut()
            .filter(|last| last.width() + 2 + number.len() <= width)
        {
            last.spans
                .push(Span::styled(format!("  {number}"), accent()));
        } else {
            lines.extend(wrapped(&number, width, accent()));
        }

        let track = width
            .saturating_sub(start.len() + end.len() + 2)
            .clamp(1, 32);
        let filled = if max > min {
            (((value - min) / (max - min)) * (track - 1) as f64).round() as usize
        } else {
            0
        };
        if width < start.len() + end.len() + 3 {
            lines.extend(wrapped(&format!("{start}–{end}"), width, Theme::text()));
        } else {
            lines.push(Line::from(vec![
                Span::styled(format!("{start} "), secondary()),
                Span::styled(format!("{}●", "━".repeat(filled)), accent()),
                Span::styled("─".repeat(track - 1 - filled), Theme::dim()),
                Span::styled(format!(" {end}"), secondary()),
            ]));
        }
        lines
    }
}

/// The mark of a checkbox or a choice: its shape says whether it is selected.
pub(super) fn option_mark(multiple: bool, selected: bool) -> Span<'static> {
    let mark = match (multiple, selected) {
        (true, true) => "■",
        (true, false) => "□",
        (false, true) => "●",
        (false, false) => "○",
    };
    Span::styled(mark, if selected { accent() } else { secondary() })
}
