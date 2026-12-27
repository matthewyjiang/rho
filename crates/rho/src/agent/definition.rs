use std::{borrow::Cow, collections::BTreeSet, fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use rho_providers::reasoning::ReasoningLevel;

use super::AntigravityTool;
use crate::runtime_options::RuntimeOptions;

macro_rules! define_tool_capabilities {
    ($($variant:ident => $name:literal : $detail:literal),+ $(,)?) => {
        /// A parsed tool capability in an agent definition.
        ///
        /// Built-ins have stable variants so policy code does not parse names again.
        /// Extension names are reserved for capabilities supplied by the host.
        #[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
        pub enum ToolCapability {
            $($variant,)+
            Extension(String),
        }

        /// Every built-in tool capability understood by the Rho host.
        pub const BUILTIN_TOOL_CAPABILITIES: &[ToolCapability] = &[
            $(ToolCapability::$variant,)+
        ];

        impl ToolCapability {
            pub fn parse(name: String) -> Self {
                match name.as_str() {
                    $($name => Self::$variant,)+
                    // Alternate edit tool names share one capability; the global
                    // edit preference chooses the model-facing implementation.
                    // `hashline` names the removed format; old agent files keep
                    // their edit capability.
                    "apply_patch" | "hashline" | "str_replace" => Self::Edit,
                    _ => Self::Extension(name),
                }
            }

            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$variant => $name,)+
                    Self::Extension(name) => name,
                }
            }

            /// One-line description for pickers and help text.
            pub fn detail(&self) -> &str {
                match self {
                    $(Self::$variant => $detail,)+
                    Self::Extension(_) => "Host-supplied extension capability.",
                }
            }
        }
    };
}

define_tool_capabilities! {
    Advisor => "advisor" : "Consult the advisor model for a second opinion.",
    Agent => "agent" : "Delegate work to a subagent.",
    Agents => "agents" : "Inspect and message running subagents.",
    Bash => "bash" : "Run bash commands.",
    Browser => "browser" : "Drive a headless browser: open pages, read them, and take screenshots.",
    Edit => "edit" : "Edit existing files (str_replace or apply_patch).",
    FetchContent => "fetch_content" : "Fetch URLs, repos, PDFs, and local files.",
    GetSearchContent => "get_search_content" : "Read stored web search or fetch results.",
    Glob => "glob" : "Find files by glob pattern.",
    Grep => "grep" : "Search file contents by regex.",
    ListDir => "list_dir" : "List a directory.",
    Powershell => "powershell" : "Run PowerShell commands.",
    Process => "process" : "Start, poll, and stop background processes.",
    PullRequests => "pull_requests" : "Link and watch pull requests; rho wakes the session on changes.",
    Questionnaire => "questionnaire" : "Ask the user structured questions.",
    ReadFile => "read_file" : "Read files, documents, and images.",
    Rho => "rho" : "Inspect the running Rho harness.",
    Sessions => "sessions" : "Search and read prior session evidence.",
    Shell => "shell" : "Run shell commands.",
    Skill => "skill" : "Load skill files.",
    Todo => "todo" : "Track a short task checklist shown to the user.",
    Triggers => "trigger" : "Run a prompt on a schedule, or when a command prints something new.",
    Ui => "ui" : "Show the user an interactive surface, such as a form.",
    WebSearch => "web_search" : "Search the web.",
    Workflow => "workflow" : "Validate, plan, and run workflows.",
    WriteFile => "write" : "Create or overwrite files.",
}

impl fmt::Display for ToolCapability {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

pub type ToolCapabilitySet = BTreeSet<ToolCapability>;

/// The tools that only read the workspace: all a session that must change
/// nothing gets, such as `/side`'s and the title agent's.
pub(crate) fn read_only_tools() -> ToolCapabilitySet {
    ToolCapabilitySet::from([
        ToolCapability::ListDir,
        ToolCapability::ReadFile,
        ToolCapability::Grep,
        ToolCapability::Glob,
    ])
}

/// Tool capabilities resolved against the current host and invocation role.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentCapabilities {
    tools: ToolCapabilitySet,
}

