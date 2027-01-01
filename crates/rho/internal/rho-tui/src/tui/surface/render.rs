//! Draws a surface as transcript lines: a function of its tree, where the
//! keyboard is, and the width.

use std::cell::Cell;

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
mod buttons;
mod collapsible;
mod controls;
mod field;
mod icons;
mod ink;
mod layout;
mod media;
mod search;
mod tabs;

pub(super) use icons::icon_glyph;
use ink::{accent, danger, secondary, warning};
use layout::{block_width, frame_inner, Titled, MARGIN, MIN_FRAMED};

use super::{
    tree::{Align, Button, ButtonVariant, Control, FieldKind, Node, TextRole},
    Editing, Keyboard, SurfaceView,
};
use crate::tui::{
    feed_image::RenderedImagePlacement,
    markdown::{push_wrapped_markdown_without_copy_button, CodeFenceState, StreamLineStart},
    render::{clip_line, display_width, push_wrapped_text, spans_display_width, LineFill},
    theme::Theme,
};

/// Cells before every leaf, which hold the keyboard's marker.
const GUTTER: usize = 2;

/// The keys on a control whose answer was sent.
const SENT_KEYS: &str = "Answer sent  Tab move  Esc leave";

/// The widest a surface draws, so a form stays readable on a wide terminal.
pub(in crate::tui) const MAX_WIDTH: usize = 80;

/// A block carries the rows to keep visible with its keyboard stop, and the
/// cells of its lines that its pictures are drawn over.
#[derive(Clone, Default)]
pub(in crate::tui) struct Block {
    pub(in crate::tui) lines: Vec<Line<'static>>,
    pub(super) focus: Option<std::ops::Range<usize>>,
    /// The control and rows of each part drawn that opens: sections, tabs
    /// and modals, with what they opened to.
    pub(super) sections: Vec<(usize, std::ops::Range<usize>)>,
    pub(in crate::tui) pictures: Vec<RenderedImagePlacement>,
}

/// Lays out `view`, at most `width` columns wide: the surface in a frame, then
/// the keys that apply to it. `max_image_height` is the most rows a picture in
/// a reply may take. One on a surface takes two thirds of them, which leaves
/// room for the question above it and the buttons below.
pub(in crate::tui) fn surface_layout(
    view: &SurfaceView,
    width: usize,
    max_image_height: u16,
) -> Block {
    layout_with_frame(
        view,
        width,
        max_image_height,
        Some("Alt+U interact"),
        |block, width, border| block.framed(width, border, "│ "),
    )
}

/// The surround owns the outer rows, so focus and pictures travel with the content.
pub(in crate::tui) fn layout_with_frame(
    view: &SurfaceView,
    width: usize,
    max_image_height: u16,
    focus_hint: Option<&'static str>,
    frame: impl FnOnce(Block, usize, Style) -> Block,
) -> Block {
    let width = width.clamp(1, MAX_WIDTH);
    let margin = if width < MIN_FRAMED { 0 } else { MARGIN };
    let painter = Painter {
        inside_card: false,
        row: None,
        margin,
        picture_rows: (usize::from(max_image_height) * 2 / 3).max(1),
        view,
        focused: match &view.keyboard {
            Keyboard::On { index, .. } => Some(*index),
            Keyboard::Away { .. } => None,
        },
    };
    // A card at the root is the surface's own frame, not a second one.
    let content = match &view.tree.root {
        Node::Card(content) => content,
        root => root,
    };
    let border = if painter.focused.is_some() {
        Theme::accent()
    } else {
        Theme::dim()
    };
    let content = painter.card(content, frame_inner(width) - margin);
    let mut block = frame(content, width, border);
    if let Some(hint) = painter.hint(focus_hint) {
        push_wrapped_text(
            &mut block.lines,
            hint,
            width,
            secondary(),
            LineFill::Natural,
        );
    }
    block.lines = block
        .lines
        .into_iter()
        .map(|line| clip_line(line, width))
        .collect();
    block
}

