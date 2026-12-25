//! CLI arguments for `rho bot`.

use std::path::PathBuf;

use clap::{Subcommand, ValueEnum};

#[derive(Subcommand, Clone, Debug, PartialEq, Eq)]
pub enum BotCommand {
    /// Sign in as a bot, then choose a channel and who has access there.
    ///
    /// Without a terminal, reads the token from stdin, signs in and prints
    /// the link that adds the bot to a server; the other commands do the
    /// rest. The token of the bot this machine has replaces its token.
    Add {
        #[arg(value_enum)]
        service: BotServiceName,
    },
    /// Remove the bot, its token and its channels.
    Rm,
    /// List the channels the bot can see, or add or remove one.
    Channel {
        #[command(subcommand)]
        command: Option<BotChannelCommand>,
    },
    /// Show who has access to the bot in a channel, or change it.
    ///
    /// Without an account, lists who has access and who else wrote there of
    /// late; in a terminal, the arrow keys change it.
    Access {
        /// An added channel: its name or its id.
        channel: String,
        /// The account: its name or its id.
        #[arg(requires = "level")]
        account: Option<String>,
        #[arg(value_enum)]
        level: Option<BotLevelName>,
    },
    /// Let the bot read a folder for a channel. A lead's is its folder in
    /// Rho's `leads`.
    CanRead {
        /// An added channel: its name or its id.
        channel: String,
        folder: PathBuf,
        /// Don't let it read the folder any more.
        #[arg(long)]
        rm: bool,
    },
}

#[derive(Subcommand, Clone, Debug, PartialEq, Eq)]
pub enum BotChannelCommand {
    /// Add a channel: its name or its id. Without one, choose it.
    Add { channel: Option<String> },
    /// Remove a channel: its name or its id.
    Rm { channel: String },
}

/// Where the bot is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum BotServiceName {
    Discord,
}

/// What an account may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum BotLevelName {
    /// No access.
    None,
    /// Can ask.
    Ask,
    /// Can start work, once you approve it.
    Work,
}
