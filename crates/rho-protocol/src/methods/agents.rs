//! The agents a session would load, as the TUI's `/agents` shows them, and
//! changing what the user may change: the model override of an internal or
//! plugin agent, and the user's own agent files.
//!
//! Every method acts on the daemon's machine. As for `rho/plugins/*`, the
//! params' workspace picks the project and the client's environment its
//! trust; without a workspace the daemon user's home stands in, which
//! leaves only the user's and the plugins' agents. Each request reads the
//! agent files again. A daemon that predates these methods answers
//! [`crate::ErrorCode::MethodNotFound`].
//!
//! Creating an agent is not a method: a client sends the prompt
//! `/agents create` to a session, whose model asks what the agent is for
//! and writes the file.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{AgentRuntime, ClientEnvironment, ConfigRevision, ModelSelection, ReasoningLevel};

/// List every agent a session in the params' workspace would load, the
/// winner of each id, highest precedence first, and the definition files
/// discovery skipped. A definition another tier shadows is not listed.
pub const AGENTS_LIST: &str = "rho/agents/list";

/// Set or clear an agent's model override, its `[internal_agents.<id>]`
/// table of the daemon's `config.toml`, as `/agents` does. Only an agent
/// whose [`AgentInfo::access`] is [`AgentAccess::Internal`] or
/// [`AgentAccess::ModelOnly`] takes one; any other is
/// [`crate::ErrorCode::AgentNotEditable`]. The change reaches sessions as
/// any change of `config.toml` does: the advisor's, compaction's, and
/// session-title's from a loaded session's next turn, prompt-suggestion's
/// from the next suggestion, any other agent's from the next session
/// opened. A change to
/// a key `rho/config/get` lists, such as the advisor's model, is sent as
/// [`super::CONFIG_CHANGED`]. Needs capability `answer`.
pub const AGENTS_MODEL_SET: &str = "rho/agents/model/set";

/// Read the whole definition file of an agent, with the revision
/// [`AGENTS_FILE_SET`] and [`AGENTS_FILE_DELETE`] send back. Any agent
/// with a file reads, editable or not, and a built-in agent reads as the
/// text rho embeds. An internal agent has no file:
/// [`crate::ErrorCode::AgentNotEditable`].
pub const AGENTS_FILE_GET: &str = "rho/agents/file/get";

/// Replace the definition file of one of the user's agents, an agent whose
/// [`AgentInfo::access`] is [`AgentAccess::Editable`], as the `/agents`
/// editor saves it. The text must define the same agent and pass the
/// editor's checks; it is written as sent, atomically, only while the file
/// still has the params' revision and is still a regular file in its agent
/// directory. Every loaded session that delegates is told, as the TUI tells
/// its own. Needs capability `answer`.
pub const AGENTS_FILE_SET: &str = "rho/agents/file/set";

/// Delete the definition file of one of the user's agents, as `/agents`
/// does: the request is the confirmation, so a client asks its user first.
/// A definition of a lower precedence tier, if any, then applies
/// ([`AgentsFileDeleteResponse::revealed`]). Every loaded session that
/// delegates is told. Needs capability `answer`.
pub const AGENTS_FILE_DELETE: &str = "rho/agents/file/delete";

/// Params of [`AGENTS_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AgentsListParams {
    /// The directory a session would open in, whose project's agents are
    /// listed with the user's. Absent, the daemon user's home directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// The asking client's environment, whose `RHO_TRUST_PROJECT_AGENTS`
    /// decides whether the project's agent files load, and
    /// `RHO_TRUST_PROJECT_PLUGINS` whether its plugins' agents do, as for a
    /// session that client opens. Absent, neither does.
    #[serde(default, skip_serializing_if = "ClientEnvironment::is_empty")]
    pub environment: ClientEnvironment,
}

impl AgentsListParams {
    /// Builds it from each of its fields.
    pub fn new(workspace: Option<PathBuf>, environment: ClientEnvironment) -> Self {
        Self {
            workspace,
            environment,
        }
    }
}

/// Result of [`AGENTS_LIST`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AgentsListResponse {
    /// Every agent, highest precedence origin first: workflow, project,
    /// `~/.rho/agents`, `~/.agents/agents`, project plugins, user plugins,
    /// built-in, internal; by id within an origin.
    pub agents: Vec<AgentInfo>,
    /// The definition files discovery skipped, in load order. The id a
    /// skipped file claims stays unavailable from its tier down, so a
    /// lower tier's agent of that id is not listed either.
    pub skipped: Vec<SkippedAgentFile>,
}

impl AgentsListResponse {
    /// Builds it from each of its fields.
    pub fn new(agents: Vec<AgentInfo>, skipped: Vec<SkippedAgentFile>) -> Self {
        Self { agents, skipped }
    }
}

