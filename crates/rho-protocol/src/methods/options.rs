//! A session's options: the settings a client may change between turns,
//! the choices it offers for each, and the commands a prompt may start
//! with. Frontends render them as the session's model picker, reasoning
//! and fast-mode controls, permission mode, and command menu: ACP's config
//! options and `available_commands_update` (#1670), and the TUI's `/model`,
//! reasoning, `/fast`, and `/permissions` (#1667).
//!
//! [`super::SessionNewResponse`] and [`super::SessionAttachResponse`] carry
//! them, and [`super::SessionEvent::OptionsChanged`] replaces them whenever
//! they change: after [`SESSION_CONFIGURE`], a turn's end, which may leave
//! new commands behind, a plan approval's mode switch, or a credential write
//! that changes the models a session may switch to.

use std::{collections::BTreeMap, path::PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{AgentRuntime, PermissionMode, SessionId};

/// Change a loaded session. With [`super::DaemonFeature::StartedSessionsInherit`],
/// changes for sessions it starts need `answer` and apply immediately.
/// Other changes during a turn, waiting for input included, wait for it to end,
/// then apply (#1685) in the order the daemon took them,
/// each before any turn a later prompt starts. The session keeps the change
/// with its file, so it outlasts the daemon unloading the session. A
/// session the daemon has not loaded is
/// [`crate::ErrorCode::SessionNotLoaded`]; one being deleted is
/// [`crate::ErrorCode::SessionBusy`]. A change that fails as it applies is
/// [`crate::ErrorCode::InternalError`].
pub const SESSION_CONFIGURE: &str = "rho/session/configure";

/// Params of [`SESSION_CONFIGURE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionConfigureParams {
    pub session: SessionId,
    /// One change per request, so an error names the change it refuses.
    pub change: SessionChange,
}

/// Remove the loaded session's override and follow its starter again,
/// immediately. Requires `answer` and [`super::DaemonFeature::StartedSessionsInherit`].
/// Without a local starter this is [`crate::ErrorCode::InvalidParams`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): move SESSION_STARTED_INHERIT into SessionChange.
///
/// The wire's change list is closed in 1.x. Until then use this method.
pub const SESSION_STARTED_INHERIT: &str = "rho/session/started/inherit";

/// Params of [`SESSION_STARTED_INHERIT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionStartedInheritParams {
    pub session: SessionId,
}

/// Result of [`SESSION_STARTED_INHERIT`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionStartedInheritResponse {}

