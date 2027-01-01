//! CLI arguments for `rho bot`.

use rho_sessions::{caller_context::SESSION_ID_ENV, stdio::stdin_is_terminal};
use std::{io::IsTerminal as _, path::PathBuf};

use clap::{Subcommand, ValueEnum};

#[derive(clap::Args, Clone, Debug)]
#[command(
    disable_help_subcommand = true,
    defer(bot_help),
    override_usage = "rho bot [NAME] | rho bot <COMMAND>",
    after_help = "Use a name, the start of a name, or an ID. If the name matches a command, use `rho bot open NAME`.\nWithout a terminal, `rho bot` lists your bots."
)]
pub struct BotArgs {
    #[arg(hide = true)]
    pub name: Option<String>,
    #[arg(long, hide = true)]
    pub id: Option<String>,
    #[command(subcommand)]
    pub command: Option<BotCommand>,
    /// Print the list as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

// Clap adds inherited options just before building each command.
fn bot_help(command: clap::Command) -> clap::Command {
    command
        .mut_args(|arg| {
            if arg.is_global_set() && arg.get_id() != "json" {
                arg.hide(true)
            } else {
                arg
            }
        })
        .mut_subcommands(|sub| {
            if sub.get_name() == "list" {
                sub
            } else {
                sub.defer(|cmd| cmd.mut_arg("json", |arg| arg.hide(true)))
            }
        })
}

pub(crate) fn in_terminal() -> bool {
    std::env::var_os(SESSION_ID_ENV).is_none()
        && stdin_is_terminal()
        && std::io::stdout().is_terminal()
}

enum Action<'a> {
    Chat(Option<&'a str>),
    Manage(Option<&'a str>),
    Script,
}

impl BotArgs {
    fn action(&self) -> Action<'_> {
        use BotCommand::*;
        match &self.command {
            None if !self.json && (self.name.is_some() || in_terminal()) => {
                Action::Chat(self.name.as_deref())
            }
            Some(Open { name }) => Action::Chat(name.as_deref()),
            Some(Settings { name } | Remove { name, .. }) => Action::Manage(name.as_deref()),
            None | Some(New { .. } | List) => Action::Manage(None),
            Some(
                Add { .. }
                | Set { .. }
                | Rm { .. }
                | Channel { .. }
                | Access { .. }
                | Lead { .. }
                | Approval { .. }
                | Mode { .. }
                | Shell { .. }
                | Web { .. }
                | CanRead { .. },
            ) => Action::Script,
        }
    }

    pub(crate) fn opens_chat(&self) -> bool {
        matches!(self.action(), Action::Chat(_))
    }

    pub(crate) fn target(&self) -> anyhow::Result<Target<'_>> {
        let name = match self.action() {
            Action::Chat(name) | Action::Manage(name) => name,
            Action::Script if self.id.is_none() => return Ok(Target::Script),
            Action::Script => None,
        };
        match (self.id.as_deref(), name) {
            (Some(_), Some(_)) => anyhow::bail!("Use a name or --id, not both."),
            (Some(id), None) => Ok(Target::Id(id)),
            (None, Some(name)) => Ok(Target::Name(name)),
            (None, None) => Ok(Target::Any),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target<'a> {
    Any,
    Script,
    Id(&'a str),
    Name(&'a str),
}

#[derive(Subcommand, Clone, Debug, PartialEq, Eq)]
pub enum BotCommand {
    /// Open a bot's chat
    #[command(alias = "chat")]
    Open { name: Option<String> },
    /// Create a bot
    New {
        /// Name of the new bot.
        name: Option<String>,
        /// Choose a face.
        #[arg(long, value_enum)]
        face: Option<BotFaceName>,
    },
    /// Change a bot's settings and channels
    Settings { name: Option<String> },
    /// Show bots and their IDs
    List,
    /// Delete a bot
    ///
    /// This deletes the bot's chat, memory, files, Discord token and channel conversations. Sessions it started stay.
    Remove {
        name: Option<String>,
        /// Delete without asking.
        #[arg(long)]
        yes: bool,
    },
    // NEXT_MAJOR(cli): remove the chat alias and hidden bot commands after scripts migrate to open, new, settings and remove.
    /// Add a bot, which you talk to with `rho bot chat`.
    ///
    /// With `discord`, sign in as the bot there, then choose a channel and who
    /// has access. Without a terminal, that reads the token from stdin, signs
    /// in and prints the link that adds the bot to a server; the other
    /// commands do the rest. The token of the bot this machine has replaces its token.
    #[command(hide = true)]
    Add {
        #[arg(value_enum, conflicts_with_all = ["name", "face"])]
        service: Option<BotServiceName>,
        #[command(flatten)]
        looks: BotLooks,
    },
    /// Change the bot's name or face.
    #[command(hide = true)]
    Set {
        #[command(flatten)]
        looks: BotLooks,
    },
    /// Delete the bot and everything Rho holds of it.
    ///
    /// That is its Rho chat, its memory, its folder, its token and its
    /// channels with their conversations. With `discord`, only take it off
    /// Discord: its Rho chat and memory stay. Asks first.
    #[command(hide = true)]
    Rm {
        #[arg(value_enum)]
        service: Option<BotServiceName>,
        /// Don't ask.
        #[arg(long)]
        yes: bool,
    },
    /// List the channels the bot can see, or add or remove one.
    #[command(hide = true)]
    Channel {
        #[command(subcommand)]
        command: Option<BotChannelCommand>,
    },
    /// Show who has access to the bot in a channel, or change it.
    ///
    /// Without an account, lists who has access and who else wrote there of
    /// late; in a terminal, the arrow keys change it.
    #[command(hide = true)]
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
    #[command(hide = true)]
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
    /// first when you ask it to in your Rho chat. It reads what others
    /// write, so it could post something wrong or private.
    #[command(hide = true)]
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
    #[command(hide = true)]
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
    #[command(hide = true)]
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
    #[command(hide = true)]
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
    #[command(hide = true)]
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
    /// Posts there from your Rho chat.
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
