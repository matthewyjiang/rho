use crate::SessionId;
use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

/// Independently grantable classes of security-sensitive work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum CapabilityKind {
    Read,
    Write,
    Process,
    Network,
    Skill,
    InstructionDiscovery,
    /// Acting on another agent session: starting, prompting, steering, or
    /// cancelling it. Watching one needs no capability of this kind.
    SessionControl,
    /// Running a tool as a whole, when what it does inside is not authorized
    /// step by step, as with a tool that someone else wrote.
    Tool,
}

impl CapabilityKind {
    /// Stable lowercase label for diagnostics and host UI.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Process => "process",
            Self::Network => "network",
            Self::Skill => "skill",
            Self::InstructionDiscovery => "instruction discovery",
            Self::SessionControl => "session control",
            Self::Tool => "tool",
        }
    }
}

/// Identifies whether an operation comes from trusted host code or an SDK/application built-in.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CapabilitySource {
    HostProvidedTool { name: String },
    BuiltInTool { name: String },
    PromptConstruction,
}

impl CapabilitySource {
    pub fn host_tool(name: impl Into<String>) -> Self {
        Self::HostProvidedTool { name: name.into() }
    }

    pub fn built_in_tool(name: impl Into<String>) -> Self {
        Self::BuiltInTool { name: name.into() }
    }
}

/// Filesystem scope containing a resolved path.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PathScope {
    /// Path under the workspace's primary root.
    PrimaryWorkspace,
    /// Path under a canonical root deliberately attached by the host.
    GrantedRoot { root: PathBuf },
    /// Path outside the primary root accepted through unrestricted resolution.
    UnrestrictedFilesystem,
}

/// How an executable name is resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExecutableSelection {
    ExactPath,
    SearchPath,
}

/// How a process executable is selected.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProcessInvocation {
    Executable {
        executable: PathBuf,
        selection: ExecutableSelection,
        arguments: Vec<String>,
    },
    Shell {
        executable: PathBuf,
        selection: ExecutableSelection,
        arguments: Vec<String>,
        command: String,
    },
}

impl ProcessInvocation {
    pub fn executable(executable: impl Into<PathBuf>, arguments: Vec<String>) -> Self {
        Self::Executable {
            executable: executable.into(),
            selection: ExecutableSelection::ExactPath,
            arguments,
        }
    }

    /// Creates a direct executable invocation resolved through the inherited `PATH`.
    pub fn executable_from_path(executable: impl Into<PathBuf>, arguments: Vec<String>) -> Self {
        Self::Executable {
            executable: executable.into(),
            selection: ExecutableSelection::SearchPath,
            arguments,
        }
    }

    pub fn shell(
        executable: impl Into<PathBuf>,
        arguments: Vec<String>,
        command: impl Into<String>,
    ) -> Self {
        Self::Shell {
            executable: executable.into(),
            selection: ExecutableSelection::ExactPath,
            arguments,
            command: command.into(),
        }
    }

    pub fn shell_from_path(
        executable: impl Into<PathBuf>,
        arguments: Vec<String>,
        command: impl Into<String>,
    ) -> Self {
        Self::Shell {
            executable: executable.into(),
            selection: ExecutableSelection::SearchPath,
            arguments,
            command: command.into(),
        }
    }

    pub fn executable_path(&self) -> &Path {
        match self {
            Self::Executable { executable, .. } | Self::Shell { executable, .. } => executable,
        }
    }

    pub fn executable_selection(&self) -> ExecutableSelection {
        match self {
            Self::Executable { selection, .. } | Self::Shell { selection, .. } => *selection,
        }
    }

    pub fn arguments(&self) -> &[String] {
        match self {
            Self::Executable { arguments, .. } | Self::Shell { arguments, .. } => arguments,
        }
    }

    /// Returns shell text only when execution explicitly uses a shell.
    pub fn shell_command(&self) -> Option<&str> {
        match self {
            Self::Shell { command, .. } => Some(command),
            Self::Executable { .. } => None,
        }
    }

