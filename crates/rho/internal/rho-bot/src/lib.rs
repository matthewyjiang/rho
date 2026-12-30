//! The machine's bot. Its person talks to it in a private chat, and people
//! can @ it in a Discord channel: the daemon signs in as it,
//! follows the channels a person added, and keeps each @ of an account with
//! a level there until a turn takes it.
//!
//! - [`rho_gateways::discord::ids`]: Discord's ids.
//! - `record`: what is kept of the bot, and what each account may do.
//! - `folders`: which folders it may be let read.
//! - `there`: those of them on linked machines, and `lent`: this
//!   machine's, for the bot of a linked one.
//! - [`rho_gateways::discord`]: Discord's API and live connection.
//! - `service`: the one way to all of it, for `rho/bot/*` and `rho bot`.
//! - `setup`: signing in, and choosing channels and levels.
//! - `connection`: keeping connected, and what the connection brings.
//! - `history`: reading what no connection brought.
//! - `shown`: the bot as clients see it.
//! - `owed`: what turns leave in the record, and their limits.
//! - `answering`: the record and Discord as the daemon's turns use them.
//! - `backlog`: what a turn reads, and `files`: the images with it.
//! - `session`: what a channel's session may do.
//! - `chat`: the private chat's session.
//! - `memory`: its `MEMORY.md`.
//! - `news`: what each conversation is told of the bot's others.
//! - `removal`: deleting it, or a part of it, with all Rho holds of it.
//! - `approvals`: work that waits for the person's yes.
//! - `work`: the work that was approved, and `work_stop`: why it ended
//!   without an answer.
//! - `modes`: what mode work runs in.
//! - `watching`: the pull requests watched for people there.
//! - `open_work`: how it goes, and stopping it, for the channel.
//! - `reminder`: a turn that owes an answer as it ends.
//! - [`rho_gateways::discord::post`]: a message to post.
//!
//! The turns themselves are the daemon's (`daemon_host::sessions::bot_turns`).
//!
//! Everything Discord sends is someone else's text, names too: Rho goes by
//! ids and shows names cleaned. Messages of a channel nobody added are
//! dropped unread, and those of one are kept only in the session that answers
//! there: the record has an @ as its id.

mod about;
mod answering;
mod approvals;
mod backlog;
mod chat;
mod connection;
mod files;
mod folders;
mod handoff;
mod history;
mod lent;
mod memory;
mod modes;
mod news;
mod open_work;
mod outbound;
mod owed;
mod picture;
mod picture_file;
#[cfg(test)]
mod picture_tests;
mod prompts;
mod record;
mod registry;
mod reminder;
mod removal;
mod service;
mod session;
mod setup;
mod shown;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
mod there;
mod watching;
mod work;
mod work_stop;

pub use about::{AboutText, CHAT_REACT};
pub use answering::{AskedTurn, NextTurn};
pub use approvals::{
    approval_ask, asked_by_bot, ended_line, said_there, Ended, Had, Target, There, Work,
    WorkSession,
};
#[cfg(any(test, feature = "test-support"))]
pub use chat::REMINDER;
pub use chat::{BotSession, ChatSession};
pub use lent::{Lent, NotLent};
pub use modes::Modes;
pub use owed::TurnWas;
pub use record::{canonical_id, Ask};
pub use registry::BotRegistry;
pub use removal::{Part, Removal};
use rho_gateways::discord::ids::ChannelId;
pub use service::{bot_sessions, is_saved_chat, saved_talk, Bots, DiscordApi, Refused, SavedTalk};
pub use session::{Asker, ChannelSession, WorkTarget, POSTS};
pub use setup::id;
pub use there::{refused, FindMachine, NoAnswer, NoStart, PATIENCE};
pub use work::{FirstMessage, OverWork, Told, FOLDER_ELSE, LONGEST_TASK};
pub use work_stop::WorkStop;

impl From<ChannelId> for crate::paths::BotPlace {
    fn from(channel: ChannelId) -> Self {
        Self::Channel(channel.0)
    }
}

pub mod paths;
