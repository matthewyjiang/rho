//! The bot people can @ in a Discord channel. The daemon signs in as it,
//! follows the channels a person added, and keeps each @ of an account with
//! a level there until a turn takes it.
//!
//! - [`ids`]: Discord's ids.
//! - [`record`]: what is kept of the bot, and what each account may do.
//! - [`addressed`]: which messages @ the bot.
//! - [`folders`]: which folders it may be let read.
//! - [`discord`]: Discord's API and live connection.
//! - [`service`]: the one way to all of it, for `rho/bot/*` and `rho bot`.
//! - [`setup`]: signing in, and choosing channels and levels.
//! - [`connection`]: keeping connected, and what the connection brings.
//! - [`history`]: reading what no connection brought.
//! - [`shown`]: the bot as clients see it.
//!
//! Everything Discord sends is someone else's text, names too: Rho goes by
//! ids and shows names cleaned. Messages of a channel nobody added are
//! dropped unread, and those of one are never kept: an @ is kept as its id.

/// Turns the bot on, when `1`, in the daemon and in `rho bot`.
const SWITCH: &str = "RHO_UNRELEASED_BOT";

/// Whether this Rho has the bot at all, which no release offers before it is
/// whole. The PR that completes the bot takes this out with all that asks it,
/// and brings the docs.
pub(crate) fn is_on() -> bool {
    std::env::var_os(SWITCH).is_some_and(|value| value == "1")
}

mod addressed;
mod connection;
mod discord;
mod folders;
mod history;
mod ids;
mod record;
mod service;
mod setup;
mod shown;
#[cfg(test)]
mod test_support;

pub(crate) use service::{Bots, Refused};
pub(crate) use setup::id;
