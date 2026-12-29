//! What a channel's turns leave in the record, so that it holds over a
//! restart: which session answers and how far it read, whose answer is
//! owed, what Rho itself has yet to say, and how many turns bots started.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{
    ids::{AccountId, ChannelId, MessageId},
    modes::Modes,
    news::Unread,
    record::{Ask, Channel, Discord, Level},
};
use rho_other_agents::permission::PermissionMode;

/// The most turns in a row that bots start with no person writing between.
//
// The try: two bots that are asked to talk to each other stop by themselves
// after two to four.
const BOT_TURNS: u32 = 5;

/// The session that answers in a channel.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Talk {
    pub(super) session: String,
    /// How far it read the channel and each thread it was @ed in.
    pub(super) read: BTreeMap<ChannelId, MessageId>,
    /// What the Rho chat was not told of yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) unread: Option<Unread>,
    /// The owner wrote in the Rho chat since he last asked here.
    #[serde(default)]
    pub(super) chat_moved: bool,
}

impl Talk {
    /// It read `place` up to `message`.
    pub(super) fn has_read(&mut self, place: ChannelId, message: MessageId) {
        let read = self.read.entry(place).or_insert(message);
        *read = message.max(*read);
    }
}

/// The @ a turn answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Answering {
    #[serde(default, skip_serializing, rename = "wanted")]
    pub(super) legacy: Vec<serde_json::Value>,
    pub(super) ask: Ask,
    pub(super) session: String,
    /// Whether its asker, a person with a level still, has no answer yet.
    pub(super) owed: bool,
    /// If it tells how work for the @ ended, which was answered before: what
    /// Rho says of that when it doesn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tells: Option<Sentence>,
    /// As [`Say::after`], of that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) after: Option<MessageId>,
}

/// Something Rho itself says, once, below the @ it is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Say {
    pub(super) ask: Ask,
    pub(super) what: Sentence,
    /// The newest message there before the turn whose words this stands in
    /// for. What the bot posted below the @ after it are those words, so this
    /// needn't be said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) after: Option<MessageId>,
    /// Whether it is said though the bot posted below the @ before: that was
    /// only that it had asked the lead.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) of_lead: bool,
}

impl Say {
    pub(super) fn new(ask: Ask, what: Sentence) -> Self {
        Self {
            ask,
            what,
            after: None,
            of_lead: false,
        }
    }

    /// Stands in for a turn that was to tell how what `ask` wanted ended.
    pub(super) fn instead_of_telling(ask: Ask, what: Sentence, after: Option<MessageId>) -> Self {
        // Of work, Rho says that it is over or stopped.
        let of_lead = what == Sentence::NotAnswered;
        Self {
            ask,
            what,
            after,
            of_lead,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Sentence {
    NoAnswer,
    NotAnswered,
    BotTurns,
    Queued,
    Withdrawn,
    Unknown,
    Delivered,
    Started,
    Approved,
    NotApproved,
    NotStarted,
    TakenOver,
    WorkOver,
    WorkStopped,
    Expired,
}

impl Sentence {
    const ALL: [Self; 15] = [
        Self::NoAnswer,
        Self::NotAnswered,
        Self::BotTurns,
        Self::Queued,
        Self::Withdrawn,
        Self::Unknown,
        Self::Delivered,
        Self::Started,
        Self::Approved,
        Self::NotApproved,
        Self::NotStarted,
        Self::TakenOver,
        Self::WorkOver,
        Self::WorkStopped,
        Self::Expired,
    ];

    /// Whether `text`, which the bot's account posted, is one of these, word
    /// for word. A session that sent the same words is taken for Rho.
    pub(super) fn is_one(text: &str) -> bool {
        Self::ALL
            .iter()
            .any(|sentence| sentence.to_string() == text)
    }

    /// Whether it stands in for an answer, so that one below the @ will do.
    pub(super) fn is_for_an_answer(self) -> bool {
        matches!(self, Self::NoAnswer | Self::NotAnswered | Self::BotTurns)
    }
}

impl std::fmt::Display for Sentence {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoAnswer => write!(formatter, "No answer."),
            Self::NotAnswered => write!(formatter, "Couldn't answer."),
            Self::BotTurns => write!(
                formatter,
                "{BOT_TURNS} turns without a person. @ me to go on."
            ),
            Self::Expired => write!(formatter, "Request expired."),
            Self::Queued => write!(formatter, "Message queued."),
            Self::Withdrawn => write!(formatter, "Request withdrawn."),
            Self::Unknown => write!(formatter, "Delivery could not be confirmed."),
            Self::Delivered => write!(formatter, "Message delivered."),
            Self::Started => write!(formatter, "Work started."),
            Self::Approved => write!(formatter, "Approved. I've started."),
            Self::NotApproved => write!(formatter, "Not approved."),
            Self::NotStarted => write!(formatter, "Couldn't start."),
            Self::TakenOver => write!(formatter, "My owner took over."),
            Self::WorkOver => write!(formatter, "The work is over."),
            Self::WorkStopped => write!(formatter, "The work stopped without an answer."),
        }
    }
}

/// How many turns bots started, and whether the channel was told.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Limits {
    /// The turns bots started since a person wrote.
    bot_turns: u32,
    told_bots: bool,
}

