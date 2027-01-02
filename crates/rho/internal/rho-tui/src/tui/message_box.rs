//! The message box as a view: which parts it has, and what Rho draws in each.

use ratatui::{layout::Rect, style::Style, text::Line};
use rho_tui_parts::{Fit, Measured, Part, Piece, Spots};

use super::{
    divider::{labeled_divider_line, DividerCaption},
    palette::PaletteFrame,
    request_band::TO_MESSAGE,
    screen_layout::ScreenLayout,
    view_composer::ComposerFrame,
    App, ComposerMode, Theme,
};

/// What Rho draws itself in the message box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Slot {
    /// Commands and files that match what is typed.
    Suggestions,
    Attachments,
    /// The text, or what takes its place, such as a request or a picker.
    Input,
}

/// Rho's own texts in the upper rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Label {
    Mode,
    Calls,
    MissingHooks,
    Advisor,
}

pub(super) type MeasuredBox = Measured<Slot, Label>;
pub(super) type Pieces = Vec<(Piece<Slot, Label>, Rect)>;

fn message_box() -> Part<Slot, Label> {
    Part::Box {
        child: Box::new(Part::Column(vec![
            Part::Slot(Slot::Suggestions),
            Part::Slot(Slot::Attachments),
            Part::Slot(Slot::Input),
        ])),
        spots: Spots {
            top_left: vec![Label::Mode, Label::Calls],
            top_right: vec![Label::MissingHooks, Label::Advisor],
        },
    }
}

/// Where `pieces` have `slot`.
pub(super) fn area_of(pieces: &Pieces, slot: Slot) -> Rect {
    let is_slot = |(piece, _): &&(Piece<Slot, Label>, Rect)| *piece == Piece::Slot(slot);
    pieces
        .iter()
        .find(is_slot)
        .map_or(Rect::ZERO, |(_, area)| *area)
}

impl App {
    /// Whether the message itself is in the box, with its attachments.
    pub(super) fn message_shown(&self) -> bool {
        let in_box = matches!(self.input_ui.composer(), ComposerMode::Input)
            && self.chat.focus.on_composer();
        self.window.panel().is_none() && (in_box || self.input_ui.message_below_request())
    }

    pub(super) fn measure_message_box(
        &self,
        input: &ComposerFrame,
        suggestions: usize,
        width: usize,
    ) -> MeasuredBox {
        message_box().measure(&|slot| match slot {
            Slot::Suggestions => (suggestions, Fit::Rigid),
            Slot::Attachments => (self.attachment_rows(width), Fit::First),
            Slot::Input => (input.lines.len(), Fit::Scrolls),
        })
    }

    /// The rows of the box at `layout.message_box`.
    pub(super) fn message_box_lines(
        &self,
        pieces: &Pieces,
        layout: &ScreenLayout,
        input: &mut ComposerFrame,
        suggestions: &mut PaletteFrame,
    ) -> Vec<Line<'static>> {
        let width = usize::from(layout.message_box.width);
        let mut lines = Vec::with_capacity(usize::from(layout.message_box.height));
        for (piece, area) in pieces {
            let rows = usize::from(area.height);
            if rows == 0 {
                continue;
            }
            match piece {
                Piece::TopRule(spots) => lines.push(self.top_rule(spots, width)),
                Piece::BottomRule => {
                    lines.push(labeled_divider_line(
                        /*left*/ None,
                        /*right*/ None,
                        self.rule_style(),
                        width,
                    ));
                }
                Piece::Slot(Slot::Suggestions) => {
                    lines.extend(
                        std::mem::take(&mut suggestions.lines)
                            .into_iter()
                            .take(rows),
                    );
                }
                Piece::Slot(Slot::Attachments) => {
                    let layout = self.composer_attachment_layout(width);
                    let first_row = layout.first_row(*area);
                    lines.extend(layout.lines.into_iter().skip(first_row));
                }
                Piece::Slot(Slot::Input) => lines.extend(
                    std::mem::take(&mut input.lines)
                        .into_iter()
                        .skip(layout.composer_start)
                        .take(rows),
                ),
            }
        }
        lines
    }

    fn top_rule(&self, spots: &Spots<Label>, width: usize) -> Line<'static> {
        let side = |labels: &[Label]| {
            let captions = labels.iter().map(|label| self.label_caption(*label));
            captions.fold(None, DividerCaption::joined)
        };
        labeled_divider_line(
            side(&spots.top_left),
            side(&spots.top_right),
            self.rule_style(),
            width,
        )
    }

    fn label_caption(&self, label: Label) -> Option<DividerCaption> {
        match label {
            Label::Mode if self.input_ui.message_below_request() => {
                let caption = self.tab_goes_to_message().then_some(TO_MESSAGE);
                DividerCaption::new(caption, Theme::input_prompt())
            }
            Label::Mode => DividerCaption::new(self.composer_mode_captions(), self.rule_style()),
            Label::Calls => self.session_calls_caption(),
            Label::MissingHooks => self.missing_hooks_caption(),
            // In every composer mode, so that what takes the box does not hide
            // who reviews the session.
            Label::Advisor => {
                let status = self.advisor_status();
                let style = if status.needs_model() {
                    Theme::warning()
                } else {
                    self.rule_style()
                };
                DividerCaption::new(status.divider_labels(), style)
            }
        }
    }

    /// The box's rules, in the color of what has the keyboard.
    fn rule_style(&self) -> Style {
        match self.input_ui.composer() {
            // The message's own rules, while the request above it has the
            // keyboard.
            _ if self.window.panel().is_some() || !self.chat.focus.on_composer() => {
                Theme::input_prompt()
            }
            _ if self.input_ui.message_below_request() => Theme::dim(),
            ComposerMode::Input => Theme::reasoning_input_border(self.info.runtime.reasoning),
            ComposerMode::Picker(_)
            | ComposerMode::Side
            | ComposerMode::Questionnaire(_)
            | ComposerMode::Approval(_)
            | ComposerMode::SecretAsk(_)
            | ComposerMode::InlineChoice(_) => Theme::input_prompt(),
            ComposerMode::ProxyMonitor(_)
            | ComposerMode::TextInput(_)
            | ComposerMode::InteractivePending(_) => Theme::dim(),
        }
    }
}
