//! A session's setup: the choices a client makes for a session the daemon
//! opens for it, the ones `rho acp` takes per session and `rho` takes as
//! flags: directories outside the workspace, MCP servers of the client's
//! own, parts of the session left out, who runs its child agents, and the
//! system prompt it gives the session's model.
//! [`super::SessionNewParams`] and [`super::SessionAttachParams`] carry one;
//! the daemon applies it only when that request opens the session, but for
//! [`SessionSetup::surfaces`] and [`SessionSetup::system_prompt`], which it
//! also reads from an attach to a session it has loaded.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::PathBuf,
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Choices a client makes for a session the daemon opens for it.
///
/// The session owns its directories and the parts it leaves out but
/// questions: it saves them, and a reopen adds the opening request's to the
/// saved ones, so a later client can narrow a session, never widen it. The
/// opening client owns its MCP servers, whether it shows questions and
/// draws surfaces, and whether its host runs the session's children: a
/// reopened session has those its opening request names, and none when a
/// prompt reopens it.
///
/// That holds across the daemon's reopens. A host that opens the session
/// file in its own process does not keep it yet: `rho acp`'s
/// `session/load` and `session/resume` save the session with that
/// process's own flags and directories, and the terminal UI keeps what a
/// session saved but does not save its own `--no-*` flags.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): make SessionSetup #[non_exhaustive] and build it with SessionSetup::default() plus with_* setters, so later fields are additive for Rust clients.
///
/// Its fields are public and it is exhaustive, so each field a minor adds
/// (`system_prompt`, `model`, `surface_components`) breaks a struct literal
/// that does not end in `..SessionSetup::default()`; build it that way
/// until then.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionSetup {
    /// Directories outside the workspace the session's tools may use, as
    /// `--add-dir` adds them: absolute paths to existing directories. An
    /// entry that is not one is [`crate::ErrorCode::InvalidParams`], naming
    /// it, and the session does not open. One the workspace or another
    /// entry already holds is folded in. The session saves them; a reopen
    /// keeps the saved ones that still exist and adds these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_directories: Vec<PathBuf>,
    /// MCP servers the client provides, which the session connects next to
    /// those in config; one replaces a config server of the same name. An
    /// entry the daemon cannot connect safely, such as plain HTTP to a host
    /// other than this machine, is not connected, yet still replaces the
    /// config server of its name. When a name repeats, the last entry wins.
    /// These servers may not sample the user's model. The session does not
    /// save them, since their `env` and `headers` may hold secrets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<McpServer>,
    /// Parts of the session left out, as `rho`'s `--no-tools`,
    /// `--no-system-prompt`, and `--no-subagents` leave them out, and
    /// questions a client cannot show. The session saves all but
    /// [`SessionPart::Questions`] and [`SessionPart::Saving`]; a reopen
    /// leaves out the saved parts and these, except
    /// [`SessionPart::Saving`], which only a new session takes.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub without: BTreeSet<SessionPart>,
    /// Who runs the children the session's `agent` tool starts: the daemon,
    /// when absent, or the client's host. Like the MCP servers that host
    /// threads go through, it is the opening client's and never saved.
    #[serde(default, skip_serializing_if = "ChildThreads::is_daemon")]
    pub child_threads: ChildThreads,
    /// What the daemon does when the session's background work finishes
    /// while no turn runs: nothing, when absent, or a turn of its own. Like
    /// [`Self::child_threads`], it is the opening client's and never saved.
    #[serde(default, skip_serializing_if = "IdleWake::is_never")]
    pub idle_wake: IdleWake,
    /// Whether the session may open before its model's auth profile has
    /// usable credentials: not, when absent, so the open fails with
    /// [`crate::ErrorCode::SignInRequired`], or signed out. Like
    /// [`Self::child_threads`], it is the opening client's and never saved.
    #[serde(default, skip_serializing_if = "SignIn::is_required")]
    pub sign_in: SignIn,
    /// Whether the client draws A2UI surfaces: not, when absent, so the
    /// session has no `ui` tool. Like [`Self::child_threads`], it is the
    /// opening client's and never saved. Unlike the rest of a setup, the
    /// daemon also reads it from an attach to a session it has loaded
    /// ([`Surfaces::Drawn`]).
    #[serde(default, skip_serializing_if = "Surfaces::is_unsupported")]
    pub surfaces: Surfaces,
    /// The components of Rho's own A2UI catalog that the client draws, by
    /// name, beside those of the basic catalog. Read like
    /// [`Self::surfaces`]. While a client that draws surfaces follows the
    /// session and leaves one out, the `ui` tool doesn't offer it and
    /// refuses a call that uses it, since that client could draw nothing of
    /// the surface.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): offer `Collapsible` only to a client that names it here.
    ///
    /// It came before this field, so clients that draw it may not name it.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub surface_components: BTreeSet<String>,
    /// Retired: whether the client shows an [`crate::Ask::Secret`] with a
    /// masked input, which gave the session an `mcp_request_secret` tool.
    /// A daemon whose `request_secret` tool replaced that one ignores it;
    /// set [`Self::session_secret_asks`] instead.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): remove secret_asks with Ask::Secret; session_secret_asks is the only secret capability.
    ///
    /// Clients that predate [`Self::session_secret_asks`] still send it, so
    /// it stays until the ask it names goes.
    #[serde(default, skip_serializing_if = "SecretAsks::is_unsupported")]
    pub secret_asks: SecretAsks,
    /// Whether the client shows an [`crate::Ask::SessionSecret`] with a
    /// masked input: not, when absent, so the session's agent has no
    /// `request_secret` tool. A session that leaves out
    /// [`SessionPart::Questions`] has none either. Like
    /// [`Self::child_threads`], it is the opening client's and never saved.
    #[serde(default, skip_serializing_if = "SecretAsks::is_unsupported")]
    pub session_secret_asks: SecretAsks,
    /// Instructions the client gives the session's model at system level,
    /// as an ACP host's `systemPrompt` does: Rho's own prompt alone, when
    /// absent. One without text, or in a mode the daemon does not know, is
    /// [`crate::ErrorCode::InvalidParams`], and the session does not open.
    /// The session saves the last one a request brought: a reopen without
    /// one keeps it, and one with another replaces it. Unlike the rest of a
    /// setup, the daemon also reads it from an attach to a session it has
    /// loaded, which takes it from its next turn: a turn under way keeps
    /// the prompt it started with. A daemon that names
    /// [`crate::DaemonFeature::SystemPrompts`] applies it; an earlier one
    /// ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<SystemPrompt>,
    /// The model a new session opens on in place of the conversation model,
    /// as `rho --model` names one: the session opens as if a
    /// [`super::SessionChange::Model`] with `setup` had switched it to
    /// `model` as it opened, so it keeps that model as its own, and a
    /// model that change would refuse fails the open with
    /// [`crate::ErrorCode::InvalidParams`], while one that cannot be
    /// applied, as when its prompt file is broken, fails it with
    /// [`crate::ErrorCode::SessionOpenFailed`]. A session opens on it even while
    /// [`super::CONVERSATION_MODEL`] is unset, where one without it, on a
    /// session that would run on the conversation model, fails with
    /// [`crate::ErrorCode::ModelRequired`]. With [`Self::sign_in`] `later`,
    /// a model whose auth has no usable credentials opens signed out, as
    /// the conversation model would. Only a new session takes it: a fork
    /// keeps the model of the session it forks, and a reopened session runs
    /// on the model it saved, or the conversation model. A daemon applies it only when it names
    /// [`super::DaemonFeature::SetupModels`]; to another, send the change
    /// after the open instead. A session on another runtime than rho's takes
    /// only that runtime's own models; rho 3.30 and earlier ignore the model
    /// there and open on the runtime's default, as the response's options
    /// show, so send the change after the open then too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<SetupModel>,
}

