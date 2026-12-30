//! The commands that change a setting of the session or the daemon, with
//! their arguments parsed: what a command does not take is refused before
//! the message box lets go of it.

use rho_other_agents::permission::PermissionMode;
use rho_sessions::{
    commands::{CommandId, CommandInvocation, COMMANDS},
    config::CodemodeMode,
};

/// A setting command. `None` is the command typed bare, which toggles the
/// setting, shows it, or opens its picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SettingCommand {
    Model(Option<String>),
    Permissions(Option<PermissionMode>),
    Fast(Option<bool>),
    Persistent(Option<bool>),
    Advisor(Option<AdvisorArgument>),
    Codemode(Option<CodemodeMode>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AdvisorArgument {
    Turn { on: bool },
    ChooseModel,
}

impl SettingCommand {
    /// The setting command `invocation` is, or its usage when it does not
    /// take the arguments. `None` for any other command.
    pub(super) fn parse(invocation: &CommandInvocation) -> Option<Result<Self, String>> {
        let args = invocation.args.trim().to_ascii_lowercase();
        let args = args.as_str();
        let command = match invocation.id {
            // A model reference is resolved later, against the catalog.
            CommandId::Model => {
                let reference = invocation.args.trim();
                Some(Self::Model(
                    (!reference.is_empty()).then(|| reference.to_owned()),
                ))
            }
            CommandId::Permissions => {
                optional(args, |mode| mode.parse().ok()).map(Self::Permissions)
            }
            CommandId::Fast => optional(args, on_or_off).map(Self::Fast),
            CommandId::Persistent => optional(args, on_or_off).map(Self::Persistent),
            CommandId::Advisor => optional(args, |args| match args {
                "model" => Some(AdvisorArgument::ChooseModel),
                _ => on_or_off(args).map(|on| AdvisorArgument::Turn { on }),
            })
            .map(Self::Advisor),
            CommandId::Codemode => match args {
                "status" => Some(Self::Codemode(None)),
                _ => optional(args, CodemodeMode::parse).map(Self::Codemode),
            },
            _ => return None,
        };
        Some(command.ok_or_else(|| usage(invocation.id)))
    }
}

/// `args` parsed: `Some(None)` when there are none, `None` when `parse` does
/// not take them.
fn optional<T>(args: &str, parse: impl FnOnce(&str) -> Option<T>) -> Option<Option<T>> {
    if args.is_empty() {
        Some(None)
    } else {
        parse(args).map(Some)
    }
}

fn on_or_off(args: &str) -> Option<bool> {
    match args {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

fn usage(command: CommandId) -> String {
    let usage = COMMANDS
        .iter()
        .find(|spec| spec.id == command)
        .map_or("", |spec| spec.usage);
    format!("usage: {usage}")
}

#[cfg(test)]
#[path = "setting_command_tests.rs"]
mod tests;