/// One agent, as the `/agents` detail pane shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AgentInfo {
    pub id: String,
    pub origin: AgentOrigin,
    /// Its definition file on the daemon's machine; absent for a built-in
    /// or internal agent, which rho embeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// The name of the plugin that ships it, for a plugin origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    /// What the user may change.
    pub access: AgentAccess,
    /// The runtime its definition names.
    pub runtime: AgentRuntime,
    /// The runtimes a session can run it on, each one [`super::SESSION_NEW`]
    /// takes with it as `runtime` and `agent`. Absent from a daemon that
    /// predates the field, whose sessions run it on [`Self::runtime`] alone,
    /// and for an agent no session runs as, such as an internal one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runtimes: Vec<AgentRuntime>,
    pub description: String,
    /// The model its definition names. An internal agent's is
    /// [`AgentModelPolicy::Inherit`]: it runs on its override, or else on
    /// the conversation model unless [`Self::requires_own_model`].
    pub model: AgentModel,
    /// Its `[internal_agents.<id>]` override, when one applies or is
    /// refused. An entry for an id rho reserves, such as a built-in agent,
    /// never applies and is not listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<AgentModelOverride>,
    /// An internal agent that runs only on its own override, never on the
    /// conversation model; it stays off until one is set, and its override
    /// cannot be cleared through [`AGENTS_MODEL_SET`].
    pub requires_own_model: bool,
    /// An internal agent whose override may name the Claude Code CLI
    /// ([`ModelSelection::ClaudeCli`]). The daemon still offers it only
    /// where it can run the CLI.
    pub accepts_claude_cli: bool,
    /// The reasoning level it runs at, override included; absent, it
    /// inherits its starter's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningLevel>,
    pub tools: AgentTools,
    /// Whether it runs in fast mode, override included.
    pub fast: bool,
    /// Whether a Claude CLI agent reads the user's own Claude Code
    /// configuration; always false on other runtimes.
    pub inherits_claude_config: bool,
    pub prompt: AgentPrompt,
}

impl AgentInfo {
    /// Builds it from each of its fields but [`Self::runtimes`], which are
    /// none until [`Self::with_runtimes`] sets them.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: String,
        origin: AgentOrigin,
        path: Option<PathBuf>,
        plugin: Option<String>,
        access: AgentAccess,
        runtime: AgentRuntime,
        description: String,
        model: AgentModel,
        model_override: Option<AgentModelOverride>,
        requires_own_model: bool,
        accepts_claude_cli: bool,
        reasoning: Option<ReasoningLevel>,
        tools: AgentTools,
        fast: bool,
        inherits_claude_config: bool,
        prompt: AgentPrompt,
    ) -> Self {
        Self {
            id,
            origin,
            path,
            plugin,
            access,
            runtime,
            runtimes: Vec::new(),
            description,
            model,
            model_override,
            requires_own_model,
            accepts_claude_cli,
            reasoning,
            tools,
            fast,
            inherits_claude_config,
            prompt,
        }
    }

    /// The agent, which sessions run on `runtimes` ([`Self::runtimes`]).
    #[must_use]
    pub fn with_runtimes(self, runtimes: Vec<AgentRuntime>) -> Self {
        Self { runtimes, ..self }
    }
}

/// Where an agent's definition comes from, which also orders precedence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentOrigin {
    /// Reserved agents rho runs itself, such as the advisor and the
    /// session titler; no file defines them.
    Internal,
    /// Agents rho ships.
    BuiltIn,
    /// An enabled user plugin (`~/.agents/plugins`).
    UserPlugin,
    /// An enabled plugin of the workspace's project the client trusts.
    ProjectPlugin,
    /// `~/.agents/agents`, shared with other agent harnesses.
    AgentsHome,
    /// `~/.rho/agents`.
    RhoHome,
    /// A `.agents/agents` of the workspace's project the client trusts.
    Project,
    /// Beside a workflow entry; only a workflow's plan loads these.
    Workflow,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What the user may change of an agent, as `/agents` decides it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentAccess {
    /// One of the user's files (`~/.rho/agents` or the project's
    /// `.agents/agents`): [`AGENTS_FILE_SET`] and [`AGENTS_FILE_DELETE`].
    Editable,
    /// A plugin agent on rho's runtime: only its model override
    /// ([`AGENTS_MODEL_SET`]).
    ModelOnly,
    /// An internal agent: only its model override ([`AGENTS_MODEL_SET`]).
    Internal,
    /// Nothing: a built-in, shared, or workflow agent, or a plugin agent on
    /// another runtime.
    ReadOnly,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// The model an agent's definition names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AgentModel {
    pub policy: AgentModelPolicy,
    /// The provider it pins; absent for [`AgentModelPolicy::Inherit`], on
    /// another runtime than rho's, or when the model alone is named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The model it names; absent for [`AgentModelPolicy::Inherit`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The auth profile it pins, such as `xai-oauth`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<String>,
}

