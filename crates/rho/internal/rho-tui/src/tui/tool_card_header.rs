//! Header dialects share the card's styled wrapping and continuation geometry.

use ratatui::text::{Line, Span};
use rho_protocol::display::{ToolCard, ToolCardStatus, ToolFact, ToolHeader};

use super::{
    header_wrap_continuation_prefix, pad_spans_line, push_wrapped_prefixed,
    push_wrapped_prefixed_linked,
};
use crate::tui::{
    path_links::{PathLinkStyle, PathLinker},
    syntax::highlight_source_spans,
    text_links::{spans_and_links, LinkedRun, RowLink},
    theme::Theme,
};

/// Pushes the header rows. A call whose argument is one path `linker` knows
/// to be a file shows it linked, and records where in `links`.
pub(super) fn push_header_line(
    lines: &mut Vec<Line<'static>>,
    links: &mut Vec<RowLink>,
    card: &ToolCard,
    status: ToolCardStatus,
    width: usize,
    linker: &mut PathLinker<'_>,
) {
    // Keep the status marker on the first row and hang wrapped arguments below
    // their prefix so long streamed arguments remain visible.
    let marker = if goes_on_in_background(card, status) {
        Span::styled(
            format!("{} ", ToolCardStatus::Running.marker()),
            Theme::dim(),
        )
    } else {
        Span::styled(format!("{} ", status.marker()), Theme::tool_marker(status))
    };
    match &card.header {
        ToolHeader::Call { verb, primary } => {
            let mut prefix = vec![
                marker,
                Span::styled(verb.clone(), Theme::tool_verb(card.family)),
            ];
            match primary.as_ref().filter(|primary| !primary.is_empty()) {
                Some(primary) => {
                    prefix.push(Span::styled("(", Theme::tool_primary()));
                    let mut runs = linker
                        .whole(primary, PathLinkStyle::transcript())
                        .unwrap_or_else(|| vec![LinkedRun::plain(primary, Theme::tool_primary())]);
                    runs.push(LinkedRun::plain(")", Theme::tool_primary()));
                    let (wrappable, run_links) = spans_and_links(&runs);
                    push_wrapped_prefixed_linked(
                        lines,
                        &run_links,
                        links,
                        prefix,
                        wrappable,
                        width,
                        header_wrap_continuation_prefix,
                    );
                }
                None => lines.push(pad_spans_line(prefix, width)),
            }
        }
        ToolHeader::Shell { prompt, command } => {
            let mut prefix = vec![
                marker,
                Span::styled(prompt.clone(), Theme::tool_verb(card.family)),
            ];
            match command.as_ref().filter(|command| !command.is_empty()) {
                Some(command) => {
                    prefix.push(Span::raw(" "));
                    let wrappable = shell_command_spans(prompt, command);
                    push_wrapped_prefixed(
                        lines,
                        prefix,
                        wrappable,
                        width,
                        header_wrap_continuation_prefix,
                    );
                }
                None => lines.push(pad_spans_line(prefix, width)),
            }
        }
        ToolHeader::StatusFirst { identity, detail } => {
            let mut prefix = vec![
                marker,
                Span::styled(identity.clone(), Theme::tool_verb(card.family)),
            ];
            if detail.is_empty() {
                lines.push(pad_spans_line(prefix, width));
            } else {
                prefix.push(Span::raw("  "));
                let wrappable = vec![Span::styled(detail.clone(), Theme::text())];
                push_wrapped_prefixed(
                    lines,
                    prefix,
                    wrappable,
                    width,
                    header_wrap_continuation_prefix,
                );
            }
        }
        // `Unknown`, or a dialect a newer protocol adds: the marker alone.
        _ => lines.push(pad_spans_line(vec![marker], width)),
    }
}

/// Whether `card` is of a shell call that returned while its command ran on:
/// it counts how long the call waited, where a finished command has its exit.
/// Neither done nor running, as nothing updates the card when it ends.
fn goes_on_in_background(card: &ToolCard, status: ToolCardStatus) -> bool {
    status == ToolCardStatus::Ok
        && matches!(card.header, ToolHeader::Shell { .. })
        && card
            .facts
            .iter()
            .any(|fact| matches!(fact, ToolFact::Count { .. }))
        && !card
            .facts
            .iter()
            .any(|fact| matches!(fact, ToolFact::Exit { .. }))
}

/// Highlight a shell header while preserving its exact text for styled wrapping.
fn shell_command_spans(prompt: &str, command: &str) -> Vec<Span<'static>> {
    let language = if prompt.eq_ignore_ascii_case("PS") {
        "powershell"
    } else {
        "bash"
    };
    highlight_source_spans(language, command, Theme::tool_primary())
}
