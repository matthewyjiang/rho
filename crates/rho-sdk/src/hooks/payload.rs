use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::{
    workspace::{
        CapabilityOperation, CapabilityRequest, CapabilitySource, NetworkTarget, PathScope,
        ProcessEnvironment, ProcessExecution, ProcessInvocation, SessionControlAction,
    },
    StopReason,
};

use super::bounds::{
    bounded_path, bounded_string, bounded_tail_string, HookPayloadBounds, HookTruncation,
};

/// Which configured tool the event is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HookTool {
    /// Canonical tool name. Matchers compare against this, never a display name.
    pub name: String,
    /// Identity of the individual call, present for tool events inside a run.
    pub call_id: Option<String>,
}

/// Name reported when a capability comes from prompt construction rather than a
/// tool call. It is not a valid tool name, so no `tools` matcher selects it.
pub const PROMPT_CONSTRUCTION_TOOL: &str = "<prompt>";

/// Filesystem scope a path was resolved in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookPathScope {
    PrimaryWorkspace,
    GrantedRoot,
    UnrestrictedFilesystem,
}

/// Ambient environment class handed to a child process.
///
/// Variable *values* are never included. A hook that needs a value must read it
/// from its own allowlisted environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookProcessEnvironment {
    Empty,
    InheritAll,
    InheritListed,
    InheritExcept,
    Explicit,
}

/// Safe structured summary of the authority a tool asked for.
///
/// Built from the already-structured capability request, not by scraping
/// argument prose. Paths and command text are included because deny hooks exist
/// to inspect them; credentials, headers, and environment values are not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookCapability {
    ReadPath {
        path: PathBuf,
        scope: HookPathScope,
    },
    WritePath {
        path: PathBuf,
        scope: HookPathScope,
    },
    ExecuteProcess {
        working_directory: PathBuf,
        executable: PathBuf,
        arguments: Vec<String>,
        /// Script text, present only when execution really goes through a shell.
        /// This is the command that runs, after any host rewrite.
        shell_command: Option<String>,
        /// The command the model asked for, present only when the host
        /// rewrote it. Omitted from the wire when absent.
        #[serde(skip_serializing_if = "Option::is_none")]
        requested_command: Option<String>,
        environment: HookProcessEnvironment,
    },
    NetworkAccess {
        /// Destination with userinfo and query string removed.
        url: Option<String>,
        host: Option<String>,
        /// Whether the original URL carried a query string.
        query_present: bool,
    },
    LoadSkill {
        name: String,
        path: Option<PathBuf>,
    },
    DiscoverInstructions {
        path: PathBuf,
        scope: HookPathScope,
    },
    /// Acting on another agent session: `action` is what the tool does to
    /// it (`new`, `prompt`, `steer`, `cancel`, or `answer`, which answers
    /// one of its questions), `session` the session, `null` for one it
    /// starts, `workspace` the session's workspace, and `text` what the
    /// operation sends, or, when it sends nothing, what it does, such as
    /// "Remove trigger `ci`. Nothing is sent or started." `null` for a cancel.
    ControlSession {
        action: String,
        session: Option<String>,
        workspace: PathBuf,
        text: Option<String>,
    },
    /// A call of an extension's tool, authorized as a whole before its script
    /// starts. `access` is what the extension says the tool can change (`read`,
    /// `network` or `write`), and `arguments` the call's, as JSON text.
    UseTool {
        name: String,
        access: String,
        arguments: String,
    },
}

/// Host policy result a blocking hook is allowed to see.
///
/// A denied capability never reaches a hook, so this never reports `deny`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookPolicyOutcome {
    Allow,
    RequireApproval,
}

/// How a tool call resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookToolStatus {
    Succeeded,
    Failed,
    Unavailable,
}

/// Exit status and output of the process an `after_tool_use` call ran.
///
/// Present only for calls that ran a process to completion. A call that timed
/// out, was cancelled, never started, or left its process running in the
/// background has no process result.
///
/// Output is cut at two layers. The tool keeps what it can under its own budget
/// and sets `truncated` when it lost some. Past the hook field bound, each
/// stream then keeps its last bytes and is named in `bounds.fields`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct HookProcessResult {
    /// Exit code, or `None` when the process ended without one (for example,
    /// killed by a signal).
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// Whether the tool lost process output before hooks saw it.
    pub truncated: bool,
}