impl AgentCapabilities {
    pub fn new(tools: ToolCapabilitySet) -> Self {
        Self { tools }
    }

    /// Every built-in this platform has: its own shell, not the other's.
    pub fn all_host_tools() -> Self {
        let mut tools = Self::new(BUILTIN_TOOL_CAPABILITIES.iter().cloned().collect());
        tools.remove(if cfg!(windows) {
            &ToolCapability::Bash
        } else {
            &ToolCapability::Powershell
        });
        tools
    }

    pub fn contains(&self, capability: &ToolCapability) -> bool {
        self.tools.contains(capability)
    }

    /// Debug matrix fixture injects the TUI extension tool. Release builds
    /// never mutate a resolved set after [`Self::new`].
    #[cfg(debug_assertions)]
    pub fn insert(&mut self, capability: ToolCapability) {
        self.tools.insert(capability);
    }

    pub fn remove(&mut self, capability: &ToolCapability) {
        self.tools.remove(capability);
    }
}

impl From<ToolCapabilitySet> for AgentCapabilities {
    fn from(tools: ToolCapabilitySet) -> Self {
        Self::new(tools)
    }
}

/// Stable identifier used to select an agent across invocations.
#[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub struct AgentId(String);

impl AgentId {
    pub fn new(value: impl Into<String>) -> Result<Self, AgentIdError> {
        let value = value.into();
        validate_agent_id(&value)?;
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AgentId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl FromStr for AgentId {
    type Err = AgentIdError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error("invalid agent ID '{value}': {reason}")]
pub struct AgentIdError {
    value: String,
    reason: &'static str,
}

fn validate_agent_id(value: &str) -> Result<(), AgentIdError> {
    let invalid = |reason| AgentIdError {
        value: value.to_string(),
        reason,
    };
    if value.is_empty() || value.len() > 64 {
        return Err(invalid("must contain 1-64 characters"));
    }
    if value.starts_with('-') || value.ends_with('-') || value.contains("--") {
        return Err(invalid("must use single hyphens only between segments"));
    }
    if !value
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(invalid(
            "must contain only lowercase ASCII letters, digits, and hyphens",
        ));
    }
    Ok(())
}

/// How an agent's own instructions combine with Rho's prompt. Saved on a
/// session's header as `{"extend": text}` or `{"replace": text}`, so the
/// session keeps its instructions after the definition changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptPolicy {
    Extend(String),
    Replace(String),
}

