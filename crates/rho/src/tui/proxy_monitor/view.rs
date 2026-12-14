use ratatui::{layout::Position, style::Style};
use rho_protocol::{MonitorFailure, MonitorState};

use super::{Operation, Step, Wizard};
use crate::tui::{
    line_editor_view::EditorPresentation,
    render::{push_wrapped_text, LineFill},
    view_composer::{editor_frame, ComposerFrame},
    Theme,
};

impl Wizard {
    pub(in crate::tui) fn retain_frame(
        &mut self,
        frame: &mut ComposerFrame,
        visible: std::ops::Range<usize>,
    ) {
        let height = visible.len();
        self.fully_visible = visible.start == 0 && frame.lines.len() <= height;
        if !self.fully_visible {
            let needed = frame.lines.len();
            frame.lines.fill(ratatui::text::Line::default());
            let Some(first) = frame.lines.get_mut(visible.start) else {
                return;
            };
            *first = ratatui::text::Line::styled(
                format!("Resize for setup · {needed} rows needed, {height} available · Esc skip"),
                Theme::warning(),
            );
            return;
        }
        if let (Step::Address(_, editor) | Step::Key(_, _, editor), Some(window)) =
            (&mut self.step, frame.editor_window)
        {
            editor.retain_window(window);
        }
    }

    pub(in crate::tui) fn frame(&self, width: usize) -> ComposerFrame {
        let mut lines = Vec::new();
        let mut line = |text: &str, style: Style| {
            push_wrapped_text(&mut lines, text, width, style, LineFill::Natural)
        };
        let mut field = None;
        match &self.step {
            Step::Offer(state) => {
                line("Optional quota monitoring", Theme::accent());
                line(
                    "CLIProxyAPI inference saved. Monitor all eligible accounts, now and in the future.",
                    Theme::text(),
                );
                line(
                    "Paired users with model access can view and refresh anonymous quota.",
                    Theme::text(),
                );
                line(
                    "Trust the v8 server and plugins. Use a separate administrative key.",
                    Theme::text(),
                );
                line(association(*state), Theme::dim());
                line(
                    if *state == MonitorState::Off {
                        "Enter set up · Esc skip"
                    } else {
                        "Enter change · Esc keep current"
                    },
                    Theme::dim(),
                );
            }
            Step::Address(_, editor) => {
                line("Dashboard or management URL", Theme::accent());
                line(
                    "Use the full management.html or /v8/management URL.",
                    Theme::text(),
                );
                field = Some((
                    editor,
                    EditorPresentation::Plain,
                    "Enter preview · Esc skip",
                ));
            }
            Step::Confirm(state, preview) => {
                line("Confirm the destination on this machine", Theme::accent());
                line(&format!("Inference: {}", self.base), Theme::text());
                line(
                    &format!("Management: {}", preview.destination),
                    Theme::text(),
                );
                line(association(*state), Theme::dim());
                line("Enter confirm destination · Esc skip", Theme::dim());
            }
            Step::Key(_, preview, editor) => {
                line(
                    "Dedicated management key (not the inference key)",
                    Theme::accent(),
                );
                line(&preview.destination, Theme::text());
                line(
                    "Test lists accounts without saving or reading quota.",
                    Theme::text(),
                );
                field = Some((editor, EditorPresentation::Masked, "Enter test · Esc skip"));
            }
            Step::Waiting(operation, _) => line(
                match operation {
                    Operation::Inspecting => "Checking local monitoring… · Esc skip",
                    Operation::Previewing => "Checking destination… · Esc skip",
                    Operation::Testing => "Checking account coverage… · Esc skip",
                    Operation::Saving => "Saving… · Esc stop waiting (save may still finish)",
                },
                Theme::dim(),
            ),
            Step::Review {
                state,
                destination,
                eligible,
                skipped,
                ..
            } => {
                line(
                    if *skipped == 0 {
                        "Plugin coverage"
                    } else {
                        "Partial plugin coverage"
                    },
                    Theme::accent(),
                );
                line(
                    &format!("{eligible} eligible, {skipped} skipped. No quota read yet."),
                    Theme::text(),
                );
                line(destination, Theme::text());
                line(association(*state), Theme::text());
                line("e enable · r retry · Esc skip", Theme::dim());
            }
            Step::Retry(message) => {
                line(message, Theme::warning());
                line("Enter retry · Esc skip", Theme::dim());
            }
            Step::Done(message) => {
                line(message, Theme::text());
                line("Enter/Esc continue", Theme::dim());
            }
        }
        if let Some((editor, mode, prompt)) = field {
            let mut frame = editor_frame(prompt, editor.viewport(mode, width), width);
            frame.cursor.y += lines.len() as u16;
            lines.append(&mut frame.lines);
            frame.lines = lines;
            return frame;
        }
        ComposerFrame::new(lines, Position::default())
    }
}

pub(super) fn association(state: MonitorState) -> &'static str {
    match state {
        MonitorState::Off => "Monitoring is off.",
        MonitorState::CurrentProfile => {
            "Monitoring is on for this profile. Enabling again replaces it."
        }
        MonitorState::Other => "Monitoring is on for another setup. Enabling here replaces it.",
        _ => "Monitoring status unknown.",
    }
}

pub(super) fn failure(reason: MonitorFailure) -> String {
    let message = match reason {
        MonitorFailure::TooLarge {
            budget,
            limit,
            observed,
        } => {
            return format!(
                "{budget} exceeded {limit} bytes ({observed} received). Check the inventory size."
            );
        }
        MonitorFailure::TimedOut { seconds } => {
            return format!(
                "Test timed out after {seconds}s. Check the service and network from this machine."
            );
        }
        MonitorFailure::Certificate => {
            "Certificate not trusted. Check the hostname, validity, full certificate chain \
             and issuing CA trust on this machine."
        }
        MonitorFailure::Connection => {
            "Could not connect. Check the address, port, server and network from this machine."
        }
        MonitorFailure::Denied => {
            "Key denied. Check management access and enter the dedicated management key again."
        }
        MonitorFailure::Unsupported => {
            "No compatible plugin found. Check the management URL and v8 quota plugin \
             on an eligible account."
        }
        MonitorFailure::Redirect => "Redirect refused. Enter the final management URL.",
        MonitorFailure::RateLimited => "Rate limited. Try again later.",
        MonitorFailure::Incomplete | MonitorFailure::Service => {
            "Could not confirm coverage. Check the service and account inventory."
        }
        _ => super::UNKNOWN,
    };
    message.into()
}
