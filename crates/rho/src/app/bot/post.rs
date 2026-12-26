//! What the bot posts: a message that fits, and @s only whom it names.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{json, Value};

use super::{
    ids::{AccountId, ChannelId, MessageId},
    owed::Sentence,
};

/// The longest message Discord takes, in characters.
//
// Counted in UTF-16 units here, which are never fewer.
pub(crate) const LONGEST: usize = 2_000;

/// The file that holds a longer one whole.
pub(super) const FILE: &str = "answer.md";

/// Where a message goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place {
    /// The channel, or a thread of it.
    pub(super) channel: ChannelId,
    /// The @ it answers.
    pub(super) reply_to: Option<MessageId>,
}

/// A message to post.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Post {
    pub(super) text: String,
    /// The whole of it, when `text` is only its beginning.
    pub(super) whole: Option<String>,
    /// The accounts it @s, and no others whatever `text` says.
    pub(super) mention: Vec<AccountId>,
    /// Posts it once, however often it is sent within minutes.
    pub(super) nonce: String,
}

impl Post {
    /// A single part addressed to all the named accounts.
    pub(super) fn new(text: &str, mention: Vec<AccountId>, nonce: String) -> Self {
        let prefix: String = mention.iter().copied().map(name).collect();
        let named = prefix.clone() + &literal(text);
        if units(&named) <= LONGEST {
            return Self {
                text: named,
                whole: None,
                mention,
                nonce,
            };
        }
        let beginning = beginning(text, LONGEST - prefix.len());
        Self {
            text: prefix + &literal(&beginning),
            whole: Some(text.to_owned()),
            mention,
            nonce,
        }
    }

    pub(super) fn inline<'a>(
        opening: &str,
        parts: impl Iterator<Item = (AccountId, &'a str)>,
        nonce: String,
    ) -> Result<Self, String> {
        let mut text = literal(opening);
        let mut mention = Vec::new();
        for (id, part) in parts {
            if part.is_empty() {
                return Err("Give every mentioned account its own nonempty text.".to_owned());
            }
            mention.push(id);
            if !text.is_empty() {
                text.push('\n');
            }
            text += &name(id);
            text += &literal(part);
        }
        let length = units(&text);
        if length > LONGEST {
            return Err(format!("Inline mentions must fit in {LONGEST} UTF-16 units; got {length}. Split the message."));
        }
        Ok(Self {
            text,
            whole: None,
            mention,
            nonce,
        })
    }

    /// One of Rho's own sentences, the only way to post one.
    pub(super) fn sentence(what: Sentence, nonce: String) -> Self {
        Self {
            text: what.to_string(),
            whole: None,
            mention: Vec::new(),
            nonce,
        }
    }

    /// Discord's form of it.
    pub(super) fn body(&self, place: Place) -> Value {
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

pub(super) fn name(account: AccountId) -> String {
    format!("<@{account}> ")
}

// Discord allows an account throughout the message, including in quoted text.
fn literal(text: &str) -> String {
    static RAW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<@([!&]?[0-9]+)>").unwrap());
    RAW.replace_all(text, "<＠$1>").into_owned()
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
