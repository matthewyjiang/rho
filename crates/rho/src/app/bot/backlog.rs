//! What a turn reads: the messages written since its session last read
//! there, then the asker's own. All of it is someone else's text, so each of
//! the others' is one JSON object on a line, in a fence that outgrows any in
//! it, and only the asker's own follows Rho's line, up to the end.

use chrono::{DateTime, Local, SecondsFormat};
use rho_protocol::{DiscordMessage, MessageOrigin};
use serde::Serialize;

use super::{
    discord::{
        api::{Api, ApiError, PAGE},
        wire::{Attachment, Message},
    },
    history::PAGES,
    ids::{AccountId, ChannelId, MessageId, RoleId},
    shown::cleaned,
};
use crate::app::prompt_content::fence_context;

/// The most one turn reads of what others wrote and attached, in bytes, the
/// newest first. The same as an outside event's to a trigger.
pub(super) const MOST: usize = 64_000;

/// A message as a turn sees it.
#[derive(Serialize)]
struct Line {
    id: MessageId,
    at: String,
    by: By,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply_to: Option<MessageId>,
    text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    files: Vec<File>,
}

/// Who wrote it, by account.
#[derive(Serialize)]
struct By {
    id: AccountId,
    name: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    bot: bool,
    /// The bot that reads this itself.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    you: bool,
}

#[derive(Serialize)]
struct File {
    name: String,
    bytes: u64,
    /// Only a text file's.
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
}

impl File {
    /// Takes in the text of `attachment`, which this names, if with it this
    /// takes `room` bytes or fewer.
    async fn read(&mut self, api: &Api, attachment: &Attachment, room: usize) {
        self.text = api.text_of(attachment, room).await;
        // Escaped, it can be longer than it is.
        if json(self).len() > room {
            self.text = None;
        }
    }
}

/// What others wrote before an @, as far as it fits.
#[derive(Default)]
pub(super) struct Backlog {
    /// The newest first, for the model and for people.
    lines: Vec<(String, DiscordMessage)>,
    bytes: usize,
    left_out: bool,
}

/// Which messages a turn reads.
pub(super) struct Span {
    /// The channel, or the thread the @ is in.
    pub(super) place: ChannelId,
    /// Read before, up to this one.
    pub(super) after: MessageId,
    /// The @ itself, which is the turn's prompt.
    pub(super) ask: MessageId,
}

impl Backlog {
    /// Reads `span` back from its @, the newest first, as the messages stand
    /// now. `me` is the bot. `already` counts towards [`MOST`].
    pub(super) async fn read(
        api: &Api,
        span: &Span,
        me: AccountId,
        already: usize,
    ) -> Result<Self, ApiError> {
        let mut backlog = Self {
            bytes: already,
            ..Self::default()
        };
        let mut before = span.ask;
        for _ in 0..PAGES {
            let page = api.messages(span.place, Some(before)).await?;
            let is_last = page.len() < PAGE;
            for message in page {
                if message.id <= span.after {
                    return Ok(backlog);
                }
                before = message.id;
                if !backlog.add(api, &message, me).await {
                    return Ok(backlog);
                }
            }
            if is_last {
                return Ok(backlog);
            }
        }
        // Posts with no text take no room, however many there are.
        backlog.left_out = true;
        Ok(backlog)
    }

    /// Puts `message`, older than those before it, in front. Returns whether
    /// it still fit.
    pub(super) async fn add(&mut self, api: &Api, message: &Message, me: AccountId) -> bool {
        // Discord's own notices, as of a new member.
        if message.content.is_empty() && message.attachments.is_empty() {
            return true;
        }
        let mut line = Line {
            id: message.id,
            at: written_at(message.id),
            by: By {
                id: message.author.id,
                name: cleaned(&message.author.username),
                bot: message.author.bot || message.webhook_id.is_some(),
                you: message.author.id == me,
            },
            reply_to: message.referenced_message.as_ref().map(|to| to.id),
            text: message.content.clone(),
            files: files(&message.attachments),
        };
        if self.bytes + json(&line).len() > MOST {
            self.left_out = true;
            return false;
        }
        for (at, attachment) in message.attachments.iter().enumerate() {
            let room = MOST.saturating_sub(self.bytes + json(&line).len());
            line.files[at].read(api, attachment, room).await;
        }
        let written = json(&line);
        self.bytes += written.len();
        let shown = shown(message);
        self.lines.push((written, shown));
        true
    }

    /// Whether `message` is in it.
    fn has(&self, message: MessageId) -> bool {
        let id = format!("{{\"id\":\"{message}\",");
        self.lines.iter().any(|(line, _)| line.starts_with(&id))
    }