/// The model a [`SessionSetup::model`] opens a session on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SetupModel {
    pub model: super::ModelRef,
    /// As [`super::SessionChange::Model`]'s `auth`: the auth profile to
    /// run `model` on, as `--auth` names one; absent, one of the
    /// provider's that has credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<String>,
}

impl SetupModel {
    /// `model` on an auth the daemon picks.
    pub fn new(model: super::ModelRef) -> Self {
        Self { model, auth: None }
    }

    /// `model` on `auth`.
    pub fn with_auth(mut self, auth: impl Into<String>) -> Self {
        self.auth = Some(auth.into());
        self
    }
}

impl SessionSetup {
    /// Whether this asks for nothing, so the wire leaves it out.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Who runs a session's child agents. The daemon reads it, so it has no
/// `Unknown`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChildThreads {
    /// The daemon runs them as subagents of the session.
    #[default]
    Daemon,
    /// The client's host runs them as its own threads, as T3 Code does: the
    /// session's `agent` and `agents` tools delegate through the
    /// `delegate_task`, `task_status`, and `task_cancel` tools of the
    /// host's `t3-code` MCP server, which the setup's
    /// [`SessionSetup::mcp_servers`] provides. While that server or one of
    /// its tools is missing, every `agent` call fails rather than run the
    /// child in the daemon.
    Host,
}