impl PromptPolicy {
    /// The same text without Rho's prompt, which brings the person's own
    /// `AGENTS.md`: for a session that answers in a Discord channel.
    pub(crate) fn alone(self) -> Self {
        match self {
            Self::Extend(text) | Self::Replace(text) => Self::Replace(text),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSelection {
    pub provider: Option<String>,
    pub model: String,
    /// Optional auth profile id (for example `xai-oauth`).
    ///
    /// When unset, bind keeps the host auth if it is valid for the selected
    /// provider; otherwise it falls back to that provider's default auth.
    pub auth: Option<String>,
    /// Fast serving for this pinned model (`fast: true`). Rho only.
    ///
    /// Independent of the parent's `/fast`: delegated runs use exactly this
    /// value. Bind fails when the resolved model and auth cannot serve it.
    pub fast: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelPolicy {
    Inherit,
    Prefer(ModelSelection),
    Require(ModelSelection),
    Select(ModelSelection),
}

impl ModelPolicy {
    /// Embedded selection for prefer/require/select policies.
    pub fn selection_mut(&mut self) -> Option<&mut ModelSelection> {
        match self {
            Self::Prefer(selection) | Self::Require(selection) | Self::Select(selection) => {
                Some(selection)
            }
            Self::Inherit => None,
        }
    }

    pub fn selection(&self) -> Option<&ModelSelection> {
        match self {
            Self::Prefer(selection) | Self::Require(selection) | Self::Select(selection) => {
                Some(selection)
            }
            Self::Inherit => None,
        }
    }

    /// Maps the embedded selection. Returns `None` for [`Self::Inherit`].
    pub fn map_selection(self, f: impl FnOnce(ModelSelection) -> ModelSelection) -> Option<Self> {
        match self {
            Self::Prefer(selection) => Some(Self::Prefer(f(selection))),
            Self::Require(selection) => Some(Self::Require(f(selection))),
            Self::Select(selection) => Some(Self::Select(f(selection))),
            Self::Inherit => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolPolicy {
    All,
    Allow(ToolCapabilitySet),
}

/// Which harness executes an agent definition.
///
/// Runtime is independent of model selection. `Rho` uses Rho's own loop and
/// tool vocabulary. `ClaudeCli` delegates the loop to Claude Code over
/// `claude-agent-acp` and uses Claude Code tool names. `Antigravity` delegates
/// the loop to `agy acp` and uses the closed Antigravity tool vocabulary.
/// `Devin` delegates the loop to Devin Cloud over `devin acp --cloud`, whose
/// agent runs every tool on its own VM. `Kiro` delegates the loop to
/// `kiro-cli acp`, whose tools the permission mode decides.
#[derive(
    Clone, Copy, Debug, Default, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum AgentRuntime {
    #[default]
    Rho,
    ClaudeCli,
    Antigravity,
    Devin,
    Kiro,
}

impl AgentRuntime {
    /// Every runtime, rho's first.
    pub const ALL: [Self; 5] = [
        Self::Rho,
        Self::ClaudeCli,
        Self::Antigravity,
        Self::Devin,
        Self::Kiro,
    ];

    /// The built-in agent a daemon session on this runtime runs as, whose
    /// id is the runtime's name: `None` for rho, whose sessions run as any
    /// agent of rho's runtime. Of the agents written for another runtime
    /// only these run a session; a user's runs only through the `agent`
    /// tool. Claude Code also runs agents of rho's (`on_runtime`).
    /// The ids are reserved from every tier, so no file stands in for them.
    pub fn session_agent(self) -> Option<&'static str> {
        match self {
            Self::Rho => None,
            Self::ClaudeCli | Self::Antigravity | Self::Devin | Self::Kiro => Some(self.as_str()),
        }
    }

    /// The provider an agent on this runtime names its models under, in
    /// its run identity and its session's options; `None` for rho, whose
    /// models name their own. Rho's own providers never take these names.
    pub fn model_provider(self) -> Option<&'static str> {
        match self {
            Self::Rho => None,
            Self::ClaudeCli => Some(crate::claude_runtime::models::CLAUDE_CODE_SOURCE_LABEL),
            Self::Antigravity => Some(crate::antigravity_runtime::ANTIGRAVITY_LABEL_NAME),
            Self::Devin => Some(crate::devin_runtime::DEVIN_LABEL_NAME),
            Self::Kiro => Some(crate::kiro_runtime::KIRO_LABEL_NAME),
        }
    }

    /// The runtime that runs models named under `provider`: an agent's
    /// runtime for the provider it names its models under, which no custom
    /// provider may take, else rho's.
    pub fn of_model_provider(provider: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|runtime| runtime.model_provider() == Some(provider))
            .unwrap_or(Self::Rho)
    }

    /// Whether the runtime ships as a preview: offered like any other, but
    /// not yet proven against its live service in this release. Where rho
    /// offers or names the runtime on its own, it says so beside the name
    /// ([`Self::label`], [`Self::display_label`]).
    pub fn is_preview(self) -> bool {
        match self {
            Self::Devin | Self::Kiro => true,
            Self::Rho | Self::ClaudeCli | Self::Antigravity => false,
        }
    }

    /// [`Self::as_str`], marked `(preview)` while the runtime is one: how
    /// rows that name the runtime by its id, such as `/doctor`'s, show it.
    pub fn label(self) -> Cow<'static, str> {
        if self.is_preview() {
            format!("{} (preview)", self.as_str()).into()
        } else {
            self.as_str().into()
        }
    }

    /// [`Self::display_name`], followed by `preview` while the runtime is
    /// one: how a person is shown the runtime, or its own agent, where rho
    /// names it beside what it runs.
    pub fn display_label(self) -> Cow<'static, str> {
        if self.is_preview() {
            format!("{} preview", self.display_name()).into()
        } else {
            self.display_name().into()
        }
    }

    /// The runtime's name for people.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Rho => "Rho",
            Self::ClaudeCli => "Claude Code",
            Self::Antigravity => "Antigravity",
            Self::Devin => "Devin",
            Self::Kiro => "Kiro",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rho => "rho",
            Self::ClaudeCli => "claude-cli",
            Self::Antigravity => "antigravity",
            Self::Devin => "devin",
            Self::Kiro => "kiro",
        }
    }

