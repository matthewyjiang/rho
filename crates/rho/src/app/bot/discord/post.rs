//! What the bot posts: a message that fits, and @s only whom it names.

use serde_json::{json, Value};

use super::super::ids::{AccountId, ChannelId, MessageId};

/// The longest message Discord takes, in characters.
//
// Counted in UTF-16 units here, which are never fewer.
pub(crate) const LONGEST: usize = 2_000;

/// The file that holds a longer one whole.
pub(super) const FILE: &str = "answer.md";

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
    pub(super) nonce: String,
}

pub(in crate::app::bot) fn id(value: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .ok()
        .filter(|id| *id != 0 && id.to_string() == value)
        .ok_or_else(|| {
            "Ask for the exact numeric channel and member IDs, not names or links.".to_owned()
        })
}

fn nonce() -> String {
    format!("{:024x}", rand::random::<u128>() >> 32)
}

impl Post {
    /// A one-shot send must fit exactly as approved, without a file.
    pub(in crate::app::bot) fn once(text: &str, mentions: &[String]) -> Result<Self, String> {
        if text.trim().is_empty() || text.contains("<@") {
            return Err(
                "Supply message text and put Discord mentions only in the separate member list."
                    .to_owned(),
            );
        }
        // Discord accepts up to 100 users in allowed_mentions.
        if mentions.len() > 100 {
            return Err(format!(
                "Discord allows 100 mentions; got {}.",
                mentions.len()
            ));
        }
        let mut accounts = Vec::new();
        for member in mentions {
            let account = AccountId(id(member)?);
            if accounts.contains(&account) {
                return Err("Name each member ID just once.".to_owned());
            }
            accounts.push(account);
        }
        let units = units(text) + name_units(&accounts);
        if units > LONGEST {
            return Err(format!(
                "Discord allows {LONGEST} UTF-16 units including mentions; got {units}."
            ));
        }
        Ok(Self {
            text: with_names(text, &accounts),
            mention: accounts,
            whole: None,
            nonce: nonce(),
        })
    }

    pub(in crate::app::bot) fn reply(
        text: &str,
        placements: Vec<(&str, AccountId)>,
    ) -> Result<Self, String> {
        let mut mention: Vec<_> = placements.iter().map(|&(_, id)| id).collect();
        mention.sort_unstable();
        mention.dedup();
        let names = name_units(&mention);
        if names > LONGEST / 2 {
            return Err("Those are too many accounts for one message.".to_owned());
        }
        let addressed = place_names(text, placements);
        let named = with_names(&addressed, &mention);
        if units(&named) <= LONGEST {
            return Ok(Self {
                text: named,
                whole: None,
                mention,
                nonce: nonce(),
            });
        }
        let beginning = beginning(&addressed, LONGEST - names);
        Ok(Self {
            text: with_names(&beginning, &mention),
            whole: Some(text.to_owned()),
            mention,
            nonce: nonce(),
        })
    }

    /// Short, fixed text without recipients or attachments.
    pub(in crate::app::bot) fn plain(text: String, nonce: String) -> Self {
        Self {
            text,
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

fn name(account: AccountId) -> String {
    format!("<@{account}> ")
}

/// Emit literal text and each whole @name. Consume the longest match first.
pub(crate) fn inline_parts<T: Copy>(
    mut text: &str,
    mut names: Vec<(&str, T)>,
    mut emit: impl FnMut(&str, Option<T>),
) {
    names.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
    let word = |c: char| c.is_alphanumeric() || c == '_';
    while let Some((before, after)) = text.split_once('@') {
        let boundary = !before.ends_with(word) && !before.ends_with('<');
        let matched = names.iter().find_map(|&(name, recipient)| {
            let (candidate, rest) = after.split_at_checked(name.len())?;
            let tail = rest.strip_prefix(['.', '-']).unwrap_or(rest);
            (boundary && candidate.eq_ignore_ascii_case(name) && !tail.starts_with(word))
                .then_some((recipient, rest))
        });
        if let Some((recipient, rest)) = matched {
            emit(before, Some(recipient));
            text = rest;
        } else {
            emit(&text[..=before.len()], None);
            text = after;
        }
    }
    emit(text, None);
}

fn place_names(text: &str, names: Vec<(&str, AccountId)>) -> String {
    let mut out = String::new();
    inline_parts(text, names, |literal, recipient| {
        out.push_str(literal);
        if let Some(id) = recipient {
            out += &format!("<@{id}>");
        }
    });
    out
}

fn name_units(accounts: &[AccountId]) -> usize {
    accounts.iter().map(|account| name(*account).len()).sum()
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
