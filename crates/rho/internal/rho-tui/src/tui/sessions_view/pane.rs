//! An ask or a failure, under the selected session.
use super::Node;
use crate::tui::{
    approval::{push_indented, ApprovalPrompt},
    message_render::render_assistant_content,
    render::wrap_text_lines,
    Theme,
};
use ratatui::{style::Style, text::Line};
use rho_protocol::{Ask, InputRequest};
/// Which part of an ask shows.
#[derive(Clone, Copy)]
pub(super) struct AskScroll<'a> {
    /// Its first line on show, which is held to what there is.
    pub(super) top: &'a std::cell::Cell<usize>,
    /// Set to how many of its lines show; none when it is cut where no line
    /// is left to say so.
    pub(super) rows: &'a std::cell::Cell<usize>,
    /// Set to whether some of its lines don't show.
    pub(super) cut: &'a std::cell::Cell<bool>,
    /// What the last line says when more follow.
    pub(super) more: &'static str,
}

/// `room` of `lines`, the last of which says so when more follow.
pub(super) fn scrolled(
    mut lines: Vec<Line<'static>>,
    room: usize,
    AskScroll {
        top,
        rows,
        cut,
        more,
    }: AskScroll<'_>,
) -> Vec<Line<'static>> {
    cut.set(lines.len() > room);
    if lines.len() <= room {
        top.set(0);
        rows.set(lines.len());
        return lines;
    }
    // One row goes to the line that says there is more.
    let shown = room.saturating_sub(1).max(1);
    rows.set(if room > 1 { shown } else { 0 });
    top.set(top.get().min(lines.len() - room));
    lines.drain(..top.get());
    if lines.len() > room {
        lines.truncate(shown);
        if room > 1 {
            lines.push(Line::styled(more, Theme::dim()));
        }
    }
    lines
}

/// What names the session: title, folder and facts, and its pull request.
/// What the session asks, or why it failed, then how much waits on its
/// surfaces; nothing for the rest.
pub(super) fn about_lines(node: &Node, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if let Some((_, request)) = &node.ask {
        lines.extend(ask_lines(request, width));
    } else if node.asks() {
        lines.push(Line::styled("waits for an answer", Theme::warning()));
    } else if let Some(failure) = &node.failure {
        lines.extend(wrap_text_lines(failure, width, Theme::error()));
    }
    if let Some(count) = node.waiting {
        lines.push(Line::styled(format!("{count} waiting"), Theme::warning()));
    }
    lines
}

/// The request, as the session's own prompt words it.
fn ask_lines(request: &InputRequest, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut add = |text: &str, style: Style| lines.extend(wrap_text_lines(text, width, style));
    match &request.ask {
        Ask::Approval(ask) => {
            for (at, line) in ApprovalPrompt::of_daemon_ask(ask)
                .summary()
                .iter()
                .enumerate()
            {
                let style = match at {
                    0 => Theme::warning(),
                    1 => Theme::text(),
                    _ => Theme::dim(),
                };
                push_indented(&mut lines, line, width.max(1), style);
            }
        }
        Ask::PlanApproval(plan) => {
            add("Plan to approve", Theme::warning());
            lines.extend(render_assistant_content(&plan.plan, width).lines);
        }
        Ask::Question(question) => {
            for asked in &question.questions {
                add(&asked.prompt, Theme::warning());
                for choice in &asked.choices {
                    add(&format!("· {}", choice.label), Theme::text());
                }
            }
        }
        Ask::Secret(secret) => add(
            &format!("{} for {}", secret.name, secret.server),
            Theme::warning(),
        ),
        Ask::SessionSecret(secret) => add(&secret.name, Theme::warning()),
        // `Ask` is non-exhaustive.
        _ => add("asks something this rho cannot show", Theme::dim()),
    }
    lines
}

#[cfg(test)]
#[path = "pane_tests.rs"]
mod tests;