/// One change to a loaded session: a setting, or
/// an edit to its context or to where its conversation continues from. A setting's value must be one the session's
/// [`SessionOptions`] offers; any other is [`crate::ErrorCode::InvalidParams`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionChange {
    /// Switch to `model`, one of [`ModelOptions::available`]. The session
    /// keeps its reasoning level, or refuses a model that cannot.
    ///
    /// A switch to another model of a Rho session with a reply since its
    /// first turn or its last handoff hands the conversation off first, as a
    /// compaction with the trigger [`super::CompactionTrigger::Handoff`] and
    /// its [`super::SessionEvent::Handoff`]; one that keeps the model, as on
    /// another auth, keeps the history. A handoff that does not complete
    /// answers [`crate::ErrorCode::HandoffFailed`], the session still on its
    /// model.
    Model {
        model: ModelRef,
        /// The auth profile to run `model` on, as `--auth` names one: a
        /// profile `model`'s provider takes. When absent, the session keeps
        /// its auth if the provider takes it, else picks one that has
        /// credentials.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auth: Option<String>,
        /// Whether the change sets the session up as it opens, as a launch
        /// flag or a host's setup does, rather than switching its model.
        /// A switch that moves the session to another model tells its
        /// clients which prompt file it now runs on, in a
        /// [`super::SessionEvent::Notice`]; a setup change does not.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        setup: bool,
    },
    /// Switch to `model` as [`Self::Model`] does, only if the session's
    /// current or last prompted turn is a `/compact` that reduced the
    /// conversation. Queued behind that turn like any change, it applies once
    /// the turn ends having compacted and is dropped otherwise, leaving the
    /// session's options as they were. A host sends it once a `/compact` it
    /// asked for started, to return to the model the session compacted from,
    /// so the switch back outlives the host and a change queued after it
    /// still applies last. Its switch hands off as [`Self::Model`]'s does,
    /// which a compaction just before leaves nothing to do.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): remove SessionChange::ModelAfterCompaction; Model hands off.
    ///
    /// Kept so a 1.x client that compacts before a switch back keeps
    /// working; a [`Self::Model`] change now carries the conversation over
    /// on its own.
    ModelAfterCompaction {
        model: ModelRef,
        /// As [`Self::Model`]'s `auth`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auth: Option<String>,
    },
    /// Spend `level`, one of [`ReasoningOptions::available`], on later turns.
    Reasoning { level: ReasoningLevel },
    /// Turn fast mode on or off. Turning it on needs a model that has it
    /// ([`SessionOptions::fast_mode`] present); off always applies.
    FastMode { enabled: bool },
    /// Request up to 24 hours of reasoning per user turn on this loaded
    /// session only. Send only when [`super::SessionEvent::PersistentReasoning`]
    /// advertises support, or require configure success before submitting a
    /// draft to a new session. Does not change the ordinary reasoning level.
    PersistentReasoning { enabled: bool },
    /// Gate later turns' tool calls with `mode`.
    PermissionMode { mode: PermissionMode },
    /// Open the sessions this session starts through session control (the
    /// `sessions` tool's `new`, which names it as
    /// [`super::SessionNewParams::parent`]) in `mode`, as if a person had
    /// set it on each before its first turn; absent, they take the
    /// config's. A person's client sets it; no tool rho gives the model
    /// does. The sessions this session's subagents and workflow nodes start
    /// take it too. With [`super::DaemonFeature::StartedSessionsInherit`],
    /// the whole choice follows the starter until a person changes any
    /// part here. [`SESSION_STARTED_INHERIT`] removes that override.
    /// `Unknown`, or `auto` while the config has
    /// no permission-classifier model, is
    /// [`crate::ErrorCode::InvalidParams`]. The session reports its choice as
    /// [`super::SessionEvent::StartedSessionDefaults`]. It is kept with the
    /// session apart from the session's own settings: setting it leaves the
    /// session following the config, or keeping its settings, as before.
    StartedSessionPermissionMode {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<PermissionMode>,
    },
    /// Open the sessions this session starts through session control on
    /// `model`, one of [`ModelOptions::available`], as
    /// [`Self::StartedSessionPermissionMode`] sets their mode, and carried
    /// down and kept as that one is; absent, they take the config's. A
    /// model the `new` call names itself still wins for that session, and
    /// a session whose agent names its own model, preferred or required,
    /// runs that one, and does not need `model` to resolve. Each
    /// started session runs `model` on an auth that has credentials, as a
    /// [`Self::Model`] with no `auth` picks; one it no longer resolves to
    /// fails the `new`. While the session keeps a saved choice this daemon
    /// cannot read, it is [`crate::ErrorCode::InvalidParams`]: a
    /// [`Self::StartedSessionPermissionMode`] replaces that choice first.
    /// They run on rho's own
    /// loop: it replaces a runtime [`Self::StartedSessionRuntime`] chose.
    StartedSessionModel {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<ModelRef>,
    },
    /// Open the sessions this session starts through session control on
    /// `runtime`, as its built-in agent when the `new` names no agent, and
    /// on `model`, one of the models [`super::RUNTIME_LIST`] lists for it:
    /// for rho's own loop one of [`ModelOptions::available`], for a
    /// [`super::RuntimeModels::Static`]
    /// or [`super::RuntimeModels::LastSeen`] list one that list carries,
    /// though the runtime may take others, and for an
    /// [`super::RuntimeModels::Unlisted`] runtime none. Absent, they open on
    /// the runtime's own default, which for rho's loop is the config's
    /// model. One change sets both, so no change leaves the runtime of one
    /// choice with the model of another, and it is otherwise as
    /// [`Self::StartedSessionModel`], which `runtime` `rho` is the same as:
    /// carried down and kept with the session, reported as
    /// [`StartedSessionDefaults`].
    /// `Unknown`, a model whose provider is not the runtime's, or one the
    /// runtime does not list, is [`crate::ErrorCode::InvalidParams`].
    ///
    /// The `new` call's own choices still win for its session: a `runtime`
    /// it names decides the runtime, and a chosen model of another runtime
    /// then does not apply; a `model` it names, which is rho's, replaces
    /// the chosen model and runtime. Of a `new` that names only an `agent`,
    /// an agent on its starter's model (`session_model: starter`) runs on
    /// its starter's runtime where that is rho's loop or Claude Code, one
    /// that reports to its starter (`starter_hears: reports`) on `runtime`,
    /// and any other on rho's loop. An agent the runtime so decided cannot
    /// run fails that `new` with [`crate::ErrorCode::SessionOpenFailed`],
    /// saying who decided it and why it cannot. A chosen runtime the
    /// client starting a session cannot run it on
    /// ([`super::RuntimeInfo::unavailable`]) fails that `new` with
    /// [`crate::ErrorCode::SessionOpenFailed`] and the reason, rather than
    /// open it on rho's loop. A daemon that does not name
    /// [`super::DaemonFeature::StartedSessionRuntimes`] refuses the change
    /// as [`crate::ErrorCode::InvalidParams`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add an optional `runtime` to SessionChange::StartedSessionModel, absent meaning rho's loop, and remove SessionChange::StartedSessionRuntime.
    ///
    /// A shipped variant cannot take a field in a minor, and a daemon that
    /// predates the field would ignore it and take the model alone, on rho's
    /// loop, where a new change fails to decode. Until then send this
    /// change, and [`Self::StartedSessionModel`] to a daemon that predates
    /// it.
    StartedSessionRuntime {
        runtime: AgentRuntime,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<ModelRef>,
    },
    /// Open the sessions this session starts through session control at
    /// reasoning `level`, as [`Self::StartedSessionPermissionMode`] sets
    /// their mode, and carried down and kept as that one is; absent, they
    /// take the config's. Each started session on rho's loop runs at the
    /// level its model takes nearest to `level`, as a model switch keeps
    /// the session's level, and one whose model has no reasoning to set
    /// ignores it. A session whose agent names its own reasoning level, one
    /// on its starter's model (`session_model: starter`), which reasons as
    /// its starter does, and one that runs on another runtime keep the
    /// choice only for the sessions they start. `Unknown` is [`crate::ErrorCode::InvalidParams`], and so
    /// is any level while the session keeps a saved choice this daemon
    /// cannot read: a [`Self::StartedSessionPermissionMode`] replaces that
    /// choice first. A daemon
    /// that does not name [`super::DaemonFeature::StartedSessionReasoning`]
    /// refuses it as an unknown change.
    ///
    /// The choice is saved with the session. A rho that predates the level
    /// cannot read a saved choice that holds one, and refuses to start
    /// sessions under it until a person sets their permission mode again,
    /// as with a chosen runtime; a choice with no level reads as before.
    StartedSessionReasoning {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        level: Option<ReasoningLevel>,
    },
    /// Add `text` to what the model reads from its next turn on, without a
    /// turn of its own, and save it with the session as a user row that
    /// reads `display`. Clients attached now see no event for it: the one
    /// that sent it shows its own notice, and a later reset replays the
    /// row. An empty `text` is [`crate::ErrorCode::InvalidParams`].
    Context { text: String, display: String },
    /// Read the workspace's agent definitions again and tell the model, from
    /// its next turn on, which agents it can now delegate to. A client sends
    /// it after it wrote or removed a definition. Clients see a
    /// [`super::SessionEvent::Notice`] when the model had to be told.
    AgentCatalog,
    /// Let the session's tools reach the directory at `path`, absolute, and
    /// tell the model so from its next turn on, with a saved row. A path
    /// that is not a directory, or one the session already reaches, is
    /// [`crate::ErrorCode::InvalidParams`].
    AddDirectory { path: PathBuf },
    /// Take the added directory at `path`, absolute, out of what the
    /// session's tools reach, as [`Self::AddDirectory`] let them, and tell
    /// the model so from its next turn on, with a saved row. `path` is one
    /// of [`SessionOptions::added_dirs`], which may be gone from the disk;
    /// any other is [`crate::ErrorCode::InvalidParams`]. Nothing is deleted.
    /// A daemon that does not name [`super::DaemonFeature::RemoveDirectory`]
    /// refuses it as an unknown change.
    RemoveDirectory { path: PathBuf },
    /// Read the model lists again: a client sends it after it refreshed
    /// the lists the daemon shares on disk. Every loaded session's options
    /// follow, and so does every [`super::MODEL_LIST`] subscriber.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): remove `SessionChange::ModelCatalog`; clients have the daemon fetch the lists with `rho/model/refresh`, which needs no session.
    ///
    /// The daemon now fetches the lists itself, so nothing in rho sends it;
    /// it stays so a client of this major that writes the lists still
    /// reaches the daemon.
    ModelCatalog,
    /// Continue the conversation from `node`, a node of the session's saved
    /// tree ([`super::SessionTreeRow::id`], which [`super::SESSION_TREE`]
    /// lists), as it stood there: later turns branch from it, and the nodes
    /// after it stay in the tree. The daemon then detaches every attached
    /// client as [`super::DetachReason::Lagged`]; attaching again replays
    /// the conversation up to `node`. A node the tree does not hold, or a
    /// session that has saved nothing, is
    /// [`crate::ErrorCode::InvalidParams`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): type SelectNode's node as TreeNodeId.
    ///
    /// It shipped as a string before [`super::TreeNodeId`], and a field of
    /// a variant cannot be retyped in a minor; send `id.as_str()` until then.
    SelectNode { node: String },
    /// Put back the files that the turn of workspace checkpoint
    /// `checkpoint` ([`super::TurnCheckpoint::id`], which
    /// [`super::SESSION_TREE`] lists, and [`super::SESSION_REWIND_PREVIEW`]
    /// previews) and every later turn on the conversation's current branch
    /// changed, as one plan, as far as they still hold what the last of
    /// those turns left, and, when every one was put back,
    /// continue the conversation from before that turn, as
    /// [`Self::SelectNode`] does. Before rho 3.9 it undid that turn alone.
    /// Clients see what became of each file as a
    /// [`super::SessionEvent::Notice`]. A checkpoint the session does not
    /// have, one off the current branch, a session in plan mode, or one with
    /// nothing saved is [`crate::ErrorCode::InvalidParams`].
    ///
    /// It takes the turns on the branch when it applies, so a turn that
    /// ended after a client's preview is undone too, and it answers with the
    /// session's options alone: rewind with [`super::SESSION_REWIND`], which
    /// undoes only what the preview showed and says what became of each file
    /// and of the conversation.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): remove SessionChange::RewindWorkspace; clients rewind with rho/session/rewind.
    ///
    /// A rewind is no setting, and a shipped variant can neither take the
    /// preview's tip nor answer with what the rewind did in a minor, so it
    /// stays for clients that predate [`super::SESSION_REWIND`].
    RewindWorkspace { checkpoint: String },
    /// Replace the options the session's runtime's agent opens it with, as
    /// [`super::SessionNewQuery::runtime_options`] sets them: `options`
    /// becomes the whole set, so an empty one leaves every option at the
    /// agent's default, and a client that changes one option sends the
    /// others the session has ([`super::SessionEvent::RuntimeOptions`]),
    /// also those [`super::RuntimeInfo::options`] does not list. It is
    /// refused, as
    /// [`crate::ErrorCode::InvalidParams`], as that field's options are. A
    /// session takes it only until a turn's prompt first reaches its agent,
    /// which opens the agent's session on them (a turn that fails before,
    /// as on a value the agent does not take, leaves them to change):
    /// after that, and on rho's own loop, it is
    /// [`crate::ErrorCode::EngineUnsupported`] for
    /// [`super::SessionCapability::RuntimeOptions`], whose reason names the
    /// options. Clients see the session's options as
    /// [`super::SessionEvent::RuntimeOptions`].
    RuntimeOptions { options: BTreeMap<String, String> },
}