    /// Whether this runtime delegates the agent loop to an external binary.
    ///
    /// True for every runtime but [`Self::Rho`]. Those runtimes pass `model`
    /// through to the harness and do not use Rho provider or auth.
    pub fn is_external_cli(self) -> bool {
        match self {
            Self::Rho => false,
            Self::ClaudeCli | Self::Antigravity | Self::Devin | Self::Kiro => true,
        }
    }
}

impl fmt::Display for AgentRuntime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for AgentRuntime {
    type Err = AgentRuntimeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "rho" => Ok(Self::Rho),
            "claude-cli" => Ok(Self::ClaudeCli),
            "antigravity" => Ok(Self::Antigravity),
            "devin" => Ok(Self::Devin),
            "kiro" => Ok(Self::Kiro),
            REMOVED_CURSOR_RUNTIME => Err(AgentRuntimeError::Removed {
                value: value.to_string(),
            }),
            _ => Err(AgentRuntimeError::Unknown {
                value: value.to_string(),
            }),
        }
    }
}

/// The `runtime:` value of the Cursor Agent runtime, which rho no longer
/// ships. A definition that still names it gets [`AgentRuntimeError::Removed`]
/// rather than the generic unknown-runtime error.
const REMOVED_CURSOR_RUNTIME: &str = "cursor";

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum AgentRuntimeError {
    // Models read this too, so it leaves out Kiro while that is a preview.
    #[error("unknown runtime '{value}'; expected rho, claude-cli, antigravity, or devin")]
    Unknown { value: String },
    #[error("runtime '{value}' was removed in rho 3.10; use claude-cli or antigravity")]
    Removed { value: String },
}

/// Validated Claude Code tool policy.
///
/// Distinct from a bare `Vec` so "no tools" cannot be confused with an unset
/// default. Spawn always passes `--tools`; [`Self::None`] becomes the empty
/// string argument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaudeToolPolicy {
    /// Explicit empty tool set (`--tools ""`).
    None,
    /// Named Claude tools / patterns (`Read`, `Bash(git *)`, …).
    Allow(Vec<String>),
}

impl ClaudeToolPolicy {
    pub fn as_slice(&self) -> &[String] {
        match self {
            Self::None => &[],
            Self::Allow(tools) => tools.as_slice(),
        }
    }

    pub fn into_vec(self) -> Vec<String> {
        match self {
            Self::None => Vec::new(),
            Self::Allow(tools) => tools,
        }
    }
}

/// Settings that only the Claude CLI runtime understands.
///
/// Built at parse time with validated model/reasoning/tools. Bind re-checks
/// hard gates. Spawn maps reasoning onto `--effort`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeAgentConfig {
    pub tools: ClaudeToolPolicy,
    /// When true, widen Claude setting sources to the user's full Claude
    /// config. Default is closed.
    pub inherit_claude_config: bool,
    /// Pass-through Claude model. `None` lets Claude Code choose.
    pub model: Option<String>,
    /// Bound reasoning for fingerprint stability and spawn. `None` inherits
    /// Claude's default effort.
    pub reasoning: Option<ReasoningLevel>,
    /// Front matter `options:`.
    pub options: RuntimeOptions,
}

/// Settings that only the Antigravity runtime understands.
///
/// Built at parse time with a nonempty closed tool allow list. Each run
/// writes `tools` into an agy custom agent and answers permissions from it
/// (see `antigravity_runtime::fence`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AntigravityAgentConfig {
    /// Nonempty closed allow list. Enforced at parse and edit validation.
    pub tools: Vec<AntigravityTool>,
    /// Session `model` config option value. `None` keeps the server default.
    pub model: Option<String>,
    /// Front matter `options:`.
    pub options: RuntimeOptions,
}