    pub fn uses_shell(&self) -> bool {
        matches!(self, Self::Shell { .. })
    }
}

impl fmt::Debug for ProcessInvocation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct(match self {
            Self::Executable { .. } => "Executable",
            Self::Shell { .. } => "Shell",
        });
        debug.field("executable", &self.executable_path());
        debug.field("selection", &self.executable_selection());
        debug.field("argument_count", &self.arguments().len());
        if self.uses_shell() {
            debug.field("command", &"[redacted]");
        }
        debug.finish()
    }
}

/// Ambient environment made available to a child process.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProcessEnvironment {
    Empty,
    InheritAll,
    InheritListed {
        variable_names: Vec<String>,
    },
    /// Inherit the ambient environment after removing these variable names.
    ///
    /// Appended after existing variants so published discriminants stay stable.
    InheritExcept {
        variable_names: Vec<String>,
    },
    /// Exactly these variables, none of the ambient environment, such as a
    /// daemon client's (#1659).
    Explicit {
        variables: EnvironmentVariables,
    },
}

/// Environment variables a process runs with in place of the ambient
/// environment. Values are secrets, so `Debug` shows only how many there
/// are. Clones share one map.
#[derive(Clone, PartialEq, Eq)]
pub struct EnvironmentVariables(Arc<BTreeMap<String, String>>);

impl EnvironmentVariables {
    /// The value of `name`, if set.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    /// Every variable, by name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }

    /// How many variables there are.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl FromIterator<(String, String)> for EnvironmentVariables {
    fn from_iter<I: IntoIterator<Item = (String, String)>>(variables: I) -> Self {
        Self(Arc::new(variables.into_iter().collect()))
    }
}

impl fmt::Debug for EnvironmentVariables {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EnvironmentVariables")
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}

impl ProcessEnvironment {
    /// Inherit ambient variables except the provided names.
    pub fn inherit_except(variable_names: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let mut variable_names: Vec<String> = variable_names.into_iter().map(Into::into).collect();
        variable_names.sort_unstable();
        variable_names.dedup();
        if variable_names.is_empty() {
            return Self::InheritAll;
        }
        Self::InheritExcept { variable_names }
    }
}

/// Explicit bounds on process runtime and captured output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessOutputLimits {
    max_output_bytes: usize,
    timeout: Option<Duration>,
}

impl ProcessOutputLimits {
    pub fn new(max_output_bytes: usize, timeout: Option<Duration>) -> Self {
        Self {
            max_output_bytes: max_output_bytes.max(1),
            timeout,
        }
    }

    pub fn max_output_bytes(&self) -> usize {
        self.max_output_bytes
    }

    pub fn timeout(&self) -> Option<Duration> {
        self.timeout
    }
}

/// A host check can narrow process permission, never grant it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CommandRestriction {
    /// Ask a person. The key distinguishes revisions of the same check.
    Ask {
        reason: String,
        key: String,
    },
    Stop(String),
}

/// Complete, structured process facts presented to policy and approval handlers.
///
/// Equality ignores [`Self::requested_command`]: approval identity, including
/// "Allow for session", is the process that runs, not the text that led to it.
#[derive(Clone)]
pub struct ProcessExecution {
    working_directory: PathBuf,
    invocation: ProcessInvocation,
    environment: ProcessEnvironment,
    output_limits: ProcessOutputLimits,
    requested_command: Option<String>,
    restriction: Option<Arc<CommandRestriction>>,
}

impl PartialEq for ProcessExecution {
    fn eq(&self, other: &Self) -> bool {
        self.working_directory == other.working_directory
            && self.invocation == other.invocation
            && self.environment == other.environment
            && self.output_limits == other.output_limits
            && self.restriction == other.restriction
    }
}

impl Eq for ProcessExecution {}

