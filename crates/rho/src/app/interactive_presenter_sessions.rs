//! Cards for `sessions` calls. A call searches saved history (`history`:
//! `search`, `recall`, and a `read` with an `anchor`) or acts on sessions
//! the daemon has (`control`: every other action). Each half projects its
//! calls' arguments and JSON results into cards; renderers only see cards.
//!
//! Every card reads `<verb>  <target>`, with the verb progressive while the
//! call runs and past once it ended: `waiting on 1a2b3c4d`, then `waited
//! Fix fold jump · completed`.

use rho_protocol::display::{ToolBody, ToolCard, ToolCardStatus, ToolFamily, ToolHeader};
use serde_json::Value;

use super::{
    agent_format::child_card,
    format::{push_error_output, split_body_lines, string_arg, truncate},
};
use crate::{
    app::mesh::addressed,
    tools::sessions::{result, Route},
};

#[path = "interactive_presenter_sessions/control.rs"]
mod control;
#[path = "interactive_presenter_sessions/history.rs"]
mod history;

/// What a sessions call's title names after its action, where its card's
/// header detail does not say it (see [`control::title_target`]). A title
/// is set once, so it names the action rather than the header's verb, whose
/// tense would outlive the call.
pub(crate) fn title_target(arguments: &Value) -> Option<String> {
    match Route::of(arguments)? {
        Route::Control(action) => control::title_target(action, arguments),
        Route::History(_) => None,
    }
}

/// A header verb in both tenses.
#[derive(Clone, Copy)]
struct Verb {
    running: &'static str,
    done: &'static str,
}

impl Verb {
    const fn new(running: &'static str, done: &'static str) -> Self {
        Self { running, done }
    }

    /// The header naming `target`, in the tense of a card with `status`.
    fn header(self, status: ToolCardStatus, target: impl Into<String>) -> ToolHeader {
        ToolHeader::status_first(self.tense(status), target)
    }

    /// The verb in the tense of a card with `status`: an interrupted call
    /// never ended, so it keeps the running verb.
    fn tense(self, status: ToolCardStatus) -> &'static str {
        match status {
            ToolCardStatus::Ok | ToolCardStatus::Error => self.done,
            ToolCardStatus::Running | ToolCardStatus::Interrupted | ToolCardStatus::Unknown => {
                self.running
            }
            // A status a newer protocol adds.
            _ => self.running,
        }
    }
}

/// The card of a call with `arguments` before it finished, from its
/// arguments alone.
pub(super) fn preview_card(arguments: &Value, status: ToolCardStatus) -> ToolCard {
    let card = |header| ToolCard::new(status, ToolFamily::Default, header);
    match Route::of(arguments) {
        Some(Route::History(action)) => card(history::preview_header(action, arguments, status)),
        Some(Route::Control(action)) => control::preview_card(action, arguments, status),
        None => card(ToolHeader::call(crate::session::search::TOOL_NAME, None)),
    }
}

/// The card of a finished call. A failure shows its error; a result the
/// card cannot read shows as it came, under the call's header.
pub(super) fn finished_card(arguments: &Value, content: &str, ok: bool) -> ToolCard {
    let status = ToolCardStatus::from_finished(ok);
    if !ok {
        let mut card = preview_card(arguments, status);
        push_error_output(&mut card, content);
        return card;
    }
    let card = match Route::of(arguments) {
        Some(Route::History(action)) => history::finished_card(action, arguments, content),
        Some(Route::Control(action)) => control::finished_card(action, arguments, content),
        None => None,
    };
    card.unwrap_or_else(|| {
        let mut card = preview_card(arguments, status);
        card.body = ToolBody::Lines(split_body_lines(content));
        card
    })
}

/// A body of `lines`, or none to expand when there are none.
fn body(lines: Vec<String>) -> ToolBody {
    if lines.is_empty() {
        ToolBody::None
    } else {
        ToolBody::Lines(lines)
    }
}

/// The short form of a session id or handle, as `rho sessions` shows it,
/// after its machine's name for another machine's session: `laptop:1a2b3c4d`.
fn short_id(id: &str) -> String {
    let short = |id: &str| id.chars().take(8).collect::<String>();
    match addressed::split_qualified(id) {
        Some((machine, id)) => addressed::qualified(machine, &short(id)),
        None => short(id),
    }
}

/// `text`, a message a call sends, as its card quotes it: its first line
/// with text as plain text, shortened to fit a header or fact (its
/// [`crate::title::placeholder`]), and whether that shows any of `text`
/// otherwise than as sent, left out or its Markdown dropped, so the card
/// has the whole message to expand.
fn quoted_first_line(text: &str) -> (String, bool) {
    let shown = crate::title::placeholder(text).unwrap_or_default();
    let whole = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let changed = shown != whole;
    (format!("\"{shown}\""), changed)
}

/// `count` and `noun`, plural unless `count` is 1.
fn counted(count: usize, noun: &str) -> String {
    format!("{count} {}", plural(count, noun))
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        noun.to_owned()
    } else {
        format!("{noun}s")
    }
}

/// The `session` argument, shortened, for a card whose result has not
/// named the session yet.
fn session_arg(arguments: &Value) -> String {
    string_arg(arguments, "session").map_or_else(|| "session".to_owned(), |id| short_id(&id))
}

#[cfg(test)]
#[path = "interactive_presenter_sessions_tests.rs"]
mod tests;
