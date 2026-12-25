//! What a channel's turns leave in the record, so that it holds over a
//! restart: which session answers and how far it read, whose answer is
//! owed, what Rho itself has yet to say, and how many turns there were.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{
    ids::{AccountId, ChannelId, MessageId},
    record::{Ask, Channel, Discord, Level},
};
use crate::app::triggers::limits::{LimitReached, RecentRuns, RUNS_A_DAY};

/// The most turns in a row that bots start with no person writing between.
//
// The try: two bots that are asked to talk to each other stop by themselves
// after two to four.
const BOT_TURNS: u32 = 5;

/// The session that answers in a channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Talk {
    pub(super) session: String,
    /// How far it read the channel and each thread it was @ed in.
    pub(super) read: BTreeMap<ChannelId, MessageId>,
    /// Another takes its place at the next @: someone may ask by now who
    /// could not when it heard what it knows.
    pub(super) renew: bool,
}

/// The @ a turn answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Answering {
    pub(super) ask: Ask,
    pub(super) session: String,
    /// Whether its asker, a person with a level still, has no answer yet.
    pub(super) owed: bool,
}

/// Something Rho itself says, once, below the @ it is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Say {
    pub(super) ask: Ask,
    pub(super) what: Sentence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Sentence {
    NoAnswer,
    NotAnswered,
    BotTurns,
    Day {
        /// The unix second from which the bot may answer again.
        until: u64,
        /// Whether that is on another day than it was said.
        another_day: bool,
    },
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
            Self::Day { until, another_day } => {
                // Discord shows each reader the time where he is.
                let form = if *another_day { "f" } else { "t" };
                write!(
                    formatter,
                    "{RUNS_A_DAY} turns in 24 hours. I can go on at <t:{until}:{form}>."
                )
            }
        }
    }
}

/// How many turns a channel had, and what it was told of that.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Limits {
    /// The turns bots started since a person wrote.
    bot_turns: u32,
    told_bots: bool,
    /// The turns of the last 24 hours, but for the owner's.
    day: RecentRuns,
    told_day: bool,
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
    /// The next @ gets another session.
    pub(super) fn renew(&mut self) {
        if let Some(talk) = &mut self.talk {
            talk.renew = true;
        }
    }

    /// `account` is owed no answer any more.
    pub(super) fn owes_nobody(&mut self, account: AccountId) {
        self.waiting.retain(|ask| ask.asker != account);
        self.answered(|ask| ask.asker == account);
        self.to_say.retain(|say| say.ask.asker != account);
    }

    /// The asker of the @ that `is_it` has his answer.
    pub(super) fn answered(&mut self, is_it: impl FnOnce(&Ask) -> bool) {
        if let Some(answering) = &mut self.answering {
            answering.owed &= !is_it(&answering.ask);
        }
    }

    /// The turn under way in `channel`, which this is, ended, or none is
    /// after a restart: its session read up to its @, and what it still owes,
    /// Rho says.
    pub(super) fn turn_was(&mut self, channel: ChannelId, was: TurnWas) {
        let Some(Answering { ask, session, owed }) = self.answering.take() else {
            return;
        };
        let (read, what) = match was {
            TurnWas::Finished => (true, Sentence::NoAnswer),
            TurnWas::CutShort => (true, Sentence::NotAnswered),
            TurnWas::Unread => (false, Sentence::NotAnswered),
        };
        let talk = self.talk.as_mut().filter(|talk| talk.session == session);
        if let (true, Some(talk)) = (read, talk) {
            let place = ask.thread.unwrap_or(channel);
            let read = talk.read.entry(place).or_insert(ask.message);
            *read = ask.message.max(*read);
        }
        if owed {
            self.to_say.push(Say { ask, what });
        }
    }

    /// A person wrote in the channel or a thread of it, whoever it is.
    /// Returns whether that changes anything.
    pub(super) fn person_wrote(&mut self) -> bool {
        let limits = &mut self.limits;
        let had = limits.bot_turns > 0 || limits.told_bots;
        (limits.bot_turns, limits.told_bots) = (0, false);
        had
    }
}

impl Discord {
    /// Whether `account` is a bot's. One nobody gave a level is not known.
    fn is_bot(&self, channel: &Channel, account: AccountId) -> bool {
        account != self.owner.id
            && channel
                .accounts
                .get(&account)
                .is_some_and(|account| account.bot)
    }

    /// The first @ in `channel` that a turn may answer at `now`, in unix
    /// seconds, with the lower of the asker's levels when he wrote it and
    /// now. It waits on; those before it that no turn may answer don't.
    pub(super) fn next_ask(&mut self, channel: ChannelId, now: u64) -> Option<Ask> {
        loop {
            let ask = self.channels.get(&channel)?.waiting.first()?.clone();
            let level = ask.level.min(self.level(channel, ask.asker));
            let refused = match level {
                Level::None => None,
                Level::Ask | Level::Work => match self.limit(channel, ask.asker, now) {
                    None => return Some(Ask { level, ..ask }),
                    Some(limit) => Some(limit),
                },
            };
            let channel = self.channels.get_mut(&channel)?;
            channel.waiting.remove(0);
            let told = match refused {
                None => continue,
                Some(Sentence::BotTurns) => &mut channel.limits.told_bots,
                Some(_) => &mut channel.limits.told_day,
            };
            if let (false, Some(what)) = (std::mem::replace(told, true), refused) {
                channel.to_say.push(Say { ask, what });
            }
        }
    }

    /// The limit that keeps `asker` from a turn, as Rho tells of it.
    fn limit(&self, channel: ChannelId, asker: AccountId, now: u64) -> Option<Sentence> {
        let channel = self.channels.get(&channel)?;
        if self.is_bot(channel, asker) && channel.limits.bot_turns >= BOT_TURNS {
            return Some(Sentence::BotTurns);
        }
        match channel.limits.day.admit(now, RUNS_A_DAY) {
            Err(LimitReached::Runs { until, .. }) if asker != self.owner.id => {
                Some(Sentence::Day {
                    until,
                    another_day: day(until) != day(now),
                })
            }
            Ok(()) | Err(_) => None,
        }
    }

    /// The turn that answers `ask`, which [`Self::next_ask`] gave, starts at
    /// `now` in `session`. `false`, and nothing changes, if the asker wrote
    /// another meanwhile, lost his level, or the session gave its place to
    /// another.
    pub(super) fn take_ask(
        &mut self,
        channel: ChannelId,
        ask: &Ask,
        session: &str,
        now: u64,
    ) -> bool {
        if self.level(channel, ask.asker) == Level::None {
            return false;
        }
        let owner = self.owner.id;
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
        let is_current = |talk: &Talk| talk.session == session && !talk.renew;
        if !added.talk.as_ref().is_some_and(is_current) {
            return false;
        }
        added.waiting.remove(waits);
        if by_bot {
            added.limits.bot_turns += 1;
        }
        if ask.asker != owner {
            added.limits.day.record(now);
            added.limits.told_day = false;
        }
        added.answering = Some(Answering {
            ask: ask.clone(),
            session: session.to_owned(),
            owed: !by_bot,
        });
        true
    }
}

/// The day `at`, in unix seconds, is on where Rho runs.
fn day(at: u64) -> Option<chrono::NaiveDate> {
    let at = i64::try_from(at).ok()?;
    let at = chrono::DateTime::from_timestamp(at, 0)?;
    Some(at.with_timezone(&chrono::Local).date_naive())
}

#[cfg(test)]
#[path = "owed_tests.rs"]
mod tests;
