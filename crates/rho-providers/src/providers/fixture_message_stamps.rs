//! Fixture providers read past the stamp lines Rho puts on user messages, as
//! a real model would: the time ([`rho_sdk::model::MessageTime`]), then,
//! on a message another session sent, the line naming that session
//! (`[from session <id> (<title>)]`, written by rho's `origin_stamp`).
//! Their scenarios match the words the sender typed.

use rho_sdk::model::{ContentBlock, Message, MessageTime};

/// How the line naming the session that sent a message starts.
const SENDER_STAMP: &str = "[from session ";

/// `messages` with each user message's leading stamp lines removed.
pub(crate) fn without_stamps(messages: &[Message]) -> Vec<Message> {
    messages
        .iter()
        .cloned()
        .map(|mut message| {
            if let Message::User(content) = &mut message {
                let mut blocks = content.to_vec();
                if let Some(text) = blocks.iter_mut().find_map(|block| match block {
                    ContentBlock::Text(text) => Some(text),
                    ContentBlock::Image(_) | ContentBlock::ToolCall(_) => None,
                }) {
                    if let Some(rest) = MessageTime::strip_rendered_prefix(text) {
                        *text = without_sender(rest).to_owned();
                        *content = blocks.into();
                    }
                }
            }
            message
        })
        .collect()
}

/// `text` past its first line when that line names the sending session.
fn without_sender(text: &str) -> &str {
    match text.split_once('\n') {
        Some((line, rest)) if line.starts_with(SENDER_STAMP) && line.ends_with(']') => rest,
        _ => text,
    }
}
