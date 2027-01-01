//! A talk with the machine's bot, in its private chat or as it goes on in a
//! channel. The person sees what they and the others wrote, what the bot
//! sent with `message_channel`, and its surfaces; its work shows only with the
//! details.

pub(super) mod render;

use rho_gateways::discord::post::inline_parts;
use std::{collections::HashMap, path::Path};

use rho_protocol::{
    display::{
        NotificationCard, NotificationDelivery, NotificationPreview, NotificationSubject,
        NotificationTone, NotificationVisibility,
    },
    AnswerStop, MessageId, MessageOrigin, PastEnd, SessionEvent, SessionId, ToolCallId,
    ToolCallUpdate, ToolContent, ToolStatus, TurnOutcome,
};
use serde_json::Value;

use super::{
    daemon_events::DaemonView, sent_message::OLDER_LEFT_OUT, App, Entry, RuntimeModelView,
};
use rho_bot::{saved_talk, SavedTalk};
use rho_sessions::{
    session::discord_writer,
    tools::message_channel::{REACT, TOOL_NAME},
};

/// Something said in a talk by another than the person here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Said {
    pub(super) name: String,
    pub(super) text: String,
    pub(super) by: Speaker,
    pub(super) post: Option<Box<Post>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Speaker {
    /// The bot sent it, in Markdown.
    Bot,
    /// The model wrote it in a turn that owed an answer and gave none.
    Unsent,
    /// The bot put this emoji on the message above it.
    Reaction,
    /// Someone on Discord, whose text is shown as it is.
    Other,
    Quote,
}

impl Said {
    /// It without its text, if what is left says that it wasn't sent.
    pub(super) fn note_only(&self) -> Option<Self> {
        (self.by == Speaker::Unsent).then(|| Self {
            text: String::new(),
            ..self.clone()
        })
    }
}

#[cfg(test)]
pub(super) fn chat_with(bot: &str) -> SavedTalk {
    SavedTalk {
        bot: bot.to_owned(),
        channel: None,
    }
}

/// What stands above the talk: the bot, and the channel it is in.
pub(super) fn title(talk: &SavedTalk) -> String {
    match &talk.channel {
        Some(channel) => format!("{} / #{channel}", talk.bot),
        None => talk.bot.clone(),
    }
}

/// What the empty input line says. Only the bot reads what is typed
/// there, also in a channel's talk.
fn input_hint(talk: &SavedTalk) -> String {
    format!("Message {}", talk.bot)
}

/// Where the others read what the bot answers, in a channel's talk.
fn answers_in(talk: &SavedTalk) -> Option<String> {
    let channel = talk.channel.as_ref()?;
    Some(format!("Answers in #{channel}"))
}
struct Pending {
    said: Said,
    linked: bool,
}

pub(super) fn from_person(origin: Option<&MessageOrigin>) -> bool {
    origin.is_none()
}

/// Reads a talk's events for what its person sees of them.
pub(super) struct BotTalk {
    shown: SavedTalk,
    /// The `message_channel` and `react` calls under way, with what each says.
    calls: HashMap<ToolCallId, Pending>,
    /// Whether the person here wrote in the turn under way or acted on a
    /// surface that it heard of, and the bot was not reminded of it since: it
    /// then sends nothing because nothing is needed.
    joined: bool,
    /// Whether the turn under way sent a message or a reaction here, or showed
    /// a surface.
    sent: bool,
    /// Whether it posted from the private chat in a channel, which is no
    /// answer.
    posted: bool,
    /// The last message the model wrote in the turn under way.
    wrote: Option<(MessageId, String)>,
}

impl BotTalk {
    /// The talk that `session` is, which works in `workspace`.
    pub(super) fn of(session: &SessionId, workspace: &Path) -> Option<Self> {
        saved_talk(session.as_str(), workspace).map(Self::with)
    }

    fn with(shown: SavedTalk) -> Self {
        Self {
            shown,
            calls: HashMap::new(),
            joined: false,
            sent: false,
            posted: false,
            wrote: None,
        }
    }