/// How a turn ended for the one it was to answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TurnWas {
    Finished,
    /// It failed or was stopped.
    CutShort,
    /// As [`Self::CutShort`], and the session doesn't have what the turn was
    /// to read, or, as Rho ended first, may not.
    Unread,
}

impl Channel {
    /// Its session answers here no more, and the next @ gets another, which
    /// watches nothing yet.
    pub(super) fn end_talk(&mut self) {
        self.watches.clear();
        self.earlier
            .extend(self.talk.take().map(|talk| talk.session));
    }

    /// `account` is owed no answer any more, nor work.
    pub(super) fn owes_nobody(&mut self, account: AccountId) {
        self.waiting.retain(|ask| ask.asker != account);
        self.answered(|ask| ask.asker == account);
        self.to_say.retain(|say| say.ask.asker != account);
        self.handed.retain(|handed| handed.ask.asker != account);
        self.withdraw_work(account);
    }

    /// The asker of the @ that `is_it` has his answer.
    pub(super) fn answered(&mut self, is_it: impl FnOnce(&Ask) -> bool) {
        if let Some(answering) = &mut self.answering {
            answering.owed &= !is_it(&answering.ask);
        }
    }

    /// The turn under way in `channel`, which this is, ended, or none is
    /// after a restart: its session read up to its @, and what it still owes,
    /// Rho says. Once it answered, the person is asked for the work it wants,
    /// to run in what `modes` decide within the asker's limit, beside them.
    pub(super) fn turn_was(
        &mut self,
        channel: ChannelId,
        was: TurnWas,
        modes: Option<(Modes, PermissionMode)>,
    ) {
        let Some(Answering {
            legacy: _,
            ask,
            session,
            owed,
            tells,
            after,
        }) = self.answering.take()
        else {
            return;
        };
        let pending = self
            .pending
            .iter()
            .any(|item| item.ask.message == ask.message);
        if let Some(what) = tells {
            // It reads nothing of the channel.
            if owed {
                // First, as what else Rho says below the @ would pass for the
                // turn's words.
                self.to_say
                    .insert(0, Say::instead_of_telling(ask, what, after));
            }
            return;
        }
        let (read, what) = match was {
            TurnWas::Finished => (true, Sentence::NoAnswer),
            TurnWas::CutShort => (true, Sentence::NotAnswered),
            // Rho may have ended after the bot said that it asks for the work
            // and before it could save that. Below those words,
            // "Couldn't answer." would be left out.
            TurnWas::Unread if pending => (false, Sentence::NotStarted),
            TurnWas::Unread => (false, Sentence::NotAnswered),
        };
        let talk = self.talk.as_mut().filter(|talk| talk.session == session);
        if let (true, Some(talk)) = (read, talk) {
            talk.has_read(ask.thread.unwrap_or(channel), ask.message);
        }
        self.finish_requests(&ask, !owed && was == TurnWas::Finished, modes);
        if owed || pending && was != TurnWas::Finished {
            self.say(ask, what);
        }
    }