impl ProcessExecution {
    pub fn new(
        working_directory: impl Into<PathBuf>,
        invocation: ProcessInvocation,
        environment: ProcessEnvironment,
        output_limits: ProcessOutputLimits,
    ) -> Self {
        Self {
            working_directory: working_directory.into(),
            invocation,
            environment,
            output_limits,
            requested_command: None,
            restriction: None,
        }
    }

    pub fn with_restriction(mut self, restriction: Option<CommandRestriction>) -> Self {
        self.restriction = restriction.map(Arc::new);
        self
    }

    /// Records the command the model asked for when the host rewrote it into
    /// the invocation that runs.
    /// Leave it unset when nothing was rewritten.
    pub fn with_requested_command(mut self, command: impl Into<String>) -> Self {
        self.requested_command = Some(command.into());
        self
    }

    pub fn working_directory(&self) -> &Path {
        &self.working_directory
    }

    pub fn invocation(&self) -> &ProcessInvocation {
        &self.invocation
    }

    pub fn environment(&self) -> &ProcessEnvironment {
        &self.environment
    }

    pub fn output_limits(&self) -> ProcessOutputLimits {
        self.output_limits
    }

    /// The command the model asked for, present only when the host rewrote it.
    /// Informational: policy and approval act on [`Self::invocation`].
    pub fn requested_command(&self) -> Option<&str> {
        self.requested_command.as_deref()
    }
}

impl fmt::Debug for ProcessExecution {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProcessExecution")
            .field("working_directory", &self.working_directory)
            .field("invocation", &self.invocation)
            .field("environment", &self.environment)
            .field("output_limits", &self.output_limits)
            .field("requested_command", &self.requested_command)
            .finish()
    }
}

/// Destination of a network-capable operation.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum NetworkTarget {
    Url(String),
    ToolManaged,
    /// Acting on the page loaded from this URL as a user would: a click,
    /// typing, or setting a form field. Unlike reaching a URL, it can change
    /// state on the site, such as by submitting a form, so a read-only
    /// policy may deny it.
    PageAction(String),
}

impl NetworkTarget {
    pub fn url(&self) -> Option<&str> {
        match self {
            Self::Url(url) | Self::PageAction(url) => Some(url),
            Self::ToolManaged => None,
        }
    }
}

impl fmt::Debug for NetworkTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let origin = |url: &str| {
            url::Url::parse(url)
                .ok()
                .map(|parsed| parsed.origin().ascii_serialization())
                .unwrap_or_else(|| "[invalid url]".into())
        };
        match self {
            Self::Url(url) => formatter.debug_tuple("Url").field(&origin(url)).finish(),
            Self::PageAction(url) => formatter
                .debug_tuple("PageAction")
                .field(&origin(url))
                .finish(),
            Self::ToolManaged => formatter.write_str("ToolManaged"),
        }
    }
}

/// Structured operation evaluated by a workspace policy.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CapabilityOperation {
    ReadPath { path: PathBuf, scope: PathScope },
    WritePath { path: PathBuf, scope: PathScope },
    ExecuteProcess(ProcessExecution),
    NetworkAccess(NetworkTarget),
    LoadSkill { name: String, path: Option<PathBuf> },
    DiscoverInstructions { path: PathBuf, scope: PathScope },
    ControlSession(SessionControlTarget),
    UseTool(ToolUse),
}

/// What a tool says a call can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ToolAccess {
    /// Nothing.
    Read,
    /// Nothing, but it reaches the network.
    Network,
    /// Something.
    Write,
}

impl ToolAccess {
    /// Stable lowercase label for diagnostics and host UI.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Network => "network",
            Self::Write => "write",
        }
    }
}

/// One call of a tool that is authorized as a whole. `access` is the word of
/// the tool's author.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ToolUse {
    pub name: String,
    pub access: ToolAccess,
    pub arguments: serde_json::Value,
}

