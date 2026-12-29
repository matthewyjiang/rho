//! What the bot posts: a message that fits, and @s only whom it names.

use serde_json::{json, Value};

use super::super::{
    ids::{AccountId, ChannelId, MessageId},
    owed::Sentence,
};

/// The longest message Discord takes, in characters.
//
// Counted in UTF-16 units here, which are never fewer.
pub(crate) const LONGEST: usize = 2_000;

/// The file that holds a longer one whole.
pub(in crate::app::bot) const FILE: &str = "answer.md";

/// Where a message goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::bot) struct Place {
    /// The channel, or a thread of it.
    pub(in crate::app::bot) channel: ChannelId,
    /// The @ it answers.
    pub(in crate::app::bot) reply_to: Option<MessageId>,
}

/// A message to post.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::bot) struct Post {
    pub(in crate::app::bot) text: String,
    /// The whole of it, when `text` is only its beginning.
    pub(in crate::app::bot) whole: Option<String>,
    /// The accounts it @s, and no others whatever `text` says.
    pub(in crate::app::bot) mention: Vec<AccountId>,
    /// Posts it once, however often it is sent within minutes.
    pub(in crate::app::bot) nonce: String,
}

impl Post {
    /// `text` for the accounts `mention`, which are named in front unless
    /// `text` has them.
    pub(in crate::app::bot) fn new(text: &str, mention: Vec<AccountId>, nonce: String) -> Self {
        let named = with_names(text, &mention);
        if units(&named) <= LONGEST {
            return Self {
                text: named,
                whole: None,
                mention,
                nonce,
            };
        }
        let names: usize = mention.iter().map(|account| name(*account).len()).sum();
        let beginning = beginning(text, LONGEST - names);
        Self {
            text: with_names(&beginning, &mention),
            whole: Some(text.to_owned()),
            mention,
            nonce,
        }
    }

    /// One of Rho's own sentences, the only way to post one.
    pub(in crate::app::bot) fn sentence(what: Sentence, nonce: String) -> Self {
        Self {
            text: what.to_string(),
            whole: None,
            mention: Vec::new(),
            nonce,
        }
    }

    /// Discord's form of it.
    pub(in crate::app::bot) fn body(&self, place: Place) -> Value {
        let mut body = json!({
            "content": self.text,
            "allowed_mentions": {
                "parse": [], "users": self.mention, "replied_user": false,
            },
            "nonce": self.nonce,
            "enforce_nonce": true,
        });
        if let Some(message) = place.reply_to {
            body["message_reference"] = json!({
                "message_id": message, "fail_if_not_exists": false,
            });
        }
        if self.whole.is_some() {
            body["attachments"] = json!([{ "id": 0, "filename": FILE }]);
        }
        body
    }
}

pub(in crate::app::bot) fn name(account: AccountId) -> String {
    format!("<@{account}> ")
}

pub(in crate::app::bot) fn place_names(text: &str, names: Vec<(&str, AccountId)>) -> String {
    let mut out = String::new();
    crate::tools::message_channel::inline_parts(text, names, |literal, recipient| {
        out.push_str(literal);
        if let Some(id) = recipient {
            out += &format!("<@{id}>");
        }
    });
    out
}

fn with_names(text: &str, mention: &[AccountId]) -> String {
    let missing = mention
        .iter()
        .filter(|account| !text.contains(&format!("<@{account}>")));
    missing.map(|account| name(*account)).collect::<String>() + text
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The first `most` units of `text` or fewer, to the end of a line where one
/// is near, with its code block closed.
fn beginning(text: &str, most: usize) -> String {
    const MORE: &str = "\n…";
    const CLOSED: &str = "\n```";
    let room = most - units(MORE) - units(CLOSED);
    let mut used = 0;
    let end = text
        .char_indices()
        .find(|(_, character)| {
            used += character.len_utf16();
            used > room
        })
        .map_or(text.len(), |(at, _)| at);
    let mut cut = &text[..end];
    if let Some(line) = cut.rfind('\n').filter(|line| *line > end / 2) {
        cut = &cut[..line];
    }
    let fences = cut
        .lines()
        .filter(|line| line.trim_start().starts_with("```"));
    let closed = match fences.count() % 2 {
        1 => CLOSED,
        _ => "",
    };
    format!("{cut}{closed}{MORE}")
}

#[cfg(test)]
#[path = "post_tests.rs"]
mod tests;