/// Settings that only the Devin runtime understands.
///
/// Devin's agent runs every tool on its own cloud VM, which Rho cannot
/// fence, so a definition names no tools.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevinAgentConfig {
    /// Session `devin_version` config option value. `None` keeps Devin's
    /// default.
    pub model: Option<String>,
    /// Front matter `options:`, such as `platform: macos`.
    pub options: RuntimeOptions,
}

/// Settings that only the Kiro runtime understands.
///
/// The permission mode alone decides which of Kiro's tools a run has (see
/// `kiro_runtime::fence`), so a definition names no tools.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KiroAgentConfig {
    /// Session `model` config option value. `None` keeps Kiro's default.
    pub model: Option<String>,
    /// Front matter `options:`, such as `effortLevel: high`.
    pub options: RuntimeOptions,
}

/// The runtime together with the settings only that runtime understands.
///
/// One value carries the whole runtime axis, so a definition cannot pair one
/// harness with another harness's tool vocabulary or settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentRuntimeSpec {
    Rho {
        tools: ToolPolicy,
        model: ModelPolicy,
        reasoning: Option<ReasoningLevel>,
    },
    ClaudeCli(ClaudeAgentConfig),
    Antigravity(AntigravityAgentConfig),
    Devin(DevinAgentConfig),
    Kiro(KiroAgentConfig),
}

impl Default for AgentRuntimeSpec {
    fn default() -> Self {
        Self::Rho {
            tools: ToolPolicy::All,
            model: ModelPolicy::Inherit,
            reasoning: None,
        }
    }
}

impl AgentRuntimeSpec {
    pub fn runtime(&self) -> AgentRuntime {
        match self {
            Self::Rho { .. } => AgentRuntime::Rho,
            Self::ClaudeCli(_) => AgentRuntime::ClaudeCli,
            Self::Antigravity(_) => AgentRuntime::Antigravity,
            Self::Devin(_) => AgentRuntime::Devin,
            Self::Kiro(_) => AgentRuntime::Kiro,
        }
    }

    /// Pass-through model for external runtimes: the session `model` option
    /// for Claude Code, Antigravity and Kiro, `devin_version` for Devin.
    ///
    /// `Some` for every external runtime (inner `None` keeps its default).
    /// `None` for Rho, which uses [`ModelPolicy`] instead.
    pub fn pass_through_model(&self) -> Option<&Option<String>> {
        match self {
            Self::ClaudeCli(config) => Some(&config.model),
            Self::Antigravity(config) => Some(&config.model),
            Self::Devin(config) => Some(&config.model),
            Self::Kiro(config) => Some(&config.model),
            Self::Rho { .. } => None,
        }
    }

    /// The options an external runtime's agent opens its session with
    /// (front matter `options:`, [`crate::runtime_options`]); `None` for
    /// Rho, which takes none.
    pub fn runtime_options(&self) -> Option<&RuntimeOptions> {
        match self {
            Self::ClaudeCli(config) => Some(&config.options),
            Self::Antigravity(config) => Some(&config.options),
            Self::Devin(config) => Some(&config.options),
            Self::Kiro(config) => Some(&config.options),
            Self::Rho { .. } => None,
        }
    }

    /// Mutable pass-through model for external runtimes.
    pub fn pass_through_model_mut(&mut self) -> Option<&mut Option<String>> {
        match self {
            Self::ClaudeCli(config) => Some(&mut config.model),
            Self::Antigravity(config) => Some(&mut config.model),
            Self::Devin(config) => Some(&mut config.model),
            Self::Kiro(config) => Some(&mut config.model),
            Self::Rho { .. } => None,
        }
    }
}

/// What a session another session started as this agent tells its
/// starter, and so how it runs: front matter `starter_hears`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StarterHears {
    /// The end of each turn its starter starts in it, the turn's only way
    /// to report; its prompts wait for the work they start, as its starter
    /// gave it no turns of the daemon's (`turn_ends`).
    #[default]
    TurnEnds,
    /// What it reports. It works on its own between reports, so the daemon
    /// runs it on its own turns, as a client that asks for them gets: it
    /// watches pull requests and hears the sessions it starts, and keeps
    /// both across a reopen (`reports`).
    Reports,
}

