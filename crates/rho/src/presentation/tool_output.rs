//! What a tool printed, as cards show it.

use std::borrow::Cow;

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

/// `output` without terminal escape sequences, such as colors: a client
/// draws text, so it would show them as `[31m`. An unfinished sequence ends
/// with its line, so it hides no other.
///
/// Only for what a tool printed. A sequence can hide text, so what a call
/// is about to do, such as its command or the file it writes, must stay
/// whole. JSON hides sequences until it is decoded, so strip its strings.
pub(crate) fn strip_escapes(output: &str) -> Cow<'_, str> {
    if !output.contains('\x1b') {
        return Cow::Borrowed(output);
    }
    let lines: Vec<String> = output
        .split('\n')
        .map(|line| anstream::adapter::strip_str(line).to_string())
        .collect();
    Cow::Owned(lines.join("\n"))
}

#[cfg(test)]
#[path = "tool_output_tests.rs"]
mod tests;