    pub(super) fn shown(&self) -> &SavedTalk {
        &self.shown
    }

    /// The same talk, from its start.
    pub(super) fn again(&self) -> Self {
        Self::with(self.shown.clone())
    }

    /// Reads whose `event` is: `origin` is who wrote a message the person here
    /// did not, and `about` what a card is about.
    pub(super) fn heard(
        &mut self,
        event: &SessionEvent,
        origin: Option<&MessageOrigin>,
        about: Option<&NotificationSubject>,
        prompt: Option<&rho_protocol::PromptAbout>,
    ) {
        match (event, about) {
            (SessionEvent::UserMessage { .. }, _) => {
                self.joined |= from_person(origin) && !prompt.is_some_and(about::is_reaction);
            }
            (SessionEvent::Card { .. }, Some(NotificationSubject::Answer)) => self.joined = true,
            (SessionEvent::Card { .. }, Some(NotificationSubject::Reminder)) => self.joined = false,
            _ => {}
        }
    }

    /// What `update` shows, if it is of a call that sends a message or a
    /// reaction: nothing until it is sent. One that failed is a call like any other.
    pub(super) fn call(&mut self, update: &ToolCallUpdate) -> Option<Vec<DaemonView>> {
        // One that is deleted shows nothing.
        self.sent |= update.content.iter().flatten().any(|item| {
            matches!(item, ToolContent::Surface { messages, .. }
                if messages.last().is_none_or(|last| last.get("deleteSurface").is_none()))
        });
        let by = match update.title.as_deref() {
            Some(TOOL_NAME) => Some(Speaker::Bot),
            Some(REACT) => Some(Speaker::Reaction),
            _ => None,
        };
        if let Some(by) = by {
            let said = self.said(String::new(), by);
            self.calls.entry(update.id.clone()).or_insert(Pending {
                said,
                linked: false,
            });
        }
        let pending = self.calls.get_mut(&update.id)?;
        let input = |field| update.raw_input.as_ref()?.get(field);
        pending.linked |= input("destination").is_some();
        let text = input("text").or_else(|| input("emoji"));
        if let Some(text) = text.and_then(Value::as_str) {
            let mention = input("mention").and_then(Value::as_array);
            let names = mention.into_iter().flatten().filter_map(Value::as_str);
            let names = names.map(|name| name.trim().trim_start_matches('@'));
            let listed = names.clone().map(|name| (name, name)).collect();
            let mut inline = Vec::new();
            inline_parts(text, listed, |_, name| inline.extend(name));
            let names =
                names.filter(|name| !inline.iter().any(|seen| seen.eq_ignore_ascii_case(name)));
            let names = names.map(|name| format!("@{name} "));
            pending.said.text = names.chain([text.to_owned()]).collect();
        }
        match update.status {
            Some(ToolStatus::Completed) => {
                let Pending { mut said, linked } = self.calls.remove(&update.id)?;
                if linked {
                    // Both live events and saved calls carry the receipt in
                    // the result. Never manufacture a link from the proposal.
                    let to = match update.content.as_deref() {
                        Some([ToolContent::Text { text }]) => format!(": {text}"),
                        _ => String::new(),
                    };
                    said.text = format!("Posted to Discord{to}\n{}", said.text);
                }
                if said.by == Speaker::Bot && !linked && self.shown.channel.is_none() {
                    said.post = Some(Box::new(Post::new(update.id.clone())));
                }
                self.posted |= linked;
                self.sent |= !linked;
                Some(vec![DaemonView::Said(said)])
            }
            Some(ToolStatus::Failed | ToolStatus::Cancelled) => {
                self.calls.remove(&update.id);
                None
            }
            _ => Some(Vec::new()),
        }
    }

