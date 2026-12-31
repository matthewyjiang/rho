//! What the selected row wants, or last said.

use ratatui::{
    style::Style,
    text::{Line, Span},
};
use rho_protocol::{Ask, InputRequest, PullRequestRollup, PullRequestState, PullRequestSummary};

use super::{nodes::Node, reads::Preview};
use crate::tui::{
    approval::{push_indented, ApprovalPrompt},
    message_render::render_assistant_content,
    render::{display_width, truncate_one_line, wrap_text_lines},
    statusline::path::compact_cwd,
    Theme,
};

/// Fewer rows than this have no room for what the row itself says already.
const HEADED_ROWS: usize = 10;
const TITLE_ROWS: usize = 2;
const PROMPT_ROWS: usize = 3;

impl Node {
    /// Whether the pane shows the end of the conversation, rather than what
    /// the session asks or why it failed.
    pub(super) fn shows_preview(&self) -> bool {
        !self.asks() && self.failure.is_none()
    }
}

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

/// The pane for `node` in `rows` rows.
pub(super) fn pane_lines(
    node: &Node,
    preview: Option<&Preview>,
    width: usize,
    rows: usize,
    ask: AskScroll<'_>,
) -> Vec<Line<'static>> {
    let mut lines = if rows < HEADED_ROWS {
        Vec::new()
    } else {
        head_lines(node, width)
    };
    let room = rows.saturating_sub(lines.len()).max(1);
    lines.extend(scrolled(about_lines(node, width), room, ask));
    if !node.shows_preview() {
        return lines;
    }
    if let Some(prompt) = node.prompt.as_ref().filter(|_| rows >= HEADED_ROWS) {
        let mut wrapped = wrap_text_lines(prompt, width.saturating_sub(2), Theme::dim());
        wrapped.truncate(PROMPT_ROWS);
        for (at, mut line) in wrapped.into_iter().enumerate() {
            let mark = if at == 0 { "› " } else { "  " };
            line.spans.insert(0, Span::styled(mark, Theme::dim()));
            lines.push(line);
        }
        lines.push(Line::default());
    }
    if let Some(reply) = preview.and_then(|preview| preview.reply.as_ref()) {
        let mut reply = render_assistant_content(reply, width).lines;
        while reply.last().is_some_and(|line| line.width() == 0) {
            reply.pop();
        }
        // Its end is what it came to.
        let room = rows.saturating_sub(lines.len()).max(1);
        if reply.len() > room {
            reply = reply.split_off(reply.len() + 1 - room);
            lines.push(Line::styled("…", Theme::dim()));
        }
        lines.extend(reply);
    }
    lines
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
fn head_lines(node: &Node, width: usize) -> Vec<Line<'static>> {
    let mut lines = wrap_text_lines(&node.title, width, Theme::text_strong());
    lines.truncate(TITLE_ROWS);
    let facts = std::iter::once(compact_cwd(&node.path))
        .chain(node.facts.iter().cloned())
        .collect::<Vec<_>>()
        .join(" · ");
    lines.push(Line::styled(truncate_one_line(&facts, width), Theme::dim()));
    if let Some(named) = &node.pull_request {
        let number = truncate_one_line(&named.name, width);
        let room = width.saturating_sub(display_width(&number) + 1);
        let title = truncate_one_line(&named.summary.title, room);
        lines.push(Line::from(vec![
            Span::styled(number, pull_request_style(&named.summary)),
            Span::styled(format!(" {title}"), Theme::dim()),
        ]));
    }
    lines.push(Line::styled("─".repeat(width), Theme::dim()));
    lines
}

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

/// A pull request number's colour, by what it still needs.
pub(super) fn pull_request_style(pull_request: &PullRequestSummary) -> Style {
    match (pull_request.state, pull_request.rollup) {
        (PullRequestState::Merged | PullRequestState::Closed, _) => Theme::dim(),
        (_, PullRequestRollup::Failing) => Theme::error(),
        (PullRequestState::Draft, _) => Theme::dim(),
        (_, PullRequestRollup::Passing) => Theme::success(),
        (_, PullRequestRollup::Pending) => Theme::warning(),
        _ => Theme::dim(),
    }
}

#[cfg(test)]
#[path = "pane_tests.rs"]
mod tests;
