//! What the machine's bot may do only once its person approved it, as
//! [`super::Operation::Bot`] shows it. The daemon writes everything in it that
//! would hide or reorder text as an escape such as `\u{202e}`, so a client
//! shows each text as it is.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The bot asks to do exactly `action`. Built with [`BotApproval::new`],
/// so a later minor can add an optional field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotApproval {
    pub action: BotAction,
    /// Who had the bot ask, on Discord; absent when nobody there did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asker: Option<BotAsker>,
}

impl BotApproval {
    /// Builds it from each of its fields.
    pub fn new(action: BotAction, asker: Option<BotAsker>) -> Self {
        Self { action, asker }
    }
}

/// What the bot asks to do. Protocol minors may add kinds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum BotAction {
    /// Send this task to an existing lead. Both message texts are quoted
    /// with non-ASCII and control characters escaped for display.
    #[non_exhaustive]
    Handoff {
        bot_id: super::BotId,
        lead: crate::SessionId,
        message: String,
        request: String,
        task: String,
    },
    /// Start work in a project.
    StartWork(BotWork),
    /// A kind a newer daemon sends. The ask's `reason` still says all of it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// An account on Discord that had the bot ask for something.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotAsker {
    pub id: String,
    /// Its name, which another account may share.
    pub name: String,
    /// Where it asked.
    pub channel: BotChannelName,
}

impl BotAsker {
    /// Builds it from each of its fields.
    pub fn new(id: impl Into<String>, name: impl Into<String>, channel: BotChannelName) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            channel,
        }
    }
}

/// A channel the bot answers in, to show and to find.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotChannelName {
    pub id: String,
    pub name: String,
}

impl BotChannelName {
    /// Builds it from each of its fields.
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
        }
    }
}

/// Work the bot starts for `asker`: a session of the person's own with
/// `task`, in a new worktree of `folder`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotWork {
    /// The original human message, quoted for display on newer daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    /// The project, as a person reads it: from `~` under their home.
    pub folder: String,
    /// The linked machine `folder` is on and the session starts on; absent
    /// for the bot's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<super::DaemonIdentity>,
    /// All of it, word for word, with its line breaks.
    pub task: String,
    /// What the session may do without asking.
    pub mode: super::PermissionMode,
}

impl BotWork {
    /// The work, on the bot's own machine.
    pub fn new(
        folder: impl Into<String>,
        task: impl Into<String>,
        mode: super::PermissionMode,
    ) -> Self {
        Self {
            request: None,
            folder: folder.into(),
            machine: None,
            task: task.into(),
            mode,
        }
    }

    /// The work, on linked `machine`.
    #[must_use]
    pub fn on_machine(self, machine: super::DaemonIdentity) -> Self {
        Self {
            machine: Some(machine),
            ..self
        }
    }
}

/// Whose work a prompt starts ([`super::SessionPromptQuery::for_bot`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotWorkFor {
    pub asker: BotAsker,
    /// The task, as the bot, which wrote it, is named.
    pub task: super::DiscordMessage,
}

impl BotWorkFor {
    /// Builds it from each of its fields.
    pub fn new(asker: BotAsker, task: super::DiscordMessage) -> Self {
        Self { asker, task }
    }
}

impl BotAction {
    /// A direct request to message one existing local lead.
    pub fn handoff(
        bot_id: super::BotId,
        lead: crate::SessionId,
        message: String,
        request: String,
        task: String,
    ) -> Self {
        Self::Handoff {
            bot_id,
            lead,
            message,
            request,
            task,
        }
    }
}
