//! CLI arguments for `rho bot`.

use rho_sessions::{caller_context::SESSION_ID_ENV, stdio::stdin_is_terminal};
use std::io::IsTerminal as _;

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
        }
    }

    pub(crate) fn opens_chat(&self) -> bool {
        matches!(self.action(), Action::Chat(_))
    }

    pub(crate) fn target(&self) -> anyhow::Result<Target<'_>> {
        let name = match self.action() {
            Action::Chat(name) | Action::Manage(name) => name,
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
    Id(&'a str),
    Name(&'a str),
}

#[derive(Subcommand, Clone, Debug, PartialEq, Eq)]
pub enum BotCommand {
    /// Open a bot's chat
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