impl ChildThreads {
    /// Whether the daemon runs the children, so the wire leaves it out.
    pub fn is_daemon(&self) -> bool {
        *self == Self::Daemon
    }
}

/// What the daemon does when a session's background work (a subagent, a
/// workflow run or a background process) finishes while none of its turns
/// runs. The daemon reads it, so it has no `Unknown`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IdleWake {
    /// Nothing. A prompt's turn stays open until the background work it
    /// started and every subagent of the session finish, so the result
    /// reaches the model within that turn; a result of older work waits
    /// for the session's next prompt.
    #[default]
    Never,
    /// The daemon starts a turn that gives the model the result, as the
    /// terminal UI does. A prompt's turn ends while the work it started
    /// runs on. A subagent's request that its parent act starts such a
    /// turn too, and so does a turn the session started in another session
    /// through session control that ends or asks a question; the
    /// subagent's informational messages go with the session's next
    /// provider request.
    /// For a client that follows the session's events and shows a turn it
    /// did not send. A session whose host runs its children
    /// ([`ChildThreads::Host`]) is woken through that host instead.
    Turn,
}

impl IdleWake {
    /// Whether the daemon never wakes the session, so the wire leaves it
    /// out.
    pub fn is_never(&self) -> bool {
        *self == Self::Never
    }
}

/// When a session's model needs credentials. The daemon reads it, so it has
/// no `Unknown`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SignIn {
    /// To open: a session without them does not open.
    #[default]
    Required,
    /// From its first turn: a session without them opens signed out, as the
    /// terminal UI starts, and its turns fail on the missing credentials
    /// until a sign-in.
    Later,
}

impl SignIn {
    /// Whether the session needs credentials to open, so the wire leaves
    /// it out.
    pub fn is_required(&self) -> bool {
        *self == Self::Required
    }
}

/// Whether a client draws the A2UI surfaces a session's `ui` tool shows
/// ([`crate::ToolContent::Surface`]). The daemon reads it, so it has no
/// `Unknown`.
///
/// A client asks for surfaces instead of declining them, so a client that
/// has never heard of them gets a session without the `ui` tool, and a
/// daemon that has never heard of them ignores the field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Surfaces {
    /// The client draws none: a session it opens has no `ui` tool.
    #[default]
    Unsupported,
    /// The client draws them and sends what the user does on one with
    /// [`super::SESSION_SURFACE_ACTION`]: a session it opens has the `ui`
    /// tool. An attach to a session the daemon has loaded does not change
    /// the session's tools, but one that says this counts the client among
    /// those the user can act on a surface in: a `ui` call that waits for
    /// the user is refused while no such client follows the session.
    Drawn,
}

impl Surfaces {
    /// Whether the client draws none, so the wire leaves it out.
    pub fn is_unsupported(&self) -> bool {
        *self == Self::Unsupported
    }
}

/// Whether a client shows a kind of secret ask:
/// [`SessionSetup::session_secret_asks`] for [`crate::Ask::SessionSecret`],
/// [`SessionSetup::secret_asks`] for [`crate::Ask::Secret`].
///
/// A client asks for them, so one that has never heard of them gets a
/// session whose agent cannot ask, and a daemon that has never heard of
/// them ignores the field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SecretAsks {
    /// The client does not show this kind of secret ask: a session it
    /// opens does not ask with it.
    #[default]
    Unsupported,
    /// The client shows a secret ask masked and answers it with
    /// [`crate::InputAnswer::Secret`].
    Shown,
}