impl AgentModel {
    /// Builds it from each of its fields.
    pub fn new(
        policy: AgentModelPolicy,
        provider: Option<String>,
        model: Option<String>,
        auth: Option<String>,
    ) -> Self {
        Self {
            policy,
            provider,
            model,
            auth,
        }
    }
}

/// How an agent's definition picks its model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentModelPolicy {
    /// Runs on its starter's model.
    Inherit,
    /// Runs on the named model when its starter can reach it, else on its
    /// starter's.
    Prefer,
    /// Runs only on the named model.
    Require,
    /// Runs on the named model; the starter may choose another per call.
    Select,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// An agent's `[internal_agents.<id>]` override.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AgentModelOverride {
    /// The model, as `rho/config/get` reads a model setting: an `@alias`
    /// model keeps its alias.
    pub model: ModelSelection,
    /// Its reasoning level; absent, the agent's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningLevel>,
    /// Why the override cannot apply, such as a Claude CLI model for a
    /// plugin agent, so a delegated run of the agent fails until it is
    /// changed or cleared; absent when it applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl AgentModelOverride {
    /// Builds it from each of its fields.
    pub fn new(
        model: ModelSelection,
        reasoning: Option<ReasoningLevel>,
        problem: Option<String>,
    ) -> Self {
        Self {
            model,
            reasoning,
            problem,
        }
    }
}

/// The tools an agent may use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentTools {
    /// Every tool of its runtime (`tools: all`).
    All,
    /// Only `names`, as its definition spells them; none when empty.
    Only { names: Vec<String> },
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// An agent's prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AgentPrompt {
    pub policy: AgentPromptPolicy,
    /// The prompt body; may be empty.
    pub text: String,
}

impl AgentPrompt {
    /// Builds it from each of its fields.
    pub fn new(policy: AgentPromptPolicy, text: String) -> Self {
        Self { policy, text }
    }
}

/// How an agent's prompt combines with rho's system prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentPromptPolicy {
    /// Appended to the system prompt.
    Extend,
    /// Replaces the system prompt.
    Replace,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A definition file discovery skipped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SkippedAgentFile {
    /// The file, or the agent directory that could not be read.
    pub path: PathBuf,
    /// The frontmatter field at fault, when one is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// Why it was skipped.
    pub message: String,
}

impl SkippedAgentFile {
    /// Builds it from each of its fields.
    pub fn new(path: PathBuf, field: Option<String>, message: String) -> Self {
        Self {
            path,
            field,
            message,
        }
    }
}

/// Params of [`AGENTS_MODEL_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AgentsModelSetParams {
    /// The agent, by [`AgentInfo::id`].
    pub id: String,
    /// The model to run it on. A Claude CLI model is refused with
    /// [`crate::ErrorCode::InvalidParams`] unless the agent
    /// [`AgentInfo::accepts_claude_cli`]. A Rho model keeps the override's
    /// auth while its provider stays, else takes the provider's default, as
    /// `rho/config/set` does. Absent clears the override, so the agent runs
    /// on the model its definition names, or an internal agent on the
    /// conversation model; refused with
    /// [`crate::ErrorCode::InvalidParams`] for an agent that
    /// [`AgentInfo::requires_own_model`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelSelection>,
    /// The override's reasoning level, fitted to the levels the model
    /// takes, and dropped for a model that takes none. Absent, the agent's
    /// own. Only with a model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningLevel>,
    /// The directory a session would open in, which decides the agent the
    /// id names. Absent, the daemon user's home directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// The asking client's environment, whose project trust decides the
    /// agent the id names, as for [`AGENTS_LIST`].
    #[serde(default, skip_serializing_if = "ClientEnvironment::is_empty")]
    pub environment: ClientEnvironment,
}

impl AgentsModelSetParams {
    /// Builds it from each of its fields.
    pub fn new(
        id: String,
        model: Option<ModelSelection>,
        reasoning: Option<ReasoningLevel>,
        workspace: Option<PathBuf>,
        environment: ClientEnvironment,
    ) -> Self {
        Self {
            id,
            model,
            reasoning,
            workspace,
            environment,
        }
    }
}

/// Result of [`AGENTS_MODEL_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AgentsModelSetResponse {
    /// The agent as [`AGENTS_LIST`] now lists it.
    pub agent: AgentInfo,
}

impl AgentsModelSetResponse {
    /// Builds it from each of its fields.
    pub fn new(agent: AgentInfo) -> Self {
        Self { agent }
    }
}

