//! The machine's bot. Its person talks to it in a private chat, and people
//! can @ it in a Discord channel: the daemon signs in as it,
//! follows the channels a person added, and keeps each @ of an account with
//! a level there until a turn takes it.
//!
//! - [`ids`]: Discord's ids.
//! - [`record`]: what is kept of the bot, and what each account may do.
//! - [`addressed`]: which messages @ the bot.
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
//! - [`backlog`]: what a turn reads.
//! - [`session`]: what a channel's session may do.
//! - [`chat`]: the private chat's session.
//! - [`memory`]: its `MEMORY.md`.
//! - [`removal`]: deleting it, or a part of it, with all Rho holds of it.
//! - [`approvals`]: work that waits for the person's yes.
//! - [`work`]: the work that was approved.
//! - [`reminder`]: a turn that owes an answer as it ends.
//! - [`post`]: a message to post.
//!
//! The turns themselves are the daemon's (`daemon_host::sessions::bot_turns`).
//!
//! Everything Discord sends is someone else's text, names too: Rho goes by
//! ids and shows names cleaned. Messages of a channel nobody added are
//! dropped unread, and those of one are kept only in the session that answers
//! there: the record has an @ as its id.

/// Turns the bot on, when `1`, in the daemon and in `rho bot`.
const SWITCH: &str = "RHO_UNRELEASED_BOT";

/// Whether this Rho has the bot at all, which no release offers before it is
/// whole. The PR that completes the bot takes this out with all that asks it,
/// and brings the docs.
pub(crate) fn is_on() -> bool {
    std::env::var_os(SWITCH).is_some_and(|value| value == "1")
}

mod addressed;
mod answering;
mod approvals;
mod backlog;
mod chat;
mod connection;
mod discord;
mod folders;
mod history;
mod ids;
mod lent;
mod memory;
mod owed;
mod post;
mod prompts;
mod record;
mod reminder;
mod removal;
mod service;
mod session;
mod setup;
mod shown;
#[cfg(test)]
pub(crate) mod test_support;
mod there;
mod work;

pub(crate) use answering::AskedTurn;
pub(crate) use approvals::{
    approval_ask, asked_by_bot, ended_line, said_there, Ended, Had, There, Work, WorkSession,
};
pub(crate) use chat::{BotSession, ChatSession};
pub(crate) use folders::is_project;
pub(crate) use ids::ChannelId;
pub(crate) use lent::{Lent, NotLent};
pub(crate) use owed::TurnWas;
pub(crate) use post::LONGEST;
pub(crate) use record::Ask;
pub(crate) use removal::{Part, Removal};
pub(crate) use service::{bot_sessions, is_saved_chat, saved_talk, Bots, Refused, SavedTalk};
pub(crate) use session::{Asker, ChannelSession, POSTS};
pub(crate) use setup::id;
pub(crate) use there::{link_for_work, link_to, refused, NoAnswer, NoStart};
pub(crate) use work::{Modes, OverWork, FOLDER_ELSE, LONGEST_TASK};
