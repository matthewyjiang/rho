//! CLI arguments for `rho bot`.

use std::path::PathBuf;

use clap::{Subcommand, ValueEnum};

#[derive(Subcommand, Clone, Debug, PartialEq, Eq)]
pub enum BotCommand {
    /// List bots and their IDs.
    List,
    /// Add a bot, which you talk to with `rho bot chat`.
    ///
    /// With `discord`, sign in as the bot there, then choose a channel and who
    /// has access. Without a terminal, that reads the token from stdin, signs
    /// in and prints the link that adds the bot to a server; the other
    /// commands do the rest. The token of the bot this machine has replaces its token.
    Add {
        #[arg(value_enum, conflicts_with_all = ["name", "face"])]
        service: Option<BotServiceName>,
        #[command(flatten)]
        looks: BotLooks,
    },
    /// Open your private chat with the bot.
    Chat,
    /// Change the bot's name or face.
    Set {
        #[command(flatten)]
        looks: BotLooks,
    },
    /// Delete the bot and everything Rho holds of it.
    ///
    /// That is its private chat, its memory, its folder, its token and its
    /// channels with their conversations. With `discord`, only take it off
    /// Discord: its private chat and memory stay. Asks first.
    Rm {
        #[arg(value_enum)]
        service: Option<BotServiceName>,
        /// Don't ask.
        #[arg(long)]
        yes: bool,
    },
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
    /// Show or change which existing local lead can receive approved requests.
    Lead {
        /// An added channel: its name or its id.
        channel: String,
        /// The lead's session id. This grants no folder access.
        session: Option<String>,
        /// Remove the designation without deleting the lead.
        #[arg(long, conflicts_with = "session")]
        rm: bool,
    },
    /// Show or change what needs your approval in a channel.
    ///
    /// With `posts off`, the bot posts there without showing you the message
    /// first when you ask it to in your private chat. It reads what others
    /// write, so it could post something wrong or private.
    Approval {
        /// An added channel: its name or its id.
        channel: String,
        #[arg(value_enum, requires = "required")]
        what: Option<BotApprovalName>,
        /// Whether it needs your approval.
        #[arg(
            value_name = "on|off",
            hide_possible_values = true,
            value_parser = clap::builder::BoolishValueParser::new()
        )]
        required: Option<bool>,
    },
    /// Show or change the mode that work started from a channel runs in.
    ///
    /// It holds for work you ask for. Anyone else's runs in it or in Auto,
    /// whichever is stricter. In `bypass`, your work runs commands and changes
    /// files with nothing checking a step.
    Mode {
        /// An added channel: its name or its id.
        channel: String,
        #[arg(value_enum)]
        mode: Option<BotModeName>,
    },
    /// Show or change whether the bot may run commands in a channel.
    ///
    /// With `on`, whoever can ask there can have it run commands in a sandbox:
    /// offline, on fresh checkouts of the Git projects you share, with nothing
    /// kept. They can read all the history of those, also stashes and anything
    /// ever staged.
    Shell {
        /// An added channel: its name or its id.
        channel: String,
        /// Whether it may.
        #[arg(
            value_name = "on|off",
            hide_possible_values = true,
            value_parser = clap::builder::BoolishValueParser::new()
        )]
        allowed: Option<bool>,
    },
    /// Show or change whether the bot may use the web in a channel.
    ///
    /// With `on`, whoever can ask there can have it search the web and read
    /// public pages, at your cost. A page can try to steer it, and what it
    /// reads in your folders or remembers could go out in a search or URL.
    Web {
        /// An added channel: its name or its id.
        channel: String,
        /// Whether it may.
        #[arg(
            value_name = "on|off",
            hide_possible_values = true,
            value_parser = clap::builder::BoolishValueParser::new()
        )]
        allowed: Option<bool>,
    },
    /// Let the bot read a folder for a channel. A lead's is its folder in
    /// Rho's `leads`. One on a linked machine is `machine:folder`.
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
    /// Remove a channel, its name or its id, and delete its conversations
    /// and its folder. Asks first.
    Rm {
        channel: String,
        /// Don't ask.
        #[arg(long)]
        yes: bool,
    },
}

/// What the owner approves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum BotApprovalName {
    /// Requests from people in the channel for work.
    Work,
    /// Posts there from your private chat.
    Posts,
}

/// What work from a channel can run in, the strictest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "snake_case")]
pub enum BotModeName {
    Supervised,
    AllowEdits,
    Auto,
    Bypass,
}

/// What the bot is called and how it is drawn.
#[derive(clap::Args, Clone, Debug, PartialEq, Eq)]
pub struct BotLooks {
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long, value_enum)]
    pub face: Option<BotFaceName>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum BotFaceName {
    Chat,
    Cat,
    Bunny,
    Cloud,
    Shield,
    Sprout,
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