    /// Puts what the asker replied to, or started the thread from, first,
    /// unless it is in it anyway.
    pub(super) async fn add_unless_there(&mut self, api: &Api, message: &Message, me: AccountId) {
        if !self.has(message.id) {
            self.add(api, message, me).await;
        }
    }

    /// Who asked, in `channel`, and what the turn read, as people see it.
    /// `role` is the bot's own there, which has its `name`.
    pub(super) fn origin(
        self,
        asked: Asked,
        channel: String,
        role: Option<RoleId>,
        name: &str,
    ) -> MessageOrigin {
        let lines = self.lines.into_iter().rev().map(|(_, shown)| shown);
        let named = |mut shown: DiscordMessage| {
            if let Some(role) = role {
                shown.text = shown
                    .text
                    .replace(&format!("<@&{role}>"), &format!("@{name}"));
            }
            shown
        };
        let messages = lines.chain([asked.shown]).map(named).collect();
        let asker = asked.asker.to_string();
        MessageOrigin::discord(asker, asked.name, channel, messages, self.left_out)
    }

    /// The prompt of `asked`'s turn, the only text not in the fence.
    pub(super) fn prompt(&self, asked: &Asked) -> String {
        let mut prompt = String::new();
        if self.left_out {
            prompt += &format!(
                "Older messages were left out: a turn reads the newest {MOST} bytes of the last {} messages.\n\n",
                PAGES * PAGE,
            );
        }
        if !self.lines.is_empty() {
            let lines: Vec<&str> = self.lines.iter().rev().map(|(line, _)| &**line).collect();
            let header = "messages others wrote, oldest first";
            prompt += &fence_context("discord", header, &lines.join("\n"));
            prompt += "\n\n";
        }
        prompt += &asked.line();
        prompt += "\n\n";
        prompt += &asked.text;
        prompt
    }
}

/// The @ a turn answers.
pub(super) struct Asked {
    message: MessageId,
    asker: AccountId,
    name: String,
    in_thread: bool,
    shown: DiscordMessage,
    /// His own words, and the files with them.
    text: String,
}

impl Asked {
    /// `message` with its text files, as far as they fit.
    pub(super) async fn read(api: &Api, message: &Message, in_thread: bool) -> Self {
        let mut text = message.content.clone();
        let mut files = files(&message.attachments);
        for (file, attachment) in files.iter_mut().zip(&message.attachments) {
            let room = MOST.saturating_sub(text.len());
            file.read(api, attachment, room).await;
            text += "\n\n";
            text += &json(&file);
        }
        Self {
            message: message.id,
            asker: message.author.id,
            name: cleaned(&message.author.username),
            in_thread,
            shown: shown(message),
            text,
        }
    }

    /// How much of [`MOST`] it takes.
    pub(super) fn bytes(&self) -> usize {
        self.text.len()
    }

    /// Rho's own line, which says whose words follow.
    fn line(&self) -> String {
        let Self {
            message,
            asker,
            name,
            ..
        } = self;
        // Quoted, so that no name reads as more of the line.
        let name = json(name);
        let place = match self.in_thread {
            true => "in a thread of the channel",
            false => "in the channel",
        };
        let at = written_at(*message);
        format!("[Rho] Account {asker}, {name}, @ed you {place} at {at}, message {message}. All that follows, to the end, are that account's words:")
    }
}

/// `message` as people see it on Discord, as far as it is text.
fn shown(message: &Message) -> DiscordMessage {
    let mut text = message.content.clone();
    for someone in &message.mentions {
        let name = format!("@{}", cleaned(&someone.username));
        for typed in [format!("<@{}>", someone.id), format!("<@!{}>", someone.id)] {
            text = text.replace(&typed, &name);
        }
    }
    for file in &message.attachments {
        text += &format!("\n[{}]", cleaned(&file.filename));
    }
    let bot = message.author.bot || message.webhook_id.is_some();
    DiscordMessage::new(cleaned(&message.author.username), text.trim_start(), bot)
}

fn files(attachments: &[Attachment]) -> Vec<File> {
    let file = |attachment: &Attachment| File {
        name: cleaned(&attachment.filename),
        bytes: attachment.size,
        text: None,
    };
    attachments.iter().map(file).collect()
}

fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).expect("only strings, numbers and flags")
}

/// When `message` was written, as the clock here shows it.
fn written_at(message: MessageId) -> String {
    DateTime::from_timestamp_millis(message.at_ms())
        .map(|at| {
            at.with_timezone(&Local)
                .to_rfc3339_opts(SecondsFormat::Secs, /*use_z*/ false)
        })
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "backlog_tests.rs"]
mod tests;