    /// What says so if `event` ends a turn that answered and sent nothing here:
    /// in the chat with the model's last text, which in a channel only the
    /// details show, as they do in the chat of a turn the person had no part
    /// in, of which nothing is said. A post in a channel says enough of a turn
    /// without text.
    pub(super) fn unsent(&mut self, event: &SessionEvent) -> Option<DaemonView> {
        let mut whole = None;
        let answered = match event {
            SessionEvent::AgentMessageChunk { message, text } => {
                match &mut self.wrote {
                    Some((last, wrote)) if last == message => wrote.push_str(text),
                    wrote => *wrote = Some((message.clone(), text.clone())),
                }
                return None;
            }
            SessionEvent::PastTurnEnd { end, .. } => matches!(
                end,
                PastEnd::Answered | PastEnd::Refused | PastEnd::TokenLimit
            ),
            SessionEvent::TurnEnded { outcome, .. } => match outcome {
                TurnOutcome::Answered { text, stop } => {
                    // Not every provider sends its reply in chunks.
                    if !text.is_empty() {
                        whole = Some(text.clone());
                    }
                    *stop != AnswerStop::Command
                }
                _ => false,
            },
            _ => return None,
        };
        let turn = std::mem::replace(self, self.again());
        let is_chat = turn.shown.channel.is_none();
        let wrote = whole.or(turn.wrote.map(|(_, text)| text));
        let wrote = wrote.filter(|_| is_chat).unwrap_or_default();
        let owed = turn.joined || !is_chat;
        let silent = answered && owed && !turn.sent && !(turn.posted && wrote.is_empty());
        silent.then(|| DaemonView::Said(self.said(wrote, Speaker::Unsent)))
    }

    fn said(&self, text: String, by: Speaker) -> Said {
        let name = self.shown.bot.clone();
        Said {
            name,
            text,
            by,
            post: None,
        }
    }
}

/// What people wrote in the channel, if `origin` is a prompt from there.
pub(super) fn from_discord(origin: Option<&MessageOrigin>) -> Option<Vec<DaemonView>> {
    let Some(MessageOrigin::Discord {
        messages,
        older_left_out,
        ..
    }) = origin
    else {
        return None;
    };
    let left_out = older_left_out.then(|| DaemonView::Notice(OLDER_LEFT_OUT.to_owned()));
    let said = messages.iter().map(|message| {
        DaemonView::Said(Said {
            name: discord_writer(message),
            text: message.text.clone(),
            by: Speaker::Other,
            post: None,
        })
    });
    Some(left_out.into_iter().chain(said).collect())
}

/// The card of what Rho told the bot's model without one: work, where a notice
/// of its own would stand among the messages.
pub(super) fn told(title: String, plain: String) -> NotificationCard {
    NotificationCard {
        title,
        sender: "rho".into(),
        recipient: "bot".into(),
        delivery: NotificationDelivery::Queued,
        tone: NotificationTone::Neutral,
        preview: NotificationPreview::Truncated,
        visibility: NotificationVisibility::Activity,
        reference: None,
        subtitle: None,
        body: plain,
        output: None,
        details: Vec::new(),
    }
}

/// Counts what `views` tell the model as the bot's work. A card `about`
/// something that no model reads is for the person, and stays among the
/// messages.
pub(super) fn count_as_work(views: &mut [DaemonView], about: Option<&NotificationSubject>) {
    if let Some(NotificationSubject::BotApproval { .. } | NotificationSubject::ProjectHooks) = about
    {
        return;
    }
    for view in views {
        if let DaemonView::LineCard(card) | DaemonView::Card(card) = view {
            card.visibility = NotificationVisibility::Activity;
        }
    }
}

/// Which transcript the cache and the live tail are drawing. Details use
/// the regular transcript for both kinds of talk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Transcript {
    #[default]
    Standard,
    Channel,
    Chat(Spacing),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spacing {
    Compact,
    Padded,
}

impl Transcript {
    pub(super) fn only_messages(self) -> bool {
        self != Self::Standard
    }
}

impl RuntimeModelView {
    /// Whether zen mode hides work here: a bot's talk has details instead.
    pub(super) fn is_zen(&self) -> bool {
        self.zen_mode && self.bot.is_none()
    }

    /// Whether the transcript is a bot's talk without the details.
    pub(super) fn shows_only_messages(&self) -> bool {
        self.transcript().only_messages()
    }