impl HookProcessResult {
    pub(crate) fn from_result(
        result: &crate::tool::ProcessResult,
        bounds: HookPayloadBounds,
        truncation: &mut HookTruncation,
    ) -> Self {
        Self {
            exit_code: result.exit_code(),
            stdout: bounded_tail_string(
                result.stdout(),
                "payload.process.stdout",
                bounds,
                truncation,
            ),
            stderr: bounded_tail_string(
                result.stderr(),
                "payload.process.stderr",
                bounds,
                truncation,
            ),
            truncated: result.is_truncated(),
        }
    }
}

/// Sanitized failure detail for a post-action event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HookFailure {
    pub kind: String,
    pub message: String,
}

#[derive(Clone, Copy)]
pub(crate) enum ToolOutcomeRef<'a> {
    Completed(&'a crate::tool::ToolOutput),
    Failed(crate::tool::ToolErrorKind, &'a str),
    Unavailable,
}

impl<'a> ToolOutcomeRef<'a> {
    /// Process result attached to a completed call, including one marked failed.
    pub(crate) fn process_result(self) -> Option<&'a crate::tool::ProcessResult> {
        match self {
            Self::Completed(output) => output.process_result(),
            Self::Failed(..) | Self::Unavailable => None,
        }
    }

    /// Hook status of the call, with the failure to report when it failed.
    ///
    /// A completed output marked failed reports as an execution failure.
    pub(crate) fn status(self) -> (HookToolStatus, Option<BoundedFailure<'a>>) {
        let (kind, message) = match self {
            Self::Completed(output) if output.is_failure() => {
                (crate::tool::ToolErrorKind::Execution, output.content())
            }
            Self::Completed(_) => return (HookToolStatus::Succeeded, None),
            Self::Failed(kind, message) => (kind, message),
            Self::Unavailable => return (HookToolStatus::Unavailable, None),
        };
        (
            HookToolStatus::Failed,
            Some(BoundedFailure {
                kind: tool_error_label(kind),
                message,
                field: "payload.failure",
            }),
        )
    }
}

impl<'a> From<&'a crate::ToolCompletion> for ToolOutcomeRef<'a> {
    fn from(completion: &'a crate::ToolCompletion) -> Self {
        match completion {
            // `status` reads the failure flag from the output itself.
            crate::ToolCompletion::Completed(output) => Self::Completed(output),
            crate::ToolCompletion::Failure(failure) => {
                Self::Failed(failure.kind(), failure.message())
            }
            crate::ToolCompletion::Unavailable => Self::Unavailable,
        }
    }
}

pub(crate) const fn tool_error_label(kind: crate::tool::ToolErrorKind) -> &'static str {
    match kind {
        crate::tool::ToolErrorKind::InvalidArguments => "invalid_arguments",
        crate::tool::ToolErrorKind::Execution => "execution",
        crate::tool::ToolErrorKind::PolicyDenied => "policy_denied",
        crate::tool::ToolErrorKind::Cancelled => "cancelled",
    }
}

pub(crate) struct BoundedFailure<'a> {
    pub(crate) kind: &'a str,
    pub(crate) message: &'a str,
    pub(crate) field: &'a str,
}

/// Why a successful run stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookStopReason {
    EndTurn,
    MaxSteps,
    MaxTokens,
    Refusal,
}

impl From<StopReason> for HookStopReason {
    fn from(reason: StopReason) -> Self {
        match reason {
            StopReason::EndTurn => Self::EndTurn,
            StopReason::MaxSteps => Self::MaxSteps,
            StopReason::MaxTokens => Self::MaxTokens,
            StopReason::Refusal => Self::Refusal,
        }
    }
}