impl SessionChange {
    /// These changes affect future children, never the running turn.
    pub fn for_started_sessions(&self) -> bool {
        matches!(
            self,
            Self::StartedSessionPermissionMode { .. }
                | Self::StartedSessionModel { .. }
                | Self::StartedSessionRuntime { .. }
                | Self::StartedSessionReasoning { .. }
        )
    }
}

/// Result of [`SESSION_CONFIGURE`]: the session's options once the
/// change applies. Every attached client also
/// receives them as [`super::SessionEvent::OptionsChanged`] when they
/// changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionConfigureResponse {
    pub options: SessionOptions,
}

/// What a session runs with now, and what a client may change it to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionOptions {
    pub model: ModelOptions,
    /// Absent when the current model has no reasoning to configure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningOptions>,
    /// Absent when the current model has no fast mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_mode: Option<FastModeOptions>,
    pub permission_mode: PermissionModeOptions,
    /// The commands a prompt may start with or mention, in menu order.
    pub commands: Vec<SessionCommand>,
    /// The directories the session's tools reach besides its workspace.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added_dirs: Vec<PathBuf>,
}

/// A model, by its provider and the provider's model id.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct ModelRef {
    pub provider: String,
    pub model: String,
}

/// Whose choice the session follows or overrides. No `session` clears
/// the source, for example when the starter is deleted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct StartedSessionsSource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    pub overridden: bool,
}