    pub(super) fn transcript(&self) -> Transcript {
        match &self.bot {
            Some(talk) if !self.bot_details => match talk.channel {
                Some(_) => Transcript::Channel,
                None => Transcript::Chat(match self.icon_screen {
                    super::IconScreen::Scrollback => Spacing::Compact,
                    super::IconScreen::BundledSymbols | super::IconScreen::FontDependent => {
                        Spacing::Padded
                    }
                }),
            },
            _ => Transcript::Standard,
        }
    }

    /// What the empty input line says.
    pub(super) fn input_hint(&self) -> String {
        let talk = self.bot.as_ref();
        talk.map_or_else(|| "Type a message".to_owned(), input_hint)
    }

    /// What stands below the input line of a bot's talk: where its answers
    /// go, and the key that turns the details on and off.
    pub(super) fn bot_talk_hint(&self) -> Option<String> {
        let talk = self.bot.as_ref()?;
        let does = if self.bot_details { "hide" } else { "show" };
        let key = self.keybindings.toggle_tool_output.hint();
        let details = format!("{key} {does} details");
        Some(match answers_in(talk) {
            Some(place) => format!("{place} · {details}"),
            None => details,
        })
    }
}

impl App {
    /// The dots replace the ordinary turn status, not a request, a queue
    /// position, or news about a retry or handoff.
    pub(super) fn bot_typing(&self) -> bool {
        use super::ActivityPhase::*;
        matches!(self.info.runtime.transcript(), Transcript::Chat(_))
            && self.turn.is_busy()
            && !self.turn.is_queued()
            && !self.input_ui.request_or_composer().is_request()
            && match self.turn.activity_phase() {
                Starting | WaitingForProvider | Thinking | Responding | PreparingTool
                | RunningTool => true,
                RetryingProvider | LoadingToolSources | Compacting | HandingOff
                | WaitingForApproval | WaitingForInput | Queued => false,
            }
    }

    /// The session shown is this talk with the bot, or none.
    pub(super) fn show_bot_talk(&mut self, talk: Option<SavedTalk>) {
        if self.info.runtime.bot != talk {
            self.info.runtime.bot = talk;
            self.history.set_session_header_cache(None);
        }
    }

    /// The last message a person wrote, not necessarily the one that began the turn.
    pub(super) fn insert_reaction(&mut self, said: Said) {
        self.finish_streams();
        let entries = self.history.entries();
        let len = entries.len();
        let channel = self
            .info
            .runtime
            .bot
            .as_ref()
            .is_some_and(|talk| talk.channel.is_some());
        let asked = entries.iter().rposition(|entry| match entry {
            Entry::User(_) => !channel,
            Entry::Said(said) => channel && said.by == Speaker::Other,
            _ => false,
        });
        let at = asked.map_or(len, |index| index + 1);
        self.row_inserted(at);
        self.history.change_entries(|entries| {
            entries.insert(at, Entry::Said(said));
            Some(at)
        });
        // Compact chat drops the spacer above the reaction. Only its cached
        // layout changed: the message itself may already be in scrollback.
        if let (Some(index), Transcript::Chat(Spacing::Compact)) =
            (asked, self.info.runtime.transcript())
        {
            self.history.lines_mut().invalidate_from(index);
        }
        // It no longer stands between the text before the call and after it.
        self.turn.close_rows(len + 1);
    }

    /// Turns the details of a bot's talk on or off. `false` in any other
    /// session.
    pub(super) fn toggle_bot_details(&mut self) -> bool {
        let Some(talk) = &self.info.runtime.bot else {
            return false;
        };
        let private = talk.channel.is_none();
        let selected = self.pending_selection();
        self.info.runtime.bot_details = !self.info.runtime.bot_details;
        if private {
            self.restore_pending_selection(selected);
            self.pending_input_changed();
        }
        true
    }
}

mod about;
pub(super) use about::{relate, Post};

#[cfg(test)]
#[path = "bot_talk_tests.rs"]
mod tests;