impl StarterHears {
    /// The front matter value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TurnEnds => "turn_ends",
            Self::Reports => "reports",
        }
    }

    /// The value front matter `value` names, if any: the inverse of
    /// [`Self::as_str`].
    pub fn from_front_matter(value: &str) -> Option<Self> {
        match value {
            "turn_ends" => Some(Self::TurnEnds),
            "reports" => Some(Self::Reports),
            _ => None,
        }
    }
}

/// The model a session another session started as this agent opens on:
/// front matter `session_model`. Only a Rho agent that names no model of
/// its own sets it, since its own model would replace either.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionModel {
    /// The one a person chose for the sessions its starter starts, as every
    /// started session opens on (`started_sessions`).
    #[default]
    StartedSessions,
    /// Its starter's own model, auth and reasoning, as they are when it
    /// starts; the sessions it starts still open on the chosen one
    /// (`starter`).
    Starter,
}

impl SessionModel {
    /// The front matter value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StartedSessions => "started_sessions",
            Self::Starter => "starter",
        }
    }

    /// The value front matter `value` names, if any: the inverse of
    /// [`Self::as_str`].
    pub fn from_front_matter(value: &str) -> Option<Self> {
        match value {
            "started_sessions" => Some(Self::StartedSessions),
            "starter" => Some(Self::Starter),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentDefinition {
    pub id: AgentId,
    pub description: String,
    pub prompt: PromptPolicy,
    pub runtime: AgentRuntimeSpec,
    pub starter_hears: StarterHears,
    pub session_model: SessionModel,
    /// Whether a session of this agent is compacted when it is quiet, just
    /// before its provider's prompt cache runs out: front matter
    /// `compact_when_quiet`. Only a Rho agent sets it.
    pub compact_when_quiet: bool,
}

impl AgentDefinition {
    /// Model policy for display and fingerprinting.
    ///
    /// Taken from the Rho arm, or reconstructed from an external CLI
    /// pass-through model string (`None` → inherit, `Some` → select).
    pub fn model_policy(&self) -> Cow<'_, ModelPolicy> {
        match self.runtime.pass_through_model() {
            Some(model) => Cow::Owned(pass_through_model_policy(model.as_deref())),
            None => match &self.runtime {
                AgentRuntimeSpec::Rho { model, .. } => Cow::Borrowed(model),
                AgentRuntimeSpec::ClaudeCli(_)
                | AgentRuntimeSpec::Antigravity(_)
                | AgentRuntimeSpec::Devin(_)
                | AgentRuntimeSpec::Kiro(_) => {
                    unreachable!("external CLI runtimes expose a pass-through model")
                }
            },
        }
    }

    /// Reasoning level for display and fingerprinting.
    pub fn reasoning(&self) -> Option<ReasoningLevel> {
        match &self.runtime {
            AgentRuntimeSpec::Rho { reasoning, .. } => *reasoning,
            AgentRuntimeSpec::ClaudeCli(config) => config.reasoning,
            AgentRuntimeSpec::Antigravity(_)
            | AgentRuntimeSpec::Devin(_)
            | AgentRuntimeSpec::Kiro(_) => None,
        }
    }

    /// Whether this definition asks for fast serving. Only pinned Rho
    /// selections can.
    pub fn fast(&self) -> bool {
        self.model_policy()
            .selection()
            .is_some_and(|selection| selection.fast)
    }

    /// Current semantic fingerprint (v2). New sessions store this value.
    pub fn fingerprint(&self) -> AgentFingerprint {
        self.hash_semantic(FingerprintEncoding::V2)
    }

    /// Pre-runtime-axis v1 fingerprint for Rho definitions that still mean the
    /// same thing under default runtime encoding.
    ///
    /// Present only when behavior maps to the historical shape: `runtime: rho`,
    /// `inherit_claude_config: false`, and Rho tool policy. Used so sessions
    /// created before the runtime axis can resume without treating unchanged
    /// builtins as definition changes. Absent for Claude agents and any
    /// definition that cannot be expressed in the old encoding, such as one
    /// that reports to its starter, opens on its starter's model, or is
    /// compacted when quiet.
    pub fn legacy_v1_fingerprint(&self) -> Option<AgentFingerprint> {
        if self.compact_when_quiet {
            return None;
        }
        match (&self.runtime, self.starter_hears, self.session_model) {
            (
                AgentRuntimeSpec::Rho { tools, .. },
                StarterHears::TurnEnds,
                SessionModel::StartedSessions,
            ) => Some(self.hash_semantic(FingerprintEncoding::LegacyV1 { tools })),
            (AgentRuntimeSpec::Rho { .. }, StarterHears::Reports, _)
            | (AgentRuntimeSpec::Rho { .. }, _, SessionModel::Starter)
            | (
                AgentRuntimeSpec::ClaudeCli(_)
                | AgentRuntimeSpec::Antigravity(_)
                | AgentRuntimeSpec::Devin(_)
                | AgentRuntimeSpec::Kiro(_),
                _,
                _,
            ) => None,
        }
    }

    /// True when `stored` is the current fingerprint or an exact accepted
    /// legacy v1 fingerprint for this definition.
    pub fn accepts_stored_fingerprint(&self, stored: &str) -> bool {
        if self.fingerprint().to_string() == stored {
            return true;
        }
        self.legacy_v1_fingerprint()
            .is_some_and(|fingerprint| fingerprint.to_string() == stored)
    }

    fn hash_semantic(&self, encoding: FingerprintEncoding<'_>) -> AgentFingerprint {
        let mut hash = Sha256::new();
        match encoding {
            FingerprintEncoding::V2 => hash_field(&mut hash, b"rho-agent-definition-v2"),
            FingerprintEncoding::LegacyV1 { .. } => {
                hash_field(&mut hash, b"rho-agent-definition-v1")
            }
        }
        hash_field(&mut hash, self.id.as_str().as_bytes());
        hash_field(&mut hash, self.description.as_bytes());
        match &self.prompt {
            PromptPolicy::Extend(text) => {
                hash_field(&mut hash, b"prompt:extend");
                hash_field(&mut hash, text.as_bytes());
            }
            PromptPolicy::Replace(text) => {
                hash_field(&mut hash, b"prompt:replace");
                hash_field(&mut hash, text.as_bytes());
            }
        }
        match self.model_policy().as_ref() {
            ModelPolicy::Inherit => hash_field(&mut hash, b"model:inherit"),
            ModelPolicy::Prefer(selection) => hash_selection(&mut hash, b"model:prefer", selection),
            ModelPolicy::Require(selection) => {
                hash_selection(&mut hash, b"model:require", selection)
            }
            ModelPolicy::Select(selection) => hash_selection(&mut hash, b"model:select", selection),
        }
        match encoding {
            FingerprintEncoding::V2 => {
                hash_field(&mut hash, b"runtime");
                hash_field(&mut hash, self.runtime.runtime().as_str().as_bytes());
                match &self.runtime {
                    AgentRuntimeSpec::Rho {
                        tools: ToolPolicy::All,
                        ..
                    } => hash_field(&mut hash, b"tools:rho:all"),
                    AgentRuntimeSpec::Rho {
                        tools: ToolPolicy::Allow(tools),
                        ..
                    } => {
                        hash_field(&mut hash, b"tools:rho:allow");
                        for tool in tools {
                            hash_field(&mut hash, tool.as_str().as_bytes());
                        }
                    }
                    AgentRuntimeSpec::ClaudeCli(config) => {
                        hash_field(&mut hash, b"tools:claude");
                        for tool in config.tools.as_slice() {
                            hash_field(&mut hash, tool.as_bytes());
                        }
                    }
                    AgentRuntimeSpec::Antigravity(config) => {
                        hash_field(&mut hash, b"tools:antigravity");
                        for tool in &config.tools {
                            hash_field(&mut hash, tool.as_name().as_bytes());
                        }
                    }
                    // Devin's own, which a definition does not list.
                    AgentRuntimeSpec::Devin(_) => hash_field(&mut hash, b"tools:devin"),
                    // The permission mode's, which a definition does not list.
                    AgentRuntimeSpec::Kiro(_) => hash_field(&mut hash, b"tools:kiro"),
                }
            }
            FingerprintEncoding::LegacyV1 { tools } => match tools {
                ToolPolicy::All => hash_field(&mut hash, b"tools:all"),
                ToolPolicy::Allow(tools) => {
                    hash_field(&mut hash, b"tools:allow");
                    for tool in tools {
                        hash_field(&mut hash, tool.as_str().as_bytes());
                    }
                }
            },
        }
        if let Some(reasoning) = self.reasoning() {
            hash_field(&mut hash, b"reasoning:some");
            hash_field(&mut hash, reasoning.to_string().as_bytes());
        } else {
            hash_field(&mut hash, b"reasoning:none");
        }
        if matches!(encoding, FingerprintEncoding::V2) {
            if matches!(
                self.runtime,
                AgentRuntimeSpec::ClaudeCli(ClaudeAgentConfig {
                    inherit_claude_config: true,
                    ..
                })
            ) {
                hash_field(&mut hash, b"inherit_claude_config:true");
            } else {
                hash_field(&mut hash, b"inherit_claude_config:false");
            }
            // Hashed only when set, so every definition written before the
            // field keeps its fingerprint and its sessions keep reopening.
            match self.starter_hears {
                StarterHears::TurnEnds => {}
                StarterHears::Reports => hash_field(&mut hash, b"starter_hears:reports"),
            }
            match self.session_model {
                SessionModel::StartedSessions => {}
                SessionModel::Starter => hash_field(&mut hash, b"session_model:starter"),
            }
            if self.compact_when_quiet {
                hash_field(&mut hash, b"compact_when_quiet:true");
            }
            for (id, value) in self
                .runtime
                .runtime_options()
                .into_iter()
                .flat_map(RuntimeOptions::iter)
            {
                hash_field(&mut hash, b"option");
                hash_field(&mut hash, id.as_bytes());
                hash_field(&mut hash, value.as_bytes());
            }
        }
        AgentFingerprint(hash.finalize().into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FingerprintEncoding<'a> {
    V2,
    /// Pre-runtime-axis encoding. Only Rho definitions can express it, so the
    /// tool policy arrives as data and no Claude case can occur here.
    LegacyV1 {
        tools: &'a ToolPolicy,
    },
}

fn pass_through_model_policy(model: Option<&str>) -> ModelPolicy {
    match model {
        None => ModelPolicy::Inherit,
        Some(model) => ModelPolicy::Select(ModelSelection {
            provider: None,
            model: model.to_string(),
            auth: None,
            fast: false,
        }),
    }
}

fn hash_selection(hash: &mut Sha256, policy: &[u8], selection: &ModelSelection) {
    hash_field(hash, policy);
    hash_field(hash, selection.provider.as_deref().unwrap_or("").as_bytes());
    hash_field(hash, selection.model.as_bytes());
    // Only hash explicit auth pins so definitions without `auth` keep the same
    // fingerprint as before this field existed.
    if let Some(auth) = selection.auth.as_deref() {
        hash_field(hash, b"auth");
        hash_field(hash, auth.as_bytes());
    }
    // Likewise only an explicit opt-in changes the fingerprint.
    if selection.fast {
        hash_field(hash, b"fast:true");
    }
}

fn hash_field(hash: &mut Sha256, value: &[u8]) {
    hash.update((value.len() as u64).to_be_bytes());
    hash.update(value);
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct AgentFingerprint([u8; 32]);

impl fmt::Display for AgentFingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl FromStr for AgentFingerprint {
    type Err = AgentFingerprintParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(AgentFingerprintParseError);
        }
        let mut bytes = [0_u8; 32];
        for (index, chunk) in value.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            let text = std::str::from_utf8(chunk).map_err(|_| AgentFingerprintParseError)?;
            bytes[index] = u8::from_str_radix(text, 16).map_err(|_| AgentFingerprintParseError)?;
        }
        Ok(Self(bytes))
    }
}

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
#[error("agent fingerprint must contain exactly 64 hexadecimal characters")]
pub struct AgentFingerprintParseError;
