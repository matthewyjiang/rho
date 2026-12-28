//! `rho/bot/linked/*`: what the bot of one machine asks of another it is
//! linked with, to read a folder there for a channel, or to start work in
//! one. Only a linked machine may call them. The machine that has the folder
//! answers within what its link lets the caller do, read anew for each call.
//! It can't check which channel a call is for, or that a person allowed the
//! folder: the bot's machine does.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::PermissionMode;

/// What may the caller's bot do in this folder?
pub const BOT_LINKED_FOLDER: &str = "rho/bot/linked/folder";

/// Run one read tool in a folder, for a channel of the caller's bot.
pub const BOT_LINKED_READ: &str = "rho/bot/linked/read";

/// Params of [`BOT_LINKED_FOLDER`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotLinkedFolderParams {
    /// A path on the machine asked: absolute, or from `~`, its home.
    pub folder: PathBuf,
}

impl BotLinkedFolderParams {
    /// Builds it from each of its fields.
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }
}

/// Result of [`BOT_LINKED_FOLDER`]. Protocol minors may add kinds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum BotLinkedFolderResponse {
    /// The bot may read it, once its person allows a channel that.
    Allowed(BotLinkedFolder),
    /// The link lets the caller start no sessions here, so its bot reads
    /// nothing either.
    SessionsOff,
    /// It is in none of the folders the link is limited to.
    OutsideLink,
    /// It isn't there, is no folder, or is one no channel may read, such as
    /// a whole home or a folder of Rho's own that isn't a lead's.
    NotReadable,
    /// A kind a newer daemon sends. The folder can't be used.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A folder the caller's bot may use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotLinkedFolder {
    /// The folder with every link on its way resolved. This is what the
    /// bot's machine keeps, and sends with [`BOT_LINKED_READ`].
    pub path: PathBuf,
    /// The same as its person reads it: from `~` under their home. Never for
    /// a channel.
    pub shown: String,
    /// The name of the lead whose folder it is, if it is one's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    pub work: BotLinkedWork,
}

impl BotLinkedFolder {
    /// Builds it from each of its fields.
    pub fn new(
        path: PathBuf,
        shown: impl Into<String>,
        lead: Option<String>,
        work: BotLinkedWork,
    ) -> Self {
        Self {
            path,
            shown: shown.into(),
            lead,
            work,
        }
    }
}

/// Whether the bot may start work in a folder, once its person approved it:
/// a session in a new worktree. Protocol minors may add kinds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum BotLinkedWork {
    /// A session the caller starts there now opens in `mode`, which the
    /// link's grant already lowered if it had to.
    Possible { mode: PermissionMode },
    /// The folder is not the top one of a Git repository: it is in none, or
    /// below its top, and a worktree would have all of the repository.
    NoRepository,
    /// The link is limited to certain folders, and a worktree lies outside
    /// them.
    NoWorktrees,
    /// A kind a newer daemon sends. No work can be started there.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`BOT_LINKED_READ`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotLinkedReadParams {
    /// A [`BotLinkedFolder::path`].
    pub folder: PathBuf,
    /// What to read or search, relative to `folder` with `/` between its
    /// parts; absent for the folder itself. An absolute one, or one with a
    /// `..`, is [`BotLinkedReadResponse::Nothing`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub tool: BotReadTool,
    /// The tool's other arguments, as the model gave them. A pattern for
    /// file names in them is held to what `path` is, and a `path` in them is
    /// [`BotLinkedReadResponse::BadArguments`].
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub arguments: Map<String, Value>,
    /// The most bytes of text to answer with. The machine asked answers with
    /// fewer if its own limit is lower.
    pub max_bytes: u64,
}

impl BotLinkedReadParams {
    /// Builds it from each of its fields.
    pub fn new(
        folder: PathBuf,
        path: Option<String>,
        tool: BotReadTool,
        arguments: Map<String, Value>,
        max_bytes: u64,
    ) -> Self {
        Self {
            folder,
            path,
            tool,
            arguments,
            max_bytes,
        }
    }
}

/// A tool that reads for a channel. Protocol minors may add tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BotReadTool {
    ReadFile,
    Grep,
    Glob,
    /// A tool a newer daemon asks for, which is
    /// [`BotLinkedReadResponse::BadArguments`].
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Result of [`BOT_LINKED_READ`]. It holds no error's text: the bot's machine
/// has a sentence of its own for each kind. Protocol minors may add kinds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum BotLinkedReadResponse {
    /// What the tool answers, its paths relative to the folder.
    Read {
        content: String,
    },
    /// Nothing is there, or nothing a channel may see: which of the two, it
    /// doesn't say.
    Nothing,
    /// The link no longer lets the caller read the folder, or the folder
    /// isn't what it was when it was allowed.
    NotAllowed,
    BadArguments,
    TooSlow,
    /// A kind a newer daemon sends. Nothing was read.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