impl StartedSessionsSource {
    pub fn new(session: Option<SessionId>, overridden: bool) -> Self {
        Self {
            session,
            overridden,
        }
    }
}

/// What a person chose for the sessions a session starts through session
/// control ([`SessionChange::StartedSessionPermissionMode`],
/// [`SessionChange::StartedSessionModel`],
/// [`SessionChange::StartedSessionRuntime`] and
/// [`SessionChange::StartedSessionReasoning`]): the permission mode,
/// runtime, model and reasoning level they open with. A part left `None` is
/// not chosen: those sessions take the config's mode, run on rho's own
/// loop, open on the runtime's default model, and reason at the config's
/// level. [`super::SessionEvent::StartedSessionDefaults`] carries it.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): mark StartedSessionDefaults #[non_exhaustive] and build it with a constructor, so a part added in a minor breaks no struct literal or destructuring.
///
/// Its fields are public and it is not `#[non_exhaustive]`, so `runtime`
/// and `reasoning`, added in minors as `SessionCommand::audience` was,
/// break Rust clients that build it with a struct literal or destructure it
/// without `..`; the wire only gained optional fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StartedSessionDefaults {
    /// `Unknown` for a mode a newer rho saved, or a saved choice this daemon
    /// cannot read, under which it refuses to open a session. A client that
    /// sees it should offer to set the mode again, which replaces the saved
    /// choice. While the choice does not read, `runtime`, `model` and
    /// `reasoning` are absent even when the saved choice names them, which
    /// the daemon keeps as saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
    /// The runtime they run on, as its built-in agent or the agent that
    /// reports to its starter their `new` names; absent for rho's own
    /// loop, which the daemon never reports as `rho`, as from a daemon that
    /// does not name [`super::DaemonFeature::StartedSessionRuntimes`]. A
    /// client reads `rho` as absent, and shows `Unknown`, a runtime a newer
    /// daemon knows, as chosen but not one it can offer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<AgentRuntime>,
    /// One of `runtime`'s models; absent for its own default, which for
    /// rho's loop is the config's model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelRef>,
    /// The reasoning level they run at, each at the nearest its model
    /// takes; absent for the config's, as from a daemon that does not name
    /// [`super::DaemonFeature::StartedSessionReasoning`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningLevel>,
}