impl SecretAsks {
    /// Whether the client shows none, so the wire leaves it out.
    pub fn is_unsupported(&self) -> bool {
        *self == Self::Unsupported
    }
}

/// Instructions a client gives a session's model at system level
/// ([`SessionSetup::system_prompt`]). Built with [`SystemPrompt::new`], so a
/// later minor can add an optional field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SystemPrompt {
    /// How the instructions combine with Rho's own prompt.
    pub mode: SystemPromptMode,
    /// The instructions.
    pub text: String,
}

impl SystemPrompt {
    pub fn new(mode: SystemPromptMode, text: impl Into<String>) -> Self {
        Self {
            mode,
            text: text.into(),
        }
    }
}

/// How a client's [`SystemPrompt`] combines with Rho's own prompt. Neither
/// mode changes the session's tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SystemPromptMode {
    /// After Rho's whole prompt.
    Append,
    /// In place of Rho's default instructions: its base prompt, a per-model
    /// prompt file, and its tool-usage guidance. What describes the
    /// session's workspace and environment stays: the working directory,
    /// the running model and the advisor's, MCP and OpenAPI context,
    /// `AGENTS.md` files, the skill listing, and the instructions an agent
    /// definition adds to Rho's prompt.
    Override,
}

/// A part of a session a client can leave out.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionPart {
    /// The tools: the model is offered none, as with `--no-tools`.
    Tools,
    /// Rho's system prompt, with the workspace's `AGENTS.md` and skills, as
    /// with `--no-system-prompt`.
    SystemPrompt,
    /// The tools that start subagents, as with `--no-subagents`.
    Subagents,
    /// Questions to the user: the session has no questionnaire tool, and an
    /// MCP server's question is declined, for a client that cannot show
    /// [`crate::Ask::Question`]. It only shapes what the session offers its
    /// model: which connections may answer a request is decided by the
    /// [`crate::ClientCapability::Answer`] each declared, not by this.
    Questions,
    /// The session's file, as with `--no-save`: the session lives in the
    /// daemon's memory alone. The daemon keeps it while a client follows it
    /// or it has work under way, and discards it once it sits idle, as it
    /// does a session that took no prompt; a daemon restart loses it. Only
    /// a new session takes this: reopening a saved one without its file is
    /// [`crate::ErrorCode::InvalidParams`].
    Saving,
}

/// An MCP server a client provides, by how the daemon reaches it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "transport", rename_all = "snake_case")]
#[non_exhaustive]
pub enum McpServer {
    /// A process the daemon starts and talks to over its stdin and stdout.
    Stdio {
        /// The server's name, which its tools are listed under.
        name: String,
        /// The program to run.
        command: PathBuf,
        /// The program's arguments, after its name.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
        /// Variables the process gets on top of the session's environment,
        /// by name.
        #[serde(default, skip_serializing_if = "SecretMap::is_empty")]
        env: SecretMap,
    },
    /// A server the daemon reaches over Streamable HTTP: HTTPS, or plain
    /// HTTP only to this machine.
    Http {
        /// The server's name, which its tools are listed under.
        name: String,
        /// The server's endpoint, such as `https://example.com/mcp`.
        url: String,
        /// Headers every request to the server carries, such as its
        /// `Authorization`, by name.
        #[serde(default, skip_serializing_if = "SecretMap::is_empty")]
        headers: SecretMap,
    },
}

/// Values by name that may be secrets, such as an MCP server's environment
/// variables and headers. Its `Debug` shows only the names, so the daemon
/// never logs a value.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct SecretMap(BTreeMap<String, String>);

impl SecretMap {
    /// Whether this holds no values, so the wire leaves it out.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Every value, by name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }
}

impl FromIterator<(String, String)> for SecretMap {
    fn from_iter<I: IntoIterator<Item = (String, String)>>(values: I) -> Self {
        Self(values.into_iter().collect())
    }
}

impl IntoIterator for SecretMap {
    type Item = (String, String);
    type IntoIter = std::collections::btree_map::IntoIter<String, String>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// Shows only the names: the values may be secrets.
impl fmt::Debug for SecretMap {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_set().entries(self.0.keys()).finish()
    }
}

#[cfg(test)]
#[path = "setup_tests.rs"]
mod tests;