impl ToolUse {
    pub fn new(name: impl Into<String>, access: ToolAccess, arguments: serde_json::Value) -> Self {
        Self {
            name: name.into(),
            access,
            arguments,
        }
    }
}

/// What a session-control operation does to an agent session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SessionControlAction {
    /// Start a session with a first prompt.
    New,
    /// Start a session's next turn.
    Prompt,
    /// Give a running turn input for its next model request.
    Steer,
    /// Cancel the turn in progress.
    Cancel,
    /// Answer a question the session asks, for the session that started
    /// it. Never an approval: those wait for a person.
    Answer,
    /// Mark an inactive session under the caller as done.
    Done,
}

impl SessionControlAction {
    /// Stable lowercase label for diagnostics and host UI.
    pub const fn label(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Prompt => "prompt",
            Self::Steer => "steer",
            Self::Cancel => "cancel",
            Self::Answer => "answer",
            Self::Done => "done",
        }
    }
}

/// The agent session an operation acts on: one it starts, prompts, steers,
/// cancels, or answers a question of. Every field is part of the request, so an approval
/// remembered for the session covers only an identical request: the same
/// text sent to the same session.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionControlTarget {
    pub action: SessionControlAction,
    /// The session; `None` for one the operation starts.
    pub session: Option<SessionId>,
    /// The session's workspace: on a linked machine, `@<machine>:<path>`, a
    /// relative path, so a rule for a folder of this machine's never
    /// matches another machine's.
    pub workspace: PathBuf,
    /// The text the operation sends: a new session's first prompt, a
    /// prompt's or steer's text, or an answer's answers. `None` for an
    /// operation that sends nothing: a cancel, or one whose purpose says what
    /// it does, such as pausing the trigger that sends there.
    pub text: Option<String>,
}

impl SessionControlTarget {
    /// Starting a session in `workspace` with the first prompt `text`.
    pub fn start(workspace: impl Into<PathBuf>, text: impl Into<String>) -> Self {
        Self {
            action: SessionControlAction::New,
            session: None,
            workspace: workspace.into(),
            text: Some(text.into()),
        }
    }

    /// Acting on `session`, in `workspace`, with `action`.
    pub fn on(
        action: SessionControlAction,
        session: SessionId,
        workspace: impl Into<PathBuf>,
    ) -> Self {
        Self {
            action,
            session: Some(session),
            workspace: workspace.into(),
            text: None,
        }
    }

    /// This operation, sending `text`.
    pub fn with_text(self, text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
            ..self
        }
    }
}

/// Security-sensitive authority requested by a tool or prompt adapter.
///
/// Every part is the request's identity, so an approval remembered for the
/// session covers only the same operation, from the same source, for the same
/// [`Self::purpose`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapabilityRequest {
    operation: CapabilityOperation,
    source: CapabilitySource,
    legacy_hook_source: Option<Box<CapabilitySource>>,
    purpose: Option<String>,
}

impl CapabilityRequest {
    pub fn command_restriction(&self) -> Option<&CommandRestriction> {
        match &self.operation {
            CapabilityOperation::ExecuteProcess(process) => process.restriction.as_deref(),
            _ => None,
        }
    }

    pub fn new(operation: CapabilityOperation, source: CapabilitySource) -> Self {
        Self {
            operation,
            source,
            legacy_hook_source: None,
            purpose: None,
        }
    }

    /// Also match `before_tool_use` handlers for a previous source. This
    /// never substitutes that source for policy or remembered approvals.
    pub fn with_legacy_hook_source(self, source: CapabilitySource) -> Self {
        Self {
            legacy_hook_source: Some(Box::new(source)),
            ..self
        }
    }

    /// The previous source for blocking hooks, if one was configured.
    pub fn legacy_hook_source(&self) -> Option<&CapabilitySource> {
        self.legacy_hook_source.as_deref()
    }

