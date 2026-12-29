//! The machine's bot. Its person talks to it in a private chat, and people
//! can @ it in a Discord channel: the daemon signs in as it,
//! follows the channels a person added, and keeps each @ of an account with
//! a level there until a turn takes it.
//!
//! - [`ids`]: Discord's ids.
//! - [`record`]: what is kept of the bot, and what each account may do.
//! - [`folders`]: which folders it may be let read.
//! - [`there`]: those of them on linked machines, and [`lent`]: this
//!   machine's, for the bot of a linked one.
//! - [`discord`]: Discord's API and live connection.
//! - [`service`]: the one way to all of it, for `rho/bot/*` and `rho bot`.
//! - [`setup`]: signing in, and choosing channels and levels.
//! - [`connection`]: keeping connected, and what the connection brings.
//! - [`history`]: reading what no connection brought.
//! - [`shown`]: the bot as clients see it.
//! - [`owed`]: what turns leave in the record, and their limits.
//! - [`answering`]: the record and Discord as the daemon's turns use them.
//! - [`backlog`]: what a turn reads, and [`files`]: the images with it.
//! - [`session`]: what a channel's session may do.
//! - [`chat`]: the private chat's session.
//! - [`memory`]: its `MEMORY.md`.
//! - [`news`]: what each conversation is told of the bot's others.
//! - [`removal`]: deleting it, or a part of it, with all Rho holds of it.
//! - [`approvals`]: work that waits for the person's yes.
//! - [`work`]: the work that was approved, and [`work_stop`]: why it ended
//!   without an answer.
//! - [`modes`]: what mode work runs in.
//! - [`watching`]: the pull requests watched for people there.
//! - [`open_work`]: how it goes, and stopping it, for the channel.
//! - [`reminder`]: a turn that owes an answer as it ends.
//! - [`discord::post`]: a message to post.
//!
//! The turns themselves are the daemon's (`daemon_host::sessions::bot_turns`).
//!
//! Everything Discord sends is someone else's text, names too: Rho goes by
//! ids and shows names cleaned. Messages of a channel nobody added are
//! dropped unread, and those of one are kept only in the session that answers
//! there: the record has an @ as its id.

mod answering;
mod approvals;
mod backlog;
mod chat;
mod connection;
mod discord;
mod files;
mod folders;
mod handoff;
mod history;
mod ids;
mod lent;
mod memory;
mod modes;
mod news;
mod open_work;
mod outbound;
mod owed;
mod prompts;
mod record;
mod registry;
mod reminder;
mod removal;
mod service;
mod session;
mod setup;
mod shown;
#[cfg(test)]
pub(crate) mod test_support;
mod there;
mod watching;
mod work;
mod work_stop;

pub(crate) use answering::{AskedTurn, NextTurn};
pub(crate) use approvals::{
    approval_ask, asked_by_bot, ended_line, said_there, Ended, Had, Target, There, Work,
    WorkSession,
};
#[cfg(test)]
pub(crate) use chat::REMINDER;
pub(crate) use chat::{BotSession, ChatSession};
pub(crate) use discord::post::{inline_parts, LONGEST};
pub(crate) use ids::ChannelId;
pub(crate) use lent::{Lent, NotLent};
pub(crate) use modes::Modes;
pub(crate) use owed::TurnWas;
pub(crate) use record::{canonical_id, Ask};
pub(crate) use registry::BotRegistry;
pub(crate) use reminder::card as reminder_card;
pub(crate) use removal::{Part, Removal};
pub(crate) use service::{bot_sessions, is_saved_chat, saved_talk, Bots, Refused, SavedTalk};
pub(crate) use session::{Asker, ChannelSession, WorkTarget, POSTS};
pub(crate) use setup::id;
pub(crate) use there::{link_for_work, link_to, refused, NoAnswer, NoStart};
pub(crate) use work::{FirstMessage, OverWork, Told, FOLDER_ELSE, LONGEST_TASK};
pub(crate) use work_stop::WorkStop;

impl From<ChannelId> for crate::paths::BotPlace {
    fn from(channel: ChannelId) -> Self {
        Self::Channel(channel.0)
    }
}
