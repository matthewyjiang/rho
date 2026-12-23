//! What a tool printed, as cards show it.

use rho_protocol::display::{ToolBody, ToolCard, ToolFact};

/// A command's output as body lines: stdout, then stderr under a `stderr:`
/// label, as the model reads it.
pub(crate) fn stream_lines(stdout: &str, stderr: &str) -> Vec<String> {
    let mut lines = Vec::new();
    if !stdout.trim().is_empty() {
        lines.extend(stdout.trim_end().lines().map(str::to_owned));
    }
    if !stderr.trim().is_empty() {
        lines.push("stderr:".to_owned());
        lines.extend(stderr.trim_end().lines().map(str::to_owned));
    }
    lines
}

/// Removes terminal escape sequences, such as colors, from the tool output
/// on `card`: a client draws text, so it would show them as `[31m`. Source
/// code and diffs keep theirs, which are part of a file.
pub(crate) fn strip_escapes(card: &mut ToolCard) {
    for fact in &mut card.facts {
        if let ToolFact::Text { text } | ToolFact::Meta { text } | ToolFact::Error { text } = fact {
            strip(text);
        }
    }
    match &mut card.body {
        ToolBody::Lines(lines) | ToolBody::Search { lines, .. } => {
            lines.iter_mut().for_each(strip);
        }
        ToolBody::None | ToolBody::Code { .. } | ToolBody::Diff(_) => {}
    }
}

fn strip(text: &mut String) {
    if text.contains('\x1b') {
        *text = anstream::adapter::strip_str(text).to_string();
    }
}

#[cfg(test)]
#[path = "tool_output_tests.rs"]
mod tests;