#[derive(Clone, Copy)]
struct Painter<'a> {
    inside_card: bool,
    /// Cells between the width a node is given and the surface's frame, or
    /// none for a node that isn't at the frame. A list of Collapsibles uses
    /// them, so that its actions end at the frame.
    margin: usize,
    /// The most rows a picture takes.
    picture_rows: usize,
    view: &'a SurfaceView,
    /// The control the keyboard is on.
    focused: Option<usize>,
    /// The stop of a long list's row that has the keyboard and no control: the
    /// first line drawn of it takes the marker.
    row: Option<&'a Cell<Option<usize>>>,
}

impl SurfaceView {
    pub(in crate::tui) fn awaits_answer(&self) -> bool {
        let controls = &self.tree.focusables;
        !controls
            .iter()
            .any(|stop| matches!(stop.control, Control::Button(Button::Sent | Button::Locked)))
            || controls.iter().any(|stop| {
                matches!(
                    stop.control,
                    Control::Button(Button::Ready { .. } | Button::Invalid)
                )
            })
    }
}

impl Painter<'_> {
    fn is_focused(&self, focus: Option<usize>) -> bool {
        focus.is_some() && focus == self.focused
    }

    /// Whether the control's value was sent and takes no change yet.
    fn is_locked(&self, focus: Option<usize>) -> bool {
        focus
            .and_then(|focus| self.view.tree.focusables.get(focus))
            .is_some_and(|stop| stop.locked)
    }

    fn label(&self, focus: Option<usize>, style: Style) -> Style {
        if self.is_focused(focus) {
            style.add_modifier(Modifier::UNDERLINED)
        } else {
            style
        }
    }

    fn gutter(&self) -> usize {
        if self.inside_card {
            1
        } else {
            GUTTER
        }
    }
    fn inset(&self, outer: usize) -> usize {
        outer.saturating_sub(self.gutter()).max(1)
    }
    fn marker(&self, focus: Option<usize>) -> Span<'static> {
        if self.is_focused(focus) {
            Span::styled(
                if self.inside_card { "›" } else { "› " },
                accent().add_modifier(Modifier::BOLD),
            )
        } else {
            Span::raw(if self.inside_card { " " } else { "  " })
        }
    }

    /// Puts the gutter before `lines` of the control `focus`, whose marker
    /// stands on line `at`. A control whose value was sent is dimmed.
    fn lead(
        &self,
        mut lines: Vec<Line<'static>>,
        focus: Option<usize>,
        at: usize,
    ) -> Vec<Line<'static>> {
        if self.is_locked(focus) {
            for span in lines.iter_mut().flat_map(|line| &mut line.spans) {
                span.style = ink::sent(span.style);
            }
        }
        let focus = match self.row {
            Some(row) if !lines.is_empty() => row.take().or(focus),
            _ => focus,
        };
        for (i, line) in lines.iter_mut().enumerate() {
            line.spans.insert(0, self.marker(focus.filter(|_| i == at)));
        }
        lines
    }

    fn editing(&self, focus: Option<usize>) -> Option<&Editing> {
        match &self.view.keyboard {
            Keyboard::On {
                editing: Some(editing),
                ..
            } if self.is_focused(focus) => Some(editing),
            Keyboard::On { .. } | Keyboard::Away { .. } => None,
        }
    }

    fn hint(&self, focus_hint: Option<&'static str>) -> Option<&'static str> {
        match &self.view.keyboard {
            Keyboard::Away { reachable: false } => None,
            Keyboard::Away { reachable: true } => focus_hint,
            Keyboard::On {
                editing: Some(_), ..
            } => Some("Enter/Esc done"),
            Keyboard::On { index, .. } if self.is_locked(Some(*index)) => Some(SENT_KEYS),
            Keyboard::On { index, .. } => {
                Some(match self.view.tree.focusables.get(*index)?.control {
                    Control::Field { .. } => "Tab move  Enter edit  Esc leave",
                    Control::Slider { .. } | Control::Tabs { .. } => {
                        "Tab move  Left/Right change  Esc leave"
                    }
                    Control::Collapsible { open: true } => "Tab move  Enter collapse  Esc leave",
                    Control::Collapsible { open: false } => "Tab move  Enter expand  Esc leave",
                    Control::Button(Button::Sent | Button::Locked) => SENT_KEYS,
                    Control::Search if self.searching(*index) => "Tab move  Esc clear",
                    Control::Search => "Type to search  Tab move  Esc leave",
                    Control::Row => "Tab move  Esc leave",
                    Control::Button(_)
                    | Control::Modal
                    | Control::CheckBox { .. }
                    | Control::Choice { .. } => "Tab move  Enter select  Esc leave",
                })
            }
        }
    }

    /// Whether something is typed in the search that `stop` is.
    fn searching(&self, stop: usize) -> bool {
        let mut lists = self.view.tree.lists.iter().zip(&self.view.searches);
        lists.any(|(list, shown)| list.focus == stop && !shown.text.is_empty())
    }

    fn text(&self, text: &str, role: TextRole, width: usize) -> Vec<Line<'static>> {
        // A surface registers no code blocks, so a COPY button would do nothing.
        let mut lines = Vec::new();
        push_wrapped_markdown_without_copy_button(
            &mut lines,
            text,
            width,
            &mut CodeFenceState::default(),
            StreamLineStart::Fresh,
        );
        let style = match role {
            TextRole::Heading => Theme::text_strong(),
            TextRole::Body => return lines,
            TextRole::Caption => secondary(),
        };
        for span in lines.iter_mut().flat_map(|line| &mut line.spans) {
            span.style = span.style.patch(style);
        }
        lines
    }

    fn block(&self, node: &Node, outer: usize) -> Block {
        let mut block = self.unchecked(node, outer);
        let checks = self.checks(node, self.inset(outer));
        block.append_checks(self.lead(checks, /*focus*/ None, /*at*/ 0));
        block
    }

    /// What the checks of `node` say. A button leaves out what a field says
    /// already, and an empty required field is no error until the user has
    /// been there.
    fn checks(&self, node: &Node, width: usize) -> Vec<Line<'static>> {
        let untouched =
            matches!(node, Node::Field { touched: false, value, .. } if value.is_empty());
        let button = matches!(node, Node::Button { .. });
        let mut lines = Vec::new();
        for failure in node.failures() {
            if button && self.view.tree.field_checks.contains(failure) {
                continue;
            }
            if untouched && failure.required.is_some() {
                lines.extend(wrapped(&failure.message, width, secondary()));
                continue;
            }
            let style = if failure.blocks { danger() } else { warning() };
            lines.extend(wrapped(&format!("! {}", failure.message), width, style));
        }
        lines
    }

    /// `node` without what its own checks say.
    fn unchecked(&self, node: &Node, outer: usize) -> Block {
        let width = self.inset(outer);
        // The control's focus, and the line its marker stands on.
        let mut stop = (None, 0);
        let lines = match node {
            Node::Text { text, role } => self.text(text, *role, width),
            Node::Icon(name) => {
                let style = if name == "error" {
                    danger()
                } else {
                    Theme::text()
                };
                vec![Line::from(Span::styled(icon_glyph(name), style))]
            }
            Node::Media {
                kind,
                description,
                url,
            } => return self.media(*kind, description, url, width),
            // A vertical one stands between the cells of a row; `row` draws that.
            Node::Divider | Node::VerticalRule => {
                vec![Line::from(Span::styled("─".repeat(width), Theme::dim()))]
            }
            Node::Row {
                items,
                justify,
                align,
            } => return self.row(items, outer, *justify, *align),
            Node::Column { children, align } => {
                return self.column(children, outer, *align, Titled::No)
            }
            Node::LongList(index) => {
                let (list, shown) = (&self.view.tree.lists[*index], &self.view.searches[*index]);
                return self.long_list(list, shown, outer);
            }
            Node::Card(content) => return self.group(content, outer),
            Node::Tabs {
                focus,
                titles,
                active,
                body,
            } => {
                let mut tabs =
                    self.control(self.tabs(*focus, titles, *active, outer), Some(*focus));
                if let Some(body) = body {
                    tabs.append(self.block(body, outer));
                }
                tabs.sections.push((*focus, 0..tabs.lines.len()));
                return tabs;
            }
            Node::Modal {
                focus,
                label,
                content,
            } => {
                let mark = if content.is_some() { "▾" } else { "▸" };
                let trigger = hanging(
                    Span::styled(mark, secondary()),
                    label,
                    width,
                    self.label(Some(*focus), Theme::text()),
                );
                let mut modal =
                    self.control(self.lead(trigger, Some(*focus), /*at*/ 0), Some(*focus));
                if let Some(content) = content {
                    let inside = Painter { margin: 0, ..*self };
                    modal.append(inside.card(content, width).indented(self.gutter()));
                }
                modal.sections.push((*focus, 0..modal.lines.len()));
                return modal;
            }
            Node::Collapsible { .. } => {
                return self.column(std::slice::from_ref(node), outer, Align::Start, Titled::No);
            }
            Node::Button {
                focus,
                label,
                variant,
                ..
            } => {
                // Its fill shows the keyboard, so it has no marker.
                let lines = self.button(*focus, label, *variant, /*least*/ 0, width);
                return self.control(self.lead(lines, /*focus*/ None, /*at*/ 0), Some(*focus));
            }
            Node::CheckBox {
                focus,
                label,
                checked,
                ..
            } => {
                stop = (*focus, 0);
                hanging(
                    controls::option_mark(/*multiple*/ true, *checked),
                    label,
                    width,
                    self.label(*focus, Theme::text()),
                )
            }
            Node::Field {
                focus,
                label,
                value,
                placeholder,
                kind,
                ..
            } => {
                let mut lines = Vec::new();
                if !label.is_empty() {
                    lines = wrapped(label, width, self.label(*focus, Theme::text_strong()));
                }
                stop = (*focus, lines.len());
                lines.extend(self.value(*focus, value, placeholder, *kind, width));
                lines
            }
            Node::Choices {
                label,
                options,
                multiple,
                chips,
                ..
            } => {
                let mut picker = Block::default();
                if !label.is_empty() {
                    let label = wrapped(label, width, Theme::text_strong());
                    picker.lines = self.lead(label, /*focus*/ None, /*at*/ 0);
                }
                picker.append(if *chips {
                    self.chips(options, *multiple, outer)
                } else {
                    self.options(options, *multiple, width)
                });
                return picker;
            }
            Node::Slider {
                focus,
                label,
                value,
                min,
                max,
                ..
            } => {
                stop = (*focus, 0);
                self.slider(*focus, label, *value, *min, *max, width)
            }
            Node::Placeholder(kind) => {
                wrapped(&format!("Cannot display {kind} here."), width, secondary())
            }
        };
        let (focus, at) = stop;
        self.control(self.lead(lines, focus, at), focus)
    }
}
fn wrapped(text: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    push_wrapped_text(&mut lines, text, width, style, LineFill::Natural);
    lines
}

/// `mark`, then `text` wrapped beside it with a hanging indent.
fn hanging(mark: Span<'static>, text: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    let indent = display_width(&mark.content) + 1;
    let mut mark = Some(mark);
    wrapped(text, width.saturating_sub(indent).max(1), style)
        .into_iter()
        .map(|line| {
            let mut spans = match mark.take() {
                Some(mark) => vec![mark, Span::raw(" ")],
                None => vec![Span::raw(" ".repeat(indent))],
            };
            spans.extend(line.spans);
            Line::from(spans)
        })
        .collect()
}

/// A number as a person writes it: no fraction for a whole number.
pub(super) fn number_text(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        let text = format!("{value:.2}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