/// Params of [`AGENTS_FILE_GET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AgentsFileGetParams {
    /// The agent, by [`AgentInfo::id`].
    pub id: String,
    /// As [`AgentsModelSetParams::workspace`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// As [`AgentsModelSetParams::environment`].
    #[serde(default, skip_serializing_if = "ClientEnvironment::is_empty")]
    pub environment: ClientEnvironment,
}

impl AgentsFileGetParams {
    /// Builds it from each of its fields.
    pub fn new(id: String, workspace: Option<PathBuf>, environment: ClientEnvironment) -> Self {
        Self {
            id,
            workspace,
            environment,
        }
    }
}

/// Result of [`AGENTS_FILE_GET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AgentsFileGetResponse {
    /// The file; absent for a built-in agent, whose text rho embeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// The file's whole text.
    pub text: String,
    /// Send it with the next [`AGENTS_FILE_SET`] or [`AGENTS_FILE_DELETE`].
    /// It changes with any byte of the file.
    pub revision: ConfigRevision,
}

impl AgentsFileGetResponse {
    /// Builds it from each of its fields.
    pub fn new(path: Option<PathBuf>, text: String, revision: ConfigRevision) -> Self {
        Self {
            path,
            text,
            revision,
        }
    }
}

/// Params of [`AGENTS_FILE_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AgentsFileSetParams {
    /// The agent, by [`AgentInfo::id`]; it must be
    /// [`AgentAccess::Editable`], else
    /// [`crate::ErrorCode::AgentNotEditable`].
    pub id: String,
    /// The file's new text. Text that does not parse, defines another id,
    /// or fails the editor's checks (a description, a body for a replaced
    /// prompt, fast mode only where the model serves it, a tool for an
    /// Antigravity agent) is refused with
    /// [`crate::ErrorCode::AgentInvalid`] naming the problem.
    pub text: String,
    /// The revision the text replaces. A stale one, or another rho process
    /// holding the file's edit lock, is
    /// [`crate::ErrorCode::ConfigConflict`].
    pub revision: ConfigRevision,
    /// As [`AgentsModelSetParams::workspace`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// As [`AgentsModelSetParams::environment`].
    #[serde(default, skip_serializing_if = "ClientEnvironment::is_empty")]
    pub environment: ClientEnvironment,
}

impl AgentsFileSetParams {
    /// Builds it from each of its fields.
    pub fn new(
        id: String,
        text: String,
        revision: ConfigRevision,
        workspace: Option<PathBuf>,
        environment: ClientEnvironment,
    ) -> Self {
        Self {
            id,
            text,
            revision,
            workspace,
            environment,
        }
    }
}

/// Result of [`AGENTS_FILE_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AgentsFileSetResponse {
    /// The file written.
    pub path: PathBuf,
    /// The file's revision with the new text.
    pub revision: ConfigRevision,
}

impl AgentsFileSetResponse {
    /// Builds it from each of its fields.
    pub fn new(path: PathBuf, revision: ConfigRevision) -> Self {
        Self { path, revision }
    }
}

/// Params of [`AGENTS_FILE_DELETE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AgentsFileDeleteParams {
    /// The agent, by [`AgentInfo::id`]; it must be
    /// [`AgentAccess::Editable`], else
    /// [`crate::ErrorCode::AgentNotEditable`].
    pub id: String,
    /// The revision the client last read; a stale one is
    /// [`crate::ErrorCode::ConfigConflict`]. Absent, the file is deleted
    /// whatever it holds, as `/agents` deletes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<ConfigRevision>,
    /// As [`AgentsModelSetParams::workspace`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// As [`AgentsModelSetParams::environment`].
    #[serde(default, skip_serializing_if = "ClientEnvironment::is_empty")]
    pub environment: ClientEnvironment,
}

impl AgentsFileDeleteParams {
    /// Builds it from each of its fields.
    pub fn new(
        id: String,
        revision: Option<ConfigRevision>,
        workspace: Option<PathBuf>,
        environment: ClientEnvironment,
    ) -> Self {
        Self {
            id,
            revision,
            workspace,
            environment,
        }
    }
}

/// Result of [`AGENTS_FILE_DELETE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AgentsFileDeleteResponse {
    /// The file deleted.
    pub path: PathBuf,
    /// The origin of the definition of the same id that now applies, which
    /// the deleted file shadowed; absent when the id is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revealed: Option<AgentOrigin>,
}

impl AgentsFileDeleteResponse {
    /// Builds it from each of its fields.
    pub fn new(path: PathBuf, revealed: Option<AgentOrigin>) -> Self {
        Self { path, revealed }
    }
}

#[cfg(test)]
#[path = "agents_tests.rs"]
mod tests;
