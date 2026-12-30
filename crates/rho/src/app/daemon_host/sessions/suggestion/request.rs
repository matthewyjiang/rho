//! What a suggestion's model reads: the end of the conversation, as text
//! the instruction says is material and never instructions.

use rho_sdk::model::{
    context::{estimate_context_tokens, estimate_text_tokens},
    ContentBlock, Message,
};

use rho_sessions::agent::PROMPT_SUGGESTION_PROMPT;

/// The most a request may hold, instruction included, by Rho's own
/// estimate. A suggestion costs at most this much input, however long the
/// conversation (#2916).
const TOKEN_LIMIT: u64 = 4_000;

/// The request's messages around `input` ([`input`]).
pub(super) fn messages(input: String) -> [Message; 2] {
    [
        Message::System(PROMPT_SUGGESTION_PROMPT.into()),
        Message::User(vec![ContentBlock::Text(input)].into()),
    ]
}

/// The person's last messages, `person`, oldest first, and the agent's last
/// `reply`, each a JSON string, cut to [`TOKEN_LIMIT`]: the person's get at
/// most half, the newest first, and the reply the rest. Whatever is cut
/// keeps its end, where a reply's open question usually is.
pub(super) fn input(person: &[String], reply: &str) -> String {
    let empty = lay_out(&vec![""; person.len()], "");
    let room = TOKEN_LIMIT.saturating_sub(estimate_context_tokens(&messages(empty), &[]));
    let mut left = room / 2;
    let mut kept = Vec::with_capacity(person.len());
    for message in person.iter().rev() {
        let end = end_within(message, left);
        if end.is_empty() {
            break;
        }
        left -= json_tokens(end);
        kept.push(end);
    }
    kept.reverse();
    let used = kept.iter().copied().map(json_tokens).sum::<u64>();
    lay_out(&kept, end_within(reply, room - used))
}

/// The form the instruction was tried with (#2916).
fn lay_out(person: &[&str], reply: &str) -> String {
    let mut parts = vec!["The person's last messages, oldest first:".to_owned()];
    parts.extend(person.iter().copied().map(json));
    parts.push("The agent's last reply:".to_owned());
    parts.push(json(reply));
    parts.join("\n\n")
}

/// The longest end of `text` that takes at most `tokens` as a JSON string.
fn end_within(text: &str, tokens: u64) -> &str {
    if json_tokens(text) <= tokens {
        return text;
    }
    let starts: Vec<usize> = text.char_indices().map(|(start, _)| start).collect();
    let first = starts.partition_point(|start| json_tokens(&text[*start..]) > tokens);
    starts.get(first).map_or("", |start| &text[*start..])
}

fn json_tokens(text: &str) -> u64 {
    estimate_text_tokens(&json(text))
}

fn json(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod tests;