/// The session's model and the models it may switch to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelOptions {
    pub current: ModelRef,
    /// The auth profile `current` runs on, which names how its use is
    /// billed.
    pub auth: String,
    /// The user's favorites first, then the rest; always includes `current`.
    pub available: Vec<ModelChoice>,
}

/// One model a session may switch to.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): mark ModelChoice #[non_exhaustive] and build it with a constructor, so a part added in a minor breaks no struct literal or destructuring.
///
/// Its fields are public and it is not `#[non_exhaustive]`, so `reasoning`,
/// added in a minor as [`StartedSessionDefaults::runtime`] was, breaks Rust
/// clients that build it with a struct literal or destructure it without
/// `..`; the wire only gained an optional field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelChoice {
    pub model: ModelRef,
    /// A short name for pickers, unique within the list: the catalog name,
    /// with the provider or model id added where two would read alike.
    pub label: String,
    /// The reasoning levels the model takes, lowest first: the
    /// [`ReasoningOptions::available`] a session reports once it runs on
    /// the model at one of them, so a client can offer the levels of a
    /// model before it switches. Empty when the model's reasoning cannot be
    /// configured, where such a session reports no
    /// [`SessionOptions::reasoning`]. Absent when the daemon does not know
    /// them: one that predates the field, or a runtime other than rho's
    /// loop, whose agent picks its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<Vec<ReasoningLevel>>,
}