    /// Says what the operation is for, when it does more than its own facts
    /// show, such as a command that a schedule will run again and again. An
    /// approval's [`reason`](super::ApprovalRequest::reason) says it.
    pub fn with_purpose(self, purpose: impl Into<String>) -> Self {
        Self {
            purpose: Some(purpose.into()),
            ..self
        }
    }

    pub fn read_path(path: impl Into<PathBuf>, scope: PathScope, source: CapabilitySource) -> Self {
        Self::new(
            CapabilityOperation::ReadPath {
                path: path.into(),
                scope,
            },
            source,
        )
    }

    pub fn write_path(
        path: impl Into<PathBuf>,
        scope: PathScope,
        source: CapabilitySource,
    ) -> Self {
        Self::new(
            CapabilityOperation::WritePath {
                path: path.into(),
                scope,
            },
            source,
        )
    }

    pub fn process(execution: ProcessExecution, source: CapabilitySource) -> Self {
        Self::new(CapabilityOperation::ExecuteProcess(execution), source)
    }

    pub fn network(target: NetworkTarget, source: CapabilitySource) -> Self {
        Self::new(CapabilityOperation::NetworkAccess(target), source)
    }

    pub fn skill(name: impl Into<String>, path: Option<PathBuf>, source: CapabilitySource) -> Self {
        Self::new(
            CapabilityOperation::LoadSkill {
                name: name.into(),
                path,
            },
            source,
        )
    }

    pub fn instruction_discovery(
        path: impl Into<PathBuf>,
        scope: PathScope,
        source: CapabilitySource,
    ) -> Self {
        Self::new(
            CapabilityOperation::DiscoverInstructions {
                path: path.into(),
                scope,
            },
            source,
        )
    }

    pub fn session_control(target: SessionControlTarget, source: CapabilitySource) -> Self {
        Self::new(CapabilityOperation::ControlSession(target), source)
    }

    pub fn tool_use(tool: ToolUse, source: CapabilitySource) -> Self {
        Self::new(CapabilityOperation::UseTool(tool), source)
    }

    pub fn operation(&self) -> &CapabilityOperation {
        &self.operation
    }

    pub fn source(&self) -> &CapabilitySource {
        &self.source
    }

    /// What the operation is for, if the source says.
    pub fn purpose(&self) -> Option<&str> {
        self.purpose.as_deref()
    }

    pub fn kind(&self) -> CapabilityKind {
        match self.operation {
            CapabilityOperation::ReadPath { .. } => CapabilityKind::Read,
            CapabilityOperation::WritePath { .. } => CapabilityKind::Write,
            CapabilityOperation::ExecuteProcess(_) => CapabilityKind::Process,
            CapabilityOperation::NetworkAccess(_) => CapabilityKind::Network,
            CapabilityOperation::LoadSkill { .. } => CapabilityKind::Skill,
            CapabilityOperation::DiscoverInstructions { .. } => {
                CapabilityKind::InstructionDiscovery
            }
            CapabilityOperation::ControlSession(_) => CapabilityKind::SessionControl,
            CapabilityOperation::UseTool(_) => CapabilityKind::Tool,
        }
    }

    pub(crate) fn is_outside_primary_root(&self) -> bool {
        let scope = match &self.operation {
            CapabilityOperation::ReadPath { scope, .. }
            | CapabilityOperation::WritePath { scope, .. }
            | CapabilityOperation::DiscoverInstructions { scope, .. } => scope,
            CapabilityOperation::ExecuteProcess(_)
            | CapabilityOperation::NetworkAccess(_)
            | CapabilityOperation::LoadSkill { .. }
            | CapabilityOperation::UseTool(_)
            // The target's workspace names the session, not a path the
            // operation reads or writes.
            | CapabilityOperation::ControlSession(_) => return false,
        };
        match scope {
            PathScope::PrimaryWorkspace => false,
            PathScope::GrantedRoot { .. } | PathScope::UnrestrictedFilesystem => true,
        }
    }
}
