//! Which of a model's answers a client may show as the person's likely next
//! message. The model read text other people wrote, and one keypress puts
//! the answer in the person's message box.

use std::sync::LazyLock;

use regex::Regex;

/// The longest suggestion shown. The model is asked for under 20 words; a
/// longer answer is something else.
const MAX_CHARS: usize = 200;

/// What starts a command, a skill, a shell line or a file mention there.
const COMMAND_STARTS: [char; 4] = ['/', '!', '$', '@'];

/// Control, format, private-use and unassigned characters, and line and
/// paragraph separators: a second line, or text the person would not see.
static UNSEEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\p{C}\p{Zl}\p{Zp}]").expect("the pattern is valid"));

/// The suggestion `answer` makes, if it makes one that may be shown. A bad
/// one is dropped whole, never repaired.
pub(super) fn shown(answer: &str) -> Option<&str> {
    let text = answer.trim();
    let nothing = text.is_empty() || text.trim_matches('.').eq_ignore_ascii_case("none");
    let refused = text.chars().count() > MAX_CHARS
        || text.starts_with(COMMAND_STARTS)
        || text.contains("://")
        || text.contains("www.")
        || UNSEEN.is_match(text);
    (!nothing && !refused).then_some(text)
}

#[cfg(test)]
#[path = "answer_tests.rs"]
mod tests;