/// How much the model reasons on each turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReasoningLevel {
    Off,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// The session's reasoning level and the levels its model takes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReasoningOptions {
    pub current: ReasoningLevel,
    /// Lowest first; always includes `current`.
    pub available: Vec<ReasoningLevel>,
}

/// Fast mode, which the current model has: faster responses at a higher
/// credit rate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FastModeOptions {
    pub enabled: bool,
}

/// The session's permission mode and the modes it may switch to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PermissionModeOptions {
    pub current: PermissionMode,
    pub available: Vec<PermissionMode>,
}

/// One command a prompt may run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionCommand {
    /// The command's name, without the `/` or `$` its [`CommandKind`] puts
    /// before it: `init`, `prompt:review`, `mcp:docs:search`, `pdf`.
    pub name: String,
    pub kind: CommandKind,
    pub description: String,
    /// What to type after the name, such as `<query>` or `[instructions]`;
    /// absent for a command that takes nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_hint: Option<String>,
    /// Which hosts list the command in their menus. Absent means
    /// [`CommandAudience::Everyone`], as from a daemon older than this field.
    /// Leaving a command out of a menu never stops it from running when
    /// typed in full.
    #[serde(default, skip_serializing_if = "CommandAudience::is_everyone")]
    pub audience: CommandAudience,
}

/// Which hosts list a [`SessionCommand`] in their menus. A host lists only
/// the audiences it knows it belongs to, so it leaves out
/// [`Self::Unknown`]. Protocol minors may add values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CommandAudience {
    /// Every host: a person's composer, such as the TUI's or rho-ui's, and
    /// an orchestration tool, such as an ACP host.
    #[default]
    Everyone,
    /// Orchestration tools that drive sessions, such as ACP hosts like T3
    /// Code, which start child sessions with `/agent:<id> <task>`. A
    /// person's composer leaves it out of its suggestions and completion.
    Orchestration,
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl CommandAudience {
    /// Whether every host lists the command, so the wire leaves it out.
    pub fn is_everyone(&self) -> bool {
        *self == Self::Everyone
    }
}

/// How a prompt runs a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CommandKind {
    /// The prompt starts with `/<name>`, then its input.
    Slash,
    /// `$<name>` anywhere in the prompt loads that skill before the turn's
    /// first model request.
    Skill,
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[cfg(test)]
#[path = "options_tests.rs"]
mod tests;