/// Event-specific body of a [`HookEnvelope`](super::HookEnvelope).
///
/// Variants exist only for delivered events. The event kind on the envelope
/// selects which shape a handler should read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
#[non_exhaustive]
pub enum HookPayload {
    SessionStarted(SessionStartedPayload),
    BeforeToolUse(BeforeToolUsePayload),
    AfterToolUse(AfterToolUsePayload),
    RunCompleted(RunCompletedPayload),
    RunFailed(RunFailedPayload),
    InputRequested(InputRequestedPayload),
    SessionCompleted(SessionCompletedPayload),
    SessionFailed(SessionFailedPayload),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SessionStartedPayload {
    /// Model identity the session was created with, for example `anthropic/opus`.
    pub model: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BeforeToolUsePayload {
    pub tool: HookTool,
    pub capability: HookCapability,
    pub policy: HookPolicyOutcome,
}

/// Outcome of a tool call delivered to observational hooks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AfterToolUsePayload {
    pub tool: HookTool,
    /// First capability the call passed to authorize; `None` (JSON `null`)
    /// when it never authorized. Multi-capability calls still emit one
    /// `before_tool_use` per request; this reports only the first. Policy
    /// denials still include the request.
    pub capability: Option<HookCapability>,
    /// How the process the call ran exited; `None` (JSON `null`) when it ran
    /// no process to completion: the tool runs none, or the call was denied,
    /// timed out, was cancelled, or left its process running.
    pub process: Option<HookProcessResult>,
    pub status: HookToolStatus,
    pub failure: Option<HookFailure>,
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunCompletedPayload {
    pub stop_reason: HookStopReason,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunFailedPayload {
    pub failure: HookFailure,
}

/// What a run waits for a person to answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InputRequestedPayload {
    pub kind: HookInputKind,
    /// What is asked, in one line: an approval's operation and any policy
    /// reason, a plan's first line, or a questionnaire's title. For an approval
    /// to start or message a session it ends with the first line of what is
    /// sent there.
    pub summary: String,
}

/// The kind of answer a run waits for. Plan approvals are reported by hosts
/// that offer a plan mode; the SDK itself asks only for the other two.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookInputKind {
    /// May a tool use a capability?
    Approval,
    /// May the session leave plan mode to carry out its plan?
    PlanApproval,
    /// Questions for the user.
    Question,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SessionCompletedPayload {
    pub runs: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SessionFailedPayload {
    pub failure: HookFailure,
}

impl HookPayload {
    pub(crate) const fn event(&self) -> super::HookEventKind {
        match self {
            Self::SessionStarted(_) => super::HookEventKind::SessionStarted,
            Self::BeforeToolUse(_) => super::HookEventKind::BeforeToolUse,
            Self::AfterToolUse(_) => super::HookEventKind::AfterToolUse,
            Self::RunCompleted(_) => super::HookEventKind::RunCompleted,
            Self::RunFailed(_) => super::HookEventKind::RunFailed,
            Self::InputRequested(_) => super::HookEventKind::InputRequested,
            Self::SessionCompleted(_) => super::HookEventKind::SessionCompleted,
            Self::SessionFailed(_) => super::HookEventKind::SessionFailed,
        }
    }

    /// Tool name a `tools` matcher compares against, when the event has one.
    pub fn tool_name(&self) -> Option<&str> {
        match self {
            Self::BeforeToolUse(payload) => Some(payload.tool.name.as_str()),
            Self::AfterToolUse(payload) => Some(payload.tool.name.as_str()),
            Self::SessionStarted(_)
            | Self::RunCompleted(_)
            | Self::RunFailed(_)
            | Self::InputRequested(_)
            | Self::SessionCompleted(_)
            | Self::SessionFailed(_) => None,
        }
    }

    /// Whether the operation this event reports succeeded.
    ///
    /// `None` for events that report no outcome.
    pub fn succeeded(&self) -> Option<bool> {
        match self {
            Self::AfterToolUse(payload) => {
                Some(matches!(payload.status, HookToolStatus::Succeeded))
            }
            Self::RunCompleted(_) | Self::SessionCompleted(_) => Some(true),
            Self::RunFailed(_) | Self::SessionFailed(_) => Some(false),
            Self::SessionStarted(_) | Self::BeforeToolUse(_) | Self::InputRequested(_) => None,
        }
    }
}

impl HookTool {
    pub(crate) fn new(
        name: impl Into<String>,
        call_id: Option<String>,
        bounds: HookPayloadBounds,
        truncation: &mut HookTruncation,
    ) -> Self {
        Self {
            name: bounded_string(name, "payload.tool.name", bounds, truncation),
            call_id: call_id
                .map(|call_id| bounded_string(call_id, "payload.tool.call_id", bounds, truncation)),
        }
    }

    pub(crate) fn source_name(source: &CapabilitySource) -> &str {
        match source {
            CapabilitySource::BuiltInTool { name }
            | CapabilitySource::HostProvidedTool { name } => name.as_str(),
            CapabilitySource::PromptConstruction => PROMPT_CONSTRUCTION_TOOL,
        }
    }

    pub(crate) fn from_source(
        source: &CapabilitySource,
        call_id: Option<String>,
        bounds: HookPayloadBounds,
        truncation: &mut HookTruncation,
    ) -> Self {
        Self::new(Self::source_name(source), call_id, bounds, truncation)
    }
}

impl From<&PathScope> for HookPathScope {
    fn from(scope: &PathScope) -> Self {
        match scope {
            PathScope::PrimaryWorkspace => Self::PrimaryWorkspace,
            PathScope::GrantedRoot { .. } => Self::GrantedRoot,
            PathScope::UnrestrictedFilesystem => Self::UnrestrictedFilesystem,
        }
    }
}

impl From<&ProcessEnvironment> for HookProcessEnvironment {
    fn from(environment: &ProcessEnvironment) -> Self {
        match environment {
            ProcessEnvironment::Empty => Self::Empty,
            ProcessEnvironment::InheritAll => Self::InheritAll,
            ProcessEnvironment::InheritListed { .. } => Self::InheritListed,
            ProcessEnvironment::InheritExcept { .. } => Self::InheritExcept,
            ProcessEnvironment::Explicit { .. } => Self::Explicit,
        }
    }
}

pub(crate) fn summarize_capability(
    request: &CapabilityRequest,
    bounds: HookPayloadBounds,
    truncation: &mut HookTruncation,
) -> HookCapability {
    match request.operation() {
        CapabilityOperation::ReadPath { path, scope } => HookCapability::ReadPath {
            path: bounded_path(path, "payload.capability.path", bounds, truncation),
            scope: scope.into(),
        },
        CapabilityOperation::WritePath { path, scope } => HookCapability::WritePath {
            path: bounded_path(path, "payload.capability.path", bounds, truncation),
            scope: scope.into(),
        },
        CapabilityOperation::DiscoverInstructions { path, scope } => {
            HookCapability::DiscoverInstructions {
                path: bounded_path(path, "payload.capability.path", bounds, truncation),
                scope: scope.into(),
            }
        }
        CapabilityOperation::ExecuteProcess(execution) => {
            summarize_process(execution, bounds, truncation)
        }
        CapabilityOperation::NetworkAccess(target) => summarize_network(target, bounds, truncation),
        CapabilityOperation::LoadSkill { name, path } => HookCapability::LoadSkill {
            name: bounded_string(name.clone(), "payload.capability.name", bounds, truncation),
            path: path
                .as_deref()
                .map(|path| bounded_path(path, "payload.capability.path", bounds, truncation)),
        },
        CapabilityOperation::UseTool(tool) => HookCapability::UseTool {
            name: bounded_string(
                tool.name.clone(),
                "payload.capability.name",
                bounds,
                truncation,
            ),
            access: tool.access.label().to_owned(),
            arguments: bounded_string(
                tool.arguments.to_string(),
                "payload.capability.arguments",
                bounds,
                truncation,
            ),
        },
        CapabilityOperation::ControlSession(target) => HookCapability::ControlSession {
            action: target.action.label().to_owned(),
            session: target.session.as_ref().map(|session| {
                bounded_string(
                    session.as_str().to_owned(),
                    "payload.capability.session",
                    bounds,
                    truncation,
                )
            }),
            workspace: bounded_path(
                &target.workspace,
                "payload.capability.workspace",
                bounds,
                truncation,
            ),
            // A hook program is sent no reason, so what is done in place of
            // sending goes here. A cancel says it all.
            text: target
                .text
                .as_deref()
                .or_else(|| match target.action {
                    SessionControlAction::Cancel | SessionControlAction::Done => None,
                    SessionControlAction::New
                    | SessionControlAction::Prompt
                    | SessionControlAction::Steer
                    | SessionControlAction::Answer => request.purpose(),
                })
                .map(|text| {
                    bounded_string(
                        text.to_owned(),
                        "payload.capability.text",
                        bounds,
                        truncation,
                    )
                }),
        },
    }
}

fn summarize_process(
    execution: &ProcessExecution,
    bounds: HookPayloadBounds,
    truncation: &mut HookTruncation,
) -> HookCapability {
    let invocation = execution.invocation();
    let mut arguments = Vec::new();
    let mut argument_bytes = 0usize;
    for argument in invocation.arguments() {
        let argument = bounded_string(
            argument.clone(),
            &format!("payload.capability.arguments[{}]", arguments.len()),
            bounds,
            truncation,
        );
        if argument_bytes.saturating_add(argument.len()) > bounds.max_envelope_bytes() {
            truncation.record("payload.capability.arguments");
            break;
        }
        argument_bytes += argument.len();
        arguments.push(argument);
    }
    let shell_command = match invocation {
        ProcessInvocation::Shell { command, .. } => Some(bounded_string(
            command.clone(),
            "payload.capability.shell_command",
            bounds,
            truncation,
        )),
        ProcessInvocation::Executable { .. } => None,
    };
    HookCapability::ExecuteProcess {
        working_directory: bounded_path(
            execution.working_directory(),
            "payload.capability.working_directory",
            bounds,
            truncation,
        ),
        executable: bounded_path(
            invocation.executable_path(),
            "payload.capability.executable",
            bounds,
            truncation,
        ),
        arguments,
        shell_command,
        requested_command: execution.requested_command().map(|command| {
            bounded_string(
                command.to_owned(),
                "payload.capability.requested_command",
                bounds,
                truncation,
            )
        }),
        environment: execution.environment().into(),
    }
}

fn summarize_network(
    target: &NetworkTarget,
    bounds: HookPayloadBounds,
    truncation: &mut HookTruncation,
) -> HookCapability {
    let Some(raw) = target.url() else {
        return HookCapability::NetworkAccess {
            url: None,
            host: None,
            query_present: false,
        };
    };
    let Ok(mut parsed) = url::Url::parse(raw) else {
        return HookCapability::NetworkAccess {
            url: None,
            host: None,
            query_present: false,
        };
    };
    let query_present = parsed.query().is_some();
    // Credentials and query strings routinely carry tokens; the host and path
    // are what a network hook needs.
    parsed.set_query(None);
    parsed.set_fragment(None);
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    HookCapability::NetworkAccess {
        host: parsed
            .host_str()
            .map(|host| bounded_string(host, "payload.capability.host", bounds, truncation)),
        url: Some(bounded_string(
            parsed.to_string(),
            "payload.capability.url",
            bounds,
            truncation,
        )),
        query_present,
    }
}

/// Stable snake_case classification for a run or session failure.
///
/// Hook matchers and dashboards key on this instead of parsing message text.
pub(crate) fn error_label(error: &crate::Error) -> &'static str {
    match error {
        crate::Error::InvalidConfiguration { .. } => "invalid_configuration",
        crate::Error::Authentication { .. } => "authentication",
        crate::Error::Provider(_) => "provider",
        crate::Error::Tool(_) => "tool",
        crate::Error::Persistence { .. } => "persistence",
        crate::Error::PolicyDenied { .. } => "policy_denied",
        crate::Error::RuntimeShutdown => "runtime_shutdown",
        crate::Error::SessionBusy => "session_busy",
        crate::Error::Cancelled => "cancelled",
        crate::Error::Interrupted { .. } => "interrupted",
        crate::Error::InvalidHostResponse { .. } => "invalid_host_response",
        crate::Error::HostInputRefused { .. } => "host_input_refused",
        crate::Error::RunFinished => "run_finished",
    }
}

/// Shortens a failure message so a long tool error cannot inflate an envelope.
pub(crate) fn bounded_failure(
    failure: BoundedFailure<'_>,
    bounds: HookPayloadBounds,
    truncation: &mut HookTruncation,
) -> HookFailure {
    HookFailure {
        kind: bounded_string(
            failure.kind,
            &format!("{}.kind", failure.field),
            bounds,
            truncation,
        ),
        message: bounded_string(
            failure.message,
            &format!("{}.message", failure.field),
            bounds,
            truncation,
        ),
    }
}

/// Workspace identity carried by every envelope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HookWorkspace {
    pub root: Option<PathBuf>,
}

impl HookWorkspace {
    pub(crate) fn from_root(
        root: Option<&Path>,
        bounds: HookPayloadBounds,
        truncation: &mut HookTruncation,
    ) -> Self {
        Self {
            root: root.map(|root| bounded_path(root, "workspace.root", bounds, truncation)),
        }
    }
}

#[cfg(test)]
#[path = "payload_tests.rs"]
mod tests;
