//! The runtimes a daemon session may run on ([`RUNTIME_LIST`]), and what a
//! session's runtime cannot do: the [`SessionCapability`]s a client greys
//! out, each with why, and the errors that refuse them.
//!
//! A session runs on rho's own loop, or on an agent of another runtime
//! (Claude Code, Antigravity, Devin, Kiro) over ACP, which keeps its own
//! conversation. [`super::SessionNewParams::runtime`] picks it. Such a
//! session runs as that runtime's built-in agent, or, on Claude Code, as an
//! agent of rho's that can run there ([`super::AgentInfo::runtimes`]). An
//! agent definition of a user's whose runtime is not rho runs only through
//! the `agent` tool.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ClientEnvironment, ModelChoice, ModelRef, PermissionMode};

/// List the runtimes this daemon may run a session on, each with why it
/// cannot when this machine cannot run it, and the models a session on it
/// may run, as far as the daemon knows them without one: what a model
/// picker grouped by runtime shows. A daemon that predates it answers
/// [`crate::ErrorCode::MethodNotFound`], and runs sessions on rho's own
/// loop alone.
pub const RUNTIME_LIST: &str = "rho/runtime/list";

/// Install the program a runtime's sessions run, on the daemon's machine,
/// where [`RuntimeInfo::install`] offers it. It answers once the install is
/// over: success means the daemon found the program and it ran, so the next
/// [`RUNTIME_LIST`] shows what the client can open. That can take minutes on
/// a slow link, and other requests on the connection go on meanwhile.
///
/// One install runs at a time for each runtime. A call while one runs joins
/// it and gets the same answer, and a call for a program already installed
/// succeeds at once. The install is the daemon's: it goes on when the
/// connection that asked closes.
///
/// It is a host call: it needs
/// [`ClientCapability::Answer`](super::ClientCapability::Answer), and a
/// linked machine may not make it. A failure is
/// [`crate::ErrorCode::HostCallFailed`], whose message says why in its first
/// line, for a person, then gives the end of the installer's output. A
/// runtime the daemon cannot install is
/// [`crate::ErrorCode::InvalidParams`].
pub const RUNTIME_INSTALL: &str = "rho/runtime/install";

/// Ask whether a runtime's agent is signed in on the daemon's machine, as a
/// session a client opens from this environment would find it. It waits for
/// the agent's own check, which takes up to a few seconds, and never opens
/// a sign-in. The check is not an error when it cannot tell: see
/// [`RuntimeSignInState::Unknown`].
///
/// Asking about Claude Code leaves the stored sign-in as it is, so a client
/// may ask as it shows the runtime. Antigravity can only be asked with its
/// service, which may renew the stored sign-in, so ask about it only once
/// the person has chosen it.
///
/// It serves `claude-cli` and `antigravity`; any other runtime is
/// [`crate::ErrorCode::InvalidParams`]. It is a host call: it needs
/// [`ClientCapability::Answer`](super::ClientCapability::Answer), and a
/// linked machine may not make it. A daemon that predates it answers
/// [`crate::ErrorCode::MethodNotFound`].
pub const RUNTIME_SIGN_IN_STATUS: &str = "rho/runtime/sign_in_status";

/// Sign out only the account confirmed by the person. Requires `answer`.
/// A sign-in or sign-out in progress gets [`crate::ErrorCode::LoginBusy`].
pub const RUNTIME_LOGOUT: &str = "rho/runtime/logout";

/// Params of [`RUNTIME_LOGOUT`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeLogoutParams {
    pub runtime: AgentRuntime,
    pub environment: ClientEnvironment,
    /// Exact [`RuntimeSignInStatusResponse::account_label`] shown for confirmation.
    pub expected_account: String,
}

impl RuntimeLogoutParams {
    pub fn new(
        runtime: AgentRuntime,
        environment: ClientEnvironment,
        expected_account: String,
    ) -> Self {
        Self {
            runtime,
            environment,
            expected_account,
        }
    }
}