    /// A person wrote in the channel or a thread of it, whoever it is.
    /// Returns whether that changes anything.
    pub(super) fn person_wrote(&mut self) -> bool {
        std::mem::take(&mut self.limits) != Limits::default()
    }
}

impl Discord {
    /// As [`Channel::turn_was`], in `channel` if it is still there.
    pub(super) fn turn_was(&mut self, channel: ChannelId, was: TurnWas, modes: Option<Modes>) {
        let limit = self.channels.get(&channel).and_then(|added| {
            let asker = added.answering.as_ref()?.ask.asker;
            Some(self.limit(added, asker))
        });
        if let Some(added) = self.channels.get_mut(&channel) {
            added.turn_was(channel, was, modes.zip(limit));
        }
    }

    /// Whether `account` is a bot's. One nobody gave a level is not known.
    fn is_bot(&self, channel: &Channel, account: AccountId) -> bool {
        account != self.owner.id
            && channel
                .accounts
                .get(&account)
                .is_some_and(|account| account.bot)
    }

    /// The first @ in `channel` that a turn may answer, with the lower of the
    /// asker's levels when he wrote it and now. It waits on; those before it
    /// that no turn may answer don't.
    pub(super) fn next_ask(&mut self, channel: ChannelId) -> Option<Ask> {
        loop {
            let added = self.channels.get(&channel)?;
            let waiting = added.waiting.iter().enumerate();
            let (at, ask) = waiting.min_by_key(|(_, ask)| ask.message)?;
            let ask = ask.clone();
            let level = ask.level.min(self.level(channel, ask.asker));
            let is_over = self.is_bot(added, ask.asker) && added.limits.bot_turns >= BOT_TURNS;
            if level > Level::None && !is_over {
                return Some(Ask { level, ..ask });
            }
            let added = self.channels.get_mut(&channel)?;
            added.waiting.remove(at);
            if level > Level::None && !std::mem::replace(&mut added.limits.told_bots, true) {
                let what = Sentence::BotTurns;
                added.to_say.push(Say::new(ask, what));
            }
        }
    }

    /// The turn that answers `ask`, which [`Self::next_ask`] gave, starts in
    /// `session`. `false`, and nothing changes, if the asker wrote another
    /// meanwhile, lost his level, or the session no longer answers here.
    pub(super) fn take_ask(&mut self, channel: ChannelId, ask: &Ask, session: &str) -> bool {
        if self.level(channel, ask.asker) == Level::None {
            return false;
        }
        let Some(added) = self.channels.get(&channel) else {
            return false;
        };
        let by_bot = self.is_bot(added, ask.asker);
        let place = |waiting: &Ask| (waiting.message, waiting.thread) == (ask.message, ask.thread);
        let Some(waits) = added.waiting.iter().position(place) else {
            return false;
        };
        let Some(added) = self.channels.get_mut(&channel) else {
            return false;
        };
        let is_current = |talk: &Talk| talk.session == session;
        if !added.talk.as_ref().is_some_and(is_current) {
            return false;
        }
        let live = added.waiting.remove(waits).live;
        if by_bot {
            added.limits.bot_turns += 1;
        }
        added.answering = Some(Answering {
            legacy: Vec::new(),
            ask: Ask {
                live,
                ..ask.clone()
            },
            session: session.to_owned(),
            owed: !by_bot,
            tells: None,
            after: None,
        });
        true
    }
}

#[cfg(test)]
#[path = "owed_tests.rs"]
mod tests;