impl std::fmt::Debug for RuntimeLogoutParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeLogoutParams")
            .field("runtime", &self.runtime)
            .finish_non_exhaustive()
    }
}

/// Result of [`RUNTIME_LOGOUT`]. Never retry automatically.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeLogoutResponse {
    pub outcome: RuntimeLogoutOutcome,
}

impl RuntimeLogoutResponse {
    pub fn new(outcome: RuntimeLogoutOutcome) -> Self {
        Self { outcome }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RuntimeLogoutOutcome {
    SignedOut,
    StillSignedIn,
    Unconfirmed,
    /// The account no longer matched. No logout was attempted.
    AccountChanged,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What runs a session's turns. On the wire it is the `runtime:` an agent
/// definition names. Protocol minors may add values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum AgentRuntime {
    /// Rho's own loop, on any model the session's auth reaches.
    Rho,
    /// Claude Code, through the `claude-agent-acp` adapter.
    ClaudeCli,
    /// Antigravity, through `agy acp`.
    Antigravity,
    /// Devin, in Devin Cloud, through `devin acp --cloud`.
    Devin,
    /// Kiro, through `kiro-cli acp`.
    Kiro,
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`RUNTIME_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeListParams {
    /// The asking client's environment, whose `PATH` the daemon looks for
    /// each runtime's program on, as a session that client opens runs it.
    pub environment: ClientEnvironment,
    /// Allow the daemon to run `devin auth status` and `kiro-cli whoami`
    /// from this environment in the background and report their last results
    /// in [`RuntimeInfo::signed_out`].
    /// Requires [`ClientCapability::Answer`](super::ClientCapability::Answer).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub probe_sign_in: bool,
    /// On a missing program, ask the daemon to refresh its machine search path.
    /// Only for a person opening the picker or checking again, never a passive
    /// list. Requires [`ClientCapability::Answer`](super::ClientCapability::Answer).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refresh_path: bool,
}

impl RuntimeListParams {
    /// List runtimes without running their programs.
    pub fn new(environment: ClientEnvironment) -> Self {
        Self {
            environment,
            probe_sign_in: false,
            refresh_path: false,
        }
    }

    /// Refresh the machine search path on a miss without requesting any sign-in probes.
    #[must_use]
    pub fn with_path_refresh(self) -> Self {
        Self {
            refresh_path: true,
            ..self
        }
    }

    /// Check for a signed-out runtime using the client's trusted `PATH`.
    #[must_use]
    pub fn with_sign_in_probe(self) -> Self {
        Self {
            probe_sign_in: true,
            ..self
        }
    }
}

/// Params of [`RUNTIME_INSTALL`]. The daemon alone decides what it runs to
/// install `runtime`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeInstallParams {
    pub runtime: AgentRuntime,
}

impl RuntimeInstallParams {
    /// Install `runtime`.
    pub fn new(runtime: AgentRuntime) -> Self {
        Self { runtime }
    }
}

/// Result of [`RUNTIME_INSTALL`]: the runtime's program is installed and
/// runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeInstallResponse {}

/// Params of [`RUNTIME_SIGN_IN_STATUS`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeSignInStatusParams {
    pub runtime: AgentRuntime,
    /// The asking client's environment. The daemon finds the runtime's
    /// program on its `PATH` and runs the check in it, as a session that
    /// client opens runs, so the answer is about the sign-in that session
    /// would use.
    pub environment: ClientEnvironment,
}

impl RuntimeSignInStatusParams {
    /// Ask about `runtime` in `environment`.
    pub fn new(runtime: AgentRuntime, environment: ClientEnvironment) -> Self {
        Self {
            runtime,
            environment,
        }
    }
}

/// Result of [`RUNTIME_SIGN_IN_STATUS`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeSignInStatusResponse {
    /// The account to show and confirm before [`RUNTIME_LOGOUT`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_logout: bool,
    pub state: RuntimeSignInState,
    /// What a person runs in a terminal on that machine to sign in by hand,
    /// quoted for its shell. Present whenever the runtime's program is
    /// there, whatever the state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

impl std::fmt::Debug for RuntimeSignInStatusResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeSignInStatusResponse")
            .field("state", &self.state)
            .field("can_logout", &self.can_logout)
            .finish_non_exhaustive()
    }
}

impl RuntimeSignInStatusResponse {
    /// Builds it from each of its fields.
    pub fn new(state: RuntimeSignInState, command: Option<String>) -> Self {
        Self {
            state,
            command,
            account_label: None,
            can_logout: false,
        }
    }
}

/// Whether a runtime's agent is signed in ([`RUNTIME_SIGN_IN_STATUS`]), as
/// far as the agent says without a turn. An API key counts as signed in
/// where the agent takes one, whether or not its service accepts it.
/// Protocol minors may add values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RuntimeSignInState {
    /// A sign-in is there. Its service may still refuse it, which only a
    /// turn shows.
    SignedIn,
    /// A sign-in is stored, but past the date it was said to last: it may
    /// have ended.
    Expired,
    /// The agent said nobody is signed in. Antigravity also says so when it
    /// cannot reach its service to renew a sign-in.
    SignedOut,
    /// The daemon cannot tell, as when the program is missing or did not
    /// answer, or a value a newer daemon sends that this crate does not
    /// know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Result of [`RUNTIME_LIST`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeListResponse {
    /// Every runtime the daemon knows, rho's own loop first, whether or not
    /// this machine can run it.
    pub runtimes: Vec<RuntimeInfo>,
}

impl RuntimeListResponse {
    /// Builds it from each of its fields.
    pub fn new(runtimes: Vec<RuntimeInfo>) -> Self {
        Self { runtimes }
    }
}

/// One runtime a session may run on. A client labels it by `runtime`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeInfo {
    pub runtime: AgentRuntime,
    /// Display labels; use `runtime` for identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company: Option<String>,
    /// Supports account identification and [`RUNTIME_LOGOUT`]. No probe runs here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub account: bool,
    /// Accepts entries in [`super::ConfigTable::RuntimeDefaults`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub defaults: bool,
    /// Why this machine cannot run a session on it now, for a person, such
    /// as a program that is not installed on the client's `PATH`. Absent
    /// when it can. A [`super::SESSION_NEW`] on a runtime with a reason is
    /// refused with [`crate::ErrorCode::SessionOpenFailed`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
    /// How to install the runtime's program, present exactly when it is
    /// missing and this daemon serves [`RUNTIME_INSTALL`] for it, so a
    /// client offers to install it where this is present. Absent from a
    /// daemon of an earlier minor, which serves no install.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): make RuntimeInfo::unavailable an object of the reason and an optional install, and remove RuntimeInfo::install.
    ///
    /// `unavailable` is a string on the wire, so a minor cannot nest this in
    /// it, though it is only ever present beside a reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<RuntimeInstall>,
    /// How to sign in before the first turn. Unlike [`Self::unavailable`],
    /// this does not prevent opening a session. A list with
    /// [`RuntimeListParams::probe_sign_in`] returns the last known reason
    /// without waiting for the probe. Absence does not imply signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_out: Option<String>,
    /// The models a session on it may run.
    pub models: RuntimeModels,
    /// The options a person chooses for a session on it
    /// ([`super::SessionNewParams::runtime_options`]), as its agent offered
    /// them to the last new session rho opened on it; a session may still
    /// name the agent's others. A daemon that
    /// does not name [`super::DaemonFeature::PersonRuntimeOptions`] lists
    /// every option its agent offered. Absent for rho's own
    /// loop, which takes none, and for a runtime no session has shown them
    /// yet, whose sessions then take any option, which their first turn
    /// checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<SeenRuntimeOptions>,
    /// Whether the runtime ships as a preview: offered like any other, but
    /// not yet proven against its live service in this release, which a
    /// client says beside its name. Absent when it is not, and from a
    /// daemon of an earlier minor.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub preview: bool,
    /// The permission modes a session a person opens on it takes, with no
    /// `parent` and no grant that limits it, strictest first, in the order
    /// [`super::PermissionModeChange`] ranks them: every mode for rho's own
    /// loop, and for another runtime those its built-in agent takes. Rho's
    /// leaves out `Auto` while the config names no permission classifier
    /// model: a [`super::SESSION_NEW`] that would run in `Auto` is then
    /// refused with [`crate::ErrorCode::SessionOpenFailed`], even when `Auto`
    /// is the default. A session nobody attends, one another session starts
    /// or one opened under such a grant may take fewer: Claude Code's takes no
    /// Supervised. A [`super::SESSION_NEW`] in a mode its runtime does not
    /// take is refused with
    /// [`crate::ErrorCode::PermissionModeUnsupported`]. Empty for a runtime
    /// that takes none. Absent for a runtime the daemon cannot tell, as
    /// when its config does not load, and from a daemon of an earlier
    /// minor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_modes: Option<Vec<PermissionMode>>,
}

impl RuntimeInfo {
    /// Builds it from each of its fields, with no options seen and no
    /// permission modes known.
    pub fn new(runtime: AgentRuntime, unavailable: Option<String>, models: RuntimeModels) -> Self {
        Self {
            runtime,
            name: None,
            company: None,
            account: false,
            defaults: false,
            unavailable,
            install: None,
            signed_out: None,
            models,
            options: None,
            preview: false,
            permission_modes: None,
        }
    }

    /// It, with how to install its program, when [`RUNTIME_INSTALL`] can
    /// ([`Self::install`]).
    #[must_use]
    pub fn with_install(self, install: Option<RuntimeInstall>) -> Self {
        Self { install, ..self }
    }

    /// Include the sign-in hint ([`Self::signed_out`]).
    #[must_use]
    pub fn with_signed_out(self, signed_out: Option<String>) -> Self {
        Self { signed_out, ..self }
    }

    /// It, with the permission modes a person's session on it takes, when
    /// the daemon can tell ([`Self::permission_modes`]).
    #[must_use]
    pub fn with_permission_modes(self, permission_modes: Option<Vec<PermissionMode>>) -> Self {
        Self {
            permission_modes,
            ..self
        }
    }

    /// It, a preview when `preview` holds ([`Self::preview`]).
    #[must_use]
    pub fn with_preview(self, preview: bool) -> Self {
        Self { preview, ..self }
    }

    /// It with the options its agent last offered.
    #[must_use]
    pub fn with_options(self, options: SeenRuntimeOptions) -> Self {
        Self {
            options: Some(options),
            ..self
        }
    }
}

/// How to install a runtime's missing program ([`RuntimeInfo::install`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeInstall {
    /// What a person runs to install it by hand, such as
    /// `npm install -g @agentclientprotocol/claude-agent-acp`. A client may
    /// show it; [`RUNTIME_INSTALL`] takes no command.
    pub command: String,
}

impl RuntimeInstall {
    /// Builds it from each of its fields.
    pub fn new(command: impl Into<String>) -> Self {
        Self {
            command: command.into(),
        }
    }
}

/// The options a runtime's agent offered the last new session rho opened
/// on it, which may have changed since ([`RuntimeInfo::options`]). They
/// leave out the options the session's model and permission mode set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SeenRuntimeOptions {
    pub options: Vec<RuntimeOption>,
    /// When they were seen, in Unix seconds.
    pub seen_at: u64,
}

impl SeenRuntimeOptions {
    /// Builds it from each of its fields.
    pub fn new(options: Vec<RuntimeOption>, seen_at: u64) -> Self {
        Self { options, seen_at }
    }
}

/// One option a runtime's agent offers a session, such as Devin's
/// `platform`: an ACP select config option.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeOption {
    /// What a session names it by, in
    /// [`super::SessionNewParams::runtime_options`].
    pub id: String,
    /// The agent's name for it.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The values it offered then, in the agent's order; a session may
    /// name another, which its first turn checks.
    pub values: Vec<RuntimeOptionValue>,
    /// The value a session opens on when no one sets it.
    pub default: String,
}

impl RuntimeOption {
    /// Builds it from each of its fields, without a description.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        values: Vec<RuntimeOptionValue>,
        default: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: None,
            values,
            default: default.into(),
        }
    }

    /// It with `description`.
    #[must_use]
    pub fn with_description(self, description: impl Into<String>) -> Self {
        Self {
            description: Some(description.into()),
            ..self
        }
    }
}

/// One value a [`RuntimeOption`] takes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RuntimeOptionValue {
    /// What a session sets the option to.
    pub value: String,
    /// The agent's name for it.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl RuntimeOptionValue {
    /// Builds it from each of its fields, without a description.
    pub fn new(value: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            name: name.into(),
            description: None,
        }
    }

    /// It with `description`.
    #[must_use]
    pub fn with_description(self, description: impl Into<String>) -> Self {
        Self {
            description: Some(description.into()),
            ..self
        }
    }
}

/// The models a session on one runtime may run, as far as the daemon knows
/// them before such a session runs, tagged by `source`. A session opens on
/// its runtime's default, or on the one a client names in
/// [`super::SessionSetup::model`], which rho 3.30 and earlier ignore on
/// another runtime than rho's: there, a client sends it as a setup
/// [`super::SessionChange::Model`] once the session opened, while its
/// [`SessionCapability::SwitchModel`] is available. Protocol minors may add
/// sources.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "source", rename_all = "snake_case")]
#[non_exhaustive]
pub enum RuntimeModels {
    /// Rho's own: the models [`super::MODEL_LIST`] lists, which follow the
    /// client's credentials. A session opens on the config's `model`.
    ModelList,
    /// A list that ships with rho, `default` first. The runtime may also
    /// take models the list does not carry.
    Static {
        models: Vec<ModelChoice>,
        /// The one a new session opens on.
        default: ModelRef,
    },
    /// The models the runtime's agent offered the last new session rho
    /// opened on it, by a run or a [`super::MODEL_REFRESH`] probe, which
    /// may have changed since. `default` is the one a new session opens on, as it
    /// was then.
    LastSeen {
        models: Vec<ModelChoice>,
        default: ModelRef,
        /// When they were seen, in Unix seconds.
        seen_at: u64,
    },
    /// The daemon does not know them before a session on the runtime runs,
    /// which then opens on the runtime's own default.
    Unlisted,
    /// A source a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Something a session may do that the runtime running it may not.
/// [`super::SessionEvent::Engine`] lists each for a loaded session, and a
/// request for one it lacks is [`crate::ErrorCode::EngineUnsupported`].
/// Protocol minors may add values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionCapability {
    /// Read the conversation's tree ([`super::SESSION_TREE`]) and rewind
    /// the workspace to a checkpoint ([`super::SESSION_REWIND_PREVIEW`],
    /// [`super::SESSION_REWIND`], [`super::SessionChange::RewindWorkspace`]).
    Rewind,
    /// Continue the conversation from an earlier message
    /// ([`super::SessionChange::SelectNode`]).
    Fork,
    /// Open a side chat beside the session ([`super::SESSION_FORK`]).
    SideChat,
    /// Run rho's `/compact`, and switch back after it
    /// ([`super::SessionChange::ModelAfterCompaction`]).
    Compact,
    /// Switch to another model of the session's own runtime
    /// ([`super::SessionChange::Model`]).
    SwitchModel,
    /// Change the model's reasoning or fast mode, or read the model lists
    /// again ([`super::SessionChange::Reasoning`],
    /// [`super::SessionChange::FastMode`],
    /// [`super::SessionChange::PersistentReasoning`],
    /// [`super::SessionChange::ModelCatalog`]).
    ModelSettings,
    /// Switch the permission mode ([`super::SessionChange::PermissionMode`]).
    PermissionMode,
    /// Let the session's tools reach another directory, or no longer
    /// reach one added so ([`super::SessionChange::AddDirectory`],
    /// [`super::SessionChange::RemoveDirectory`]).
    AddDirectory,
    /// Add context without a turn ([`super::SessionChange::Context`]).
    AddContext,
    /// Start rho's subagents and sessions, and choose what the sessions it
    /// starts open with ([`super::SessionChange::AgentCatalog`],
    /// [`super::SessionChange::StartedSessionPermissionMode`],
    /// [`super::SessionChange::StartedSessionModel`],
    /// [`super::SessionChange::StartedSessionRuntime`],
    /// [`super::SessionChange::StartedSessionReasoning`]).
    Delegation,
    /// Reload its MCP servers ([`super::SESSION_MCP_RELOAD`]).
    McpReload,
    /// Run rho's hooks, and reload them ([`super::SESSION_HOOKS_RELOAD`]).
    Hooks,
    /// Report on its context, compaction, and provider requests
    /// ([`super::SESSION_INSPECT`], [`super::SESSION_REPORT`]).
    ContextReports,
    /// Take images in a prompt ([`super::SESSION_PROMPT`]).
    Attachments,
    /// Take input while a turn runs ([`super::SESSION_STEER`],
    /// [`super::SESSION_UNSTEER`]).
    Steer,
    /// Switch to a model of another runtime ([`super::SessionChange::Model`]
    /// naming one), which hands the session off to that runtime in place:
    /// same id, file and clients. A session Rho's own loop runs can move to an
    /// agent of another runtime, and one Claude Code runs to Rho's loop.
    SwitchRuntime,
    /// Change the options its runtime's agent opens the session with
    /// ([`super::SessionChange::RuntimeOptions`]): a session of another
    /// runtime than rho's can until a turn's prompt first reaches its agent.
    RuntimeOptions,
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Whether a loaded session can do one [`SessionCapability`] now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionCapabilityStatus {
    pub capability: SessionCapability,
    /// Why the session cannot, for a person, such as `Claude Code keeps
    /// this conversation, so rho can't rewind it`. Absent when it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

impl SessionCapabilityStatus {
    /// Builds it from each of its fields.
    pub fn new(capability: SessionCapability, unavailable: Option<String>) -> Self {
        Self {
            capability,
            unavailable,
        }
    }
}

/// The `data` of a [`crate::ErrorCode::EngineUnsupported`] error: the
/// capability the request needs, which the session's runtime lacks. The
/// error's message is why, as [`SessionCapabilityStatus::unavailable`]
/// says it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct EngineUnsupported {
    pub capability: SessionCapability,
    /// What runs the session.
    pub engine: AgentRuntime,
}

impl EngineUnsupported {
    /// Builds it from each of its fields.
    pub fn new(capability: SessionCapability, engine: AgentRuntime) -> Self {
        Self { capability, engine }
    }
}

/// The `data` of a [`crate::ErrorCode::AgentNotForSessions`] error: the
/// agent a session would run as, whose definition names another runtime
/// than rho's. Open the session with [`super::SessionNewParams::runtime`]
/// set to `runtime` instead, which runs that runtime's built-in agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AgentNotForSessions {
    /// The agent, by id.
    pub agent: String,
    /// The runtime its definition names.
    pub runtime: AgentRuntime,
}

impl AgentNotForSessions {
    /// Builds it from each of its fields.
    pub fn new(agent: String, runtime: AgentRuntime) -> Self {
        Self { agent, runtime }
    }
}

/// The `data` of a [`crate::ErrorCode::PermissionModeUnsupported`] error:
/// the runtime a session would hand off to or open on, the permission mode
/// it would run in there, and the modes that runtime takes. For a handoff,
/// every one is looser than the session's mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PermissionModeUnsupported {
    pub runtime: AgentRuntime,
    pub permission_mode: PermissionMode,
    /// The modes `runtime` takes, strictest first, in the order
    /// [`super::PermissionModeChange`] ranks them.
    pub available: Vec<PermissionMode>,
}

impl PermissionModeUnsupported {
    /// Builds it from each of its fields.
    pub fn new(
        runtime: AgentRuntime,
        permission_mode: PermissionMode,
        available: Vec<PermissionMode>,
    ) -> Self {
        Self {
            runtime,
            permission_mode,
            available,
        }
    }
}
