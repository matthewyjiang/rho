use std::{sync::Arc, time::Duration};

use rho_sdk::{
    tool::{
        OperationKind, PreparedToolInvocation, Tool, ToolContext, ToolError, ToolErrorKind,
        ToolInvocation, ToolMetadata, ToolOutput, ToolPreparationContext, ToolPrepareFuture,
        ToolProgress, ToolSecurity,
    },
    CapabilityKind, CapabilityRequest, CapabilitySource, ProcessEnvironment, ProcessExecution,
    ProcessInvocation, ProcessOutputLimits, ResolvedWorkspacePath,
};
use serde_json::Value;

use crate::{
    cancellation::RunCancellation,
    long_command::{HandOver, HandOverRule},
    shell_command_hooks,
    shell_process::{ShellArgs, TIMED_OUT},
    tool::ToolError as AppToolError,
    CommandHooks, CommandInput, CommandResult, DEFAULT_MAX_OUTPUT_BYTES,
};

use super::{
    rtk::{
        note::{self, Rewrite},
        CommandRun, DiscoverRecord, Prepared, Rtk,
    },
    sdk_support::{map_app_error, map_invalid_app_error},
};

/// Options for the host-facing shell tool adapter.
#[derive(Clone)]
pub struct ShellToolOptions {
    max_output_bytes: usize,
    environment: crate::SharedProcessEnvironment,
    mutation_observer: Option<Arc<dyn crate::WorkspaceMutationObserver>>,
    host_terminals: Option<Arc<dyn crate::HostTerminals>>,
    command_hooks: Option<Arc<dyn CommandHooks>>,
    rtk: Option<Rtk>,
    hand_over: Option<HandOverRule>,
}

impl Default for ShellToolOptions {
    fn default() -> Self {
        Self {
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            environment: ProcessEnvironment::InheritAll.into(),
            mutation_observer: None,
            host_terminals: None,
            command_hooks: None,
            rtk: None,
            hand_over: None,
        }
    }
}

impl ShellToolOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn max_output_bytes(mut self, max_output_bytes: usize) -> Self {
        self.max_output_bytes = max_output_bytes.max(1);
        self
    }

    /// The environment commands start with: a fixed [`ProcessEnvironment`],
    /// or a [`crate::SharedProcessEnvironment`] the host replaces between
    /// turns.
    pub fn environment(mut self, environment: impl Into<crate::SharedProcessEnvironment>) -> Self {
        self.environment = environment.into();
        self
    }

    pub fn mutation_observer(
        mut self,
        observer: Arc<dyn crate::WorkspaceMutationObserver>,
    ) -> Self {
        self.mutation_observer = Some(observer);
        self
    }

    /// Terminals the host runs `bash` commands in, in place of local child
    /// processes; see [`crate::HostTerminals`].
    pub fn host_terminals(mut self, terminals: Arc<dyn crate::HostTerminals>) -> Self {
        self.host_terminals = Some(terminals);
        self
    }

    /// Hands a command that still runs `after` its start to `host`, and
    /// returns its output so far and the id `host` gave it. Without this, a
    /// call blocks until its command ends. A command's own timeout still
    /// holds, on either side. Commands in [`Self::host_terminals`] stay there.
    pub fn long_commands(mut self, after: Duration, host: Arc<dyn crate::LongCommands>) -> Self {
        self.hand_over = Some(HandOverRule { after, host });
        self
    }

    /// Prepare each command before authorization and annotate its result.
    /// When supplied, these hooks replace the built-in RTK integration.
    pub fn command_hooks(mut self, hooks: Arc<dyn CommandHooks>) -> Self {
        self.command_hooks = Some(hooks);
        self
    }

    /// Rewrite commands through [RTK](https://github.com/rtk-ai/rtk) when an
    /// `rtk` 0.23+ binary is on `PATH`. Off by default, and off for a
    /// command whose environment has `RTK_DISABLED=1` or that starts with it.
    ///
    /// The rewrite happens before authorization, so approval and hooks see the
    /// command that runs (`rtk git status`), while start metadata keeps the
    /// command the model wrote. Nothing is rewritten or recorded while `rtk`
    /// is unavailable. A result RTK may have shortened starts with a line that
    /// says so and how to get all of it. Each run is also recorded under the
    /// Claude Code projects directory (`$CLAUDE_CONFIG_DIR` or `~/.claude`)
    /// for `rtk discover`.
    pub fn rtk(mut self, enabled: bool) -> Self {
        self.rtk = enabled.then(Rtk::system);
        self
    }

    #[cfg(all(test, unix))]
    fn rtk_with(mut self, rtk: Rtk) -> Self {
        self.rtk = Some(rtk);
        self
    }
}

#[derive(Clone, Copy)]
enum ShellKind {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Bash,
    #[cfg(windows)]
    PowerShell,
}

struct SdkShellTool {
    kind: ShellKind,
    max_output_bytes: usize,
    environment: crate::SharedProcessEnvironment,
    mutation_observer: Option<Arc<dyn crate::WorkspaceMutationObserver>>,
    host_terminals: Option<Arc<dyn crate::HostTerminals>>,
    command_hooks: Option<Arc<dyn CommandHooks>>,
    rtk: Option<Rtk>,
    hand_over: Option<HandOverRule>,
}

impl SdkShellTool {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn bash(options: ShellToolOptions) -> Self {
        Self {
            kind: ShellKind::Bash,
            max_output_bytes: options.max_output_bytes,
            environment: options.environment,
            mutation_observer: options.mutation_observer,
            hand_over: options
                .hand_over
                .filter(|_| options.host_terminals.is_none()),
            host_terminals: options.host_terminals,
            command_hooks: options.command_hooks,
            rtk: options.rtk,
        }
    }

    #[cfg(windows)]
    fn powershell(options: ShellToolOptions) -> Self {
        Self {
            kind: ShellKind::PowerShell,
            max_output_bytes: options.max_output_bytes,
            environment: options.environment,
            mutation_observer: options.mutation_observer,
            // Host terminals run `bash` scripts; PowerShell stays local.
            host_terminals: None,
            command_hooks: options.command_hooks,
            rtk: options.rtk,
            hand_over: options.hand_over,
        }
    }
}

struct ShellPlan {
    /// The command as the model wrote it.
    requested: String,
    title: Option<String>,
    execution: ProcessExecution,
    resolved_cwd: ResolvedWorkspacePath,
    after: Option<Arc<shell_command_hooks::Completion>>,
    /// Set when RTK changed the command, whose result may then need a note.
    rewrite: Option<Rewrite>,
    /// Written for `rtk discover` once the call returns.
    discover_record: Option<DiscoverRecord>,
}

impl ShellPlan {
    /// Prepare once: the execution approved here is the one that runs.
    async fn parse(
        tool: &SdkShellTool,
        arguments: Value,
        context: &ToolPreparationContext,
    ) -> Result<Self, ToolError> {
        let arguments = ShellArgs::parse(arguments).map_err(map_invalid_app_error)?;
        let timeout = arguments.timeout().map_err(map_invalid_app_error)?;
        let workspace = context.workspace().ok_or_else(|| {
            ToolError::new(
                ToolErrorKind::Execution,
                "workspace is required for shell tools",
            )
        })?;
        let resolved_cwd = workspace
            .resolve_for_read(workspace.root())
            .map_err(|error| ToolError::new(ToolErrorKind::PolicyDenied, error.to_string()))?;
        let requested = arguments.command;
        let environment = tool.environment.current();
        let (command, after, rewrite, record) = if let Some(hooks) = &tool.command_hooks {
            let plan = hooks
                .before(CommandInput {
                    text: requested.clone(),
                    cwd: resolved_cwd.path().to_owned(),
                    environment: environment.clone(),
                    cancellation: context.cancellation().clone(),
                })
                .await;
            (
                plan.text,
                Some(Arc::new(shell_command_hooks::Completion::new(plan.after))),
                None,
                None,
            )
        } else {
            let Prepared {
                command,
                rewrite,
                record,
            } = match &tool.rtk {
                Some(rtk) => {
                    rtk.prepare(requested.clone(), resolved_cwd.path(), &environment)
                        .await
                }
                None => Prepared::unchanged(requested.clone()),
            };
            (command, None, rewrite, record)
        };
        let changed = command != requested;
        let max_output_bytes = tool.max_output_bytes;
        // The note goes on top of a result that is already cut to size.
        let max_output_bytes = match rewrite {
            Some(_) => max_output_bytes.saturating_sub(note::MAX_BYTES).max(1),
            None => max_output_bytes,
        };
        let execution = ProcessExecution::new(
            resolved_cwd.path(),
            tool.kind.invocation(command),
            environment,
            ProcessOutputLimits::new(max_output_bytes, timeout),
        );
        // Hooks see what the model asked for next to what runs.
        let execution = if changed {
            execution.with_requested_command(requested.clone())
        } else {
            execution
        };
        Ok(Self {
            title: arguments.title,
            requested,
            execution,
            resolved_cwd,
            after,
            rewrite,
            discover_record: record,
        })
    }

    /// The process facts approved before this plan executes.
    fn capability(&self, kind: ShellKind) -> CapabilityRequest {
        CapabilityRequest::process(
            self.execution.clone(),
            CapabilitySource::built_in_tool(kind.name()),
        )
    }

    /// Runs the plan in a host terminal when `host_terminals` can take it,
    /// else as a local child process, which `hand_over` may give away.
    async fn execute(
        self,
        kind: ShellKind,
        host_terminals: Option<&dyn crate::HostTerminals>,
        hand_over: Option<HandOverRule>,
        context: &ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let Self {
            title,
            requested,
            execution,
            resolved_cwd,
            after,
            rewrite,
            discover_record,
        } = self;
        let workspace = context.workspace().ok_or_else(|| {
            ToolError::new(
                ToolErrorKind::Execution,
                "workspace is required for shell tools",
            )
        })?;
        workspace
            .revalidate(&resolved_cwd)
            .map_err(|error| ToolError::new(ToolErrorKind::PolicyDenied, error.to_string()))?;
        let max_output_bytes = execution.output_limits().max_output_bytes();
        let metadata = ToolMetadata::new().operation(OperationKind::Execute);
        // Only `bash` runs in host terminals; there it must, see `host_command`.
        let hosted = match (kind, host_terminals) {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            (ShellKind::Bash, Some(terminals)) => Some((
                terminals,
                crate::host_terminals::host_command(&execution).map_err(map_app_error)?,
            )),
            _ => None,
        };
        let run = match hosted {
            Some((terminals, command)) => crate::host_terminals::run(
                terminals,
                command,
                execution.output_limits().timeout(),
                context.cancellation(),
                context.progress(),
            )
            .await
            .map(|(run, terminal)| (run, metadata.host_terminal(terminal)))
            .map_err(map_app_error),
            None => {
                let hand_over = hand_over.map(|rule| HandOver {
                    rule,
                    command: requested,
                    title,
                    after: after.clone(),
                    // Its end isn't known yet, nor is all of its output.
                    note: rewrite
                        .as_ref()
                        .and_then(|rewrite| rewrite.note(/*finished*/ None)),
                });
                execute_with_progress(kind, execution, hand_over, context)
                    .await
                    .map(|run| (run, metadata))
            }
        };
        let (run, mut metadata) = match run {
            Ok(run) => run,
            Err(error) => {
                return Err(timeout_noted(
                    error,
                    rewrite.as_ref(),
                    after.as_deref(),
                    max_output_bytes,
                )
                .await)
            }
        };
        if let Some(record) = discover_record {
            let run = CommandRun {
                output_len: run.text().len(),
                failed: run.is_failure(),
            };
            record.write(resolved_cwd.path(), run).await;
        }
        // Taken before `limit_data`, which may drop the structured view.
        let process = run.data().and_then(|outcome| outcome.process.clone());
        // Handover already ran the callback so the host could take the same notes.
        let notes = match (&after, &process) {
            (Some(after), Some(_)) => {
                shell_command_hooks::notes(
                    after.as_ref(),
                    CommandResult {
                        output_bytes: run.text().len(),
                        failed: run.is_failure(),
                        finished: true,
                    },
                    max_output_bytes,
                )
                .await
            }
            _ => None,
        };
        if let Some(after) = after {
            for notice in after.callback.notices() {
                metadata = metadata.presentation_notice(notice);
            }
        }
        let note = rewrite.and_then(|rewrite| rewrite.note(process.as_ref()));
        let mut output = run
            .limit_data(max_output_bytes)?
            .map_text(|text| {
                shell_command_hooks::on_top(notes, note::on_top(note, text), max_output_bytes)
            })
            .into_tool_output(metadata)?;
        if let Some(process) = process {
            output = output.with_process_result(process);
        }
        Ok(output)
    }
}

impl ShellKind {
    const fn name(self) -> &'static str {
        match self {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Self::Bash => "bash",
            #[cfg(windows)]
            Self::PowerShell => "powershell",
        }
    }

    fn invocation(self, command: String) -> ProcessInvocation {
        match self {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Self::Bash => ProcessInvocation::shell_from_path("bash", vec!["-lc".into()], command),
            #[cfg(windows)]
            Self::PowerShell => ProcessInvocation::shell_from_path(
                "powershell.exe",
                vec![
                    "-NoProfile".into(),
                    "-NonInteractive".into(),
                    "-Command".into(),
                ],
                super::powershell::wrapped_command(&command),
            ),
        }
    }

    async fn execute(
        self,
        execution: ProcessExecution,
        cancellation: RunCancellation,
        on_update: &mut (dyn FnMut(Vec<String>) + Send),
        hand_over: Option<HandOver>,
    ) -> Result<crate::Rendered<crate::shell_process::ShellOutcome>, AppToolError> {
        match self {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Self::Bash => {
                super::bash::execute_process(execution, cancellation, on_update, hand_over).await
            }
            #[cfg(windows)]
            Self::PowerShell => {
                super::powershell::execute_process(execution, cancellation, on_update, hand_over)
                    .await
            }
        }
    }
}

impl Tool for SdkShellTool {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        let hand_over_after = self.hand_over.as_ref().map(|hand_over| hand_over.after);
        match self.kind {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            ShellKind::Bash => super::bash::spec(hand_over_after),
            #[cfg(windows)]
            ShellKind::PowerShell => super::powershell::spec(hand_over_after),
        }
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([CapabilityKind::Process])
    }

    fn output_schema(&self) -> Option<Value> {
        Some(crate::output_schema::<crate::shell_process::ShellOutcome>())
    }

    /// Carries the command line, so hosts can show what runs.
    fn start_metadata(&self, arguments: &Value) -> ToolMetadata {
        let metadata = ToolMetadata::new().operation(OperationKind::Execute);
        match arguments.get("command").and_then(Value::as_str) {
            Some(command) => metadata.command_line(command),
            None => metadata,
        }
    }

    /// Declares the process facts up front, so the runtime authorizes them
    /// before the call waits for its exclusive execution slot. Concurrent
    /// shell calls are then approved together instead of each approval
    /// waiting for the previous command to finish.
    fn prepare<'a>(
        &'a self,
        invocation: ToolInvocation,
        context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        Box::pin(async move {
            if context.cancellation().is_cancelled() {
                return Err(ToolError::cancelled());
            }
            let mut metadata = self.start_metadata(invocation.arguments());
            let plan = ShellPlan::parse(self, invocation.into_arguments(), &context).await?;
            if let Some(after) = &plan.after {
                for notice in after.callback.notices() {
                    metadata = metadata.presentation_notice(notice);
                }
            }
            Ok(PreparedToolInvocation::exclusive_with_capabilities(
                [plan.capability(self.kind)],
                metadata,
                move |context| {
                    Box::pin(async move {
                        if let Some(observer) = self.mutation_observer.as_ref() {
                            observer.mark_untracked_effect(
                                crate::UntrackedWorkspaceEffect::ShellCommand,
                                self.kind.name(),
                            );
                        }
                        plan.execute(
                            self.kind,
                            self.host_terminals.as_deref(),
                            self.hand_over.clone(),
                            &context,
                        )
                        .await
                    })
                },
            ))
        })
    }
}

/// A timeout with the note its partial output needs. Other errors hold none.
// NEXT_MAJOR(rho-tools): add a TimedOut variant to tool::ToolError and match it here instead of the text.
async fn timeout_noted(
    error: ToolError,
    rewrite: Option<&Rewrite>,
    after: Option<&shell_command_hooks::Completion>,
    max_output_bytes: usize,
) -> ToolError {
    if !error.message().starts_with(TIMED_OUT) {
        return error;
    }
    if let Some(after) = after {
        let notes = shell_command_hooks::notes(
            after,
            CommandResult {
                output_bytes: error.message().len(),
                failed: true,
                finished: false,
            },
            max_output_bytes,
        )
        .await;
        let mut message =
            shell_command_hooks::on_top(notes, error.message().to_owned(), max_output_bytes);
        // An error has no result metadata. Keep any new diagnostic with it.
        for notice in after.callback.notices() {
            if message.len() + notice.len() + 1 <= max_output_bytes {
                message.push('\n');
                message.push_str(&notice);
            }
        }
        return ToolError::new(error.kind(), message);
    }
    let note = rewrite.and_then(|rewrite| rewrite.note(/*finished*/ None));
    let message = note::on_top(note, error.message().to_owned());
    ToolError::new(error.kind(), message)
}

async fn execute_with_progress(
    kind: ShellKind,
    execution: ProcessExecution,
    hand_over: Option<HandOver>,
    context: &ToolContext,
) -> Result<crate::Rendered<crate::shell_process::ShellOutcome>, ToolError> {
    let (update_sender, mut updates) = tokio::sync::mpsc::unbounded_channel::<Vec<String>>();
    let mut on_update = move |lines: Vec<String>| {
        let _ = update_sender.send(lines);
    };
    let call = kind.execute(
        execution,
        context.cancellation().clone(),
        &mut on_update,
        hand_over,
    );
    tokio::pin!(call);
    let mut updates_open = true;
    let result = loop {
        tokio::select! {
            result = &mut call => break result,
            update = updates.recv(), if updates_open => {
                match update {
                    Some(lines) => {
                        let _ = context
                            .progress()
                            .send(ToolProgress::new(lines.join("\n")))
                            .await;
                    }
                    None => updates_open = false,
                }
            }
        }
    };
    while let Ok(lines) = updates.try_recv() {
        let _ = context
            .progress()
            .send(ToolProgress::new(lines.join("\n")))
            .await;
    }
    result.map_err(map_app_error)
}

#[cfg(test)]
#[path = "sdk_shell_tests.rs"]
mod tests;

/// Builds the platform default shell invocation for a command string.
///
/// Linux/macOS use `bash -lc`. Windows uses PowerShell with the shared
/// [`crate::powershell::wrapped_command`] wrapper.
pub fn shell_invocation(command: impl Into<String>) -> ProcessInvocation {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        ShellKind::Bash.invocation(command.into())
    }
    #[cfg(windows)]
    {
        ShellKind::PowerShell.invocation(command.into())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = command;
        compile_error!("shell_invocation requires linux, macos, or windows");
    }
}

/// Returns the workspace shell tool (`bash` on Linux/macOS, PowerShell on
/// Windows) as an SDK tool trait object.
///
/// The tool does not grant capabilities by itself. Hosts must attach a
/// workspace and a non-default policy on the runtime before commands run.
/// Default environment inheritance is [`ProcessEnvironment::InheritAll`];
/// security-sensitive hosts should pass a stricter policy through
/// [`ShellToolOptions::environment`].
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn shell_tool(options: ShellToolOptions) -> std::sync::Arc<dyn Tool> {
    std::sync::Arc::new(SdkShellTool::bash(options))
}

/// Returns the workspace shell tool (`bash` on Linux/macOS, PowerShell on
/// Windows) as an SDK tool trait object.
///
/// The tool does not grant capabilities by itself. Hosts must attach a
/// workspace and a non-default policy on the runtime before commands run.
/// Default environment inheritance is [`ProcessEnvironment::InheritAll`];
/// security-sensitive hosts should pass a stricter policy through
/// [`ShellToolOptions::environment`].
#[cfg(windows)]
pub fn shell_tool(options: ShellToolOptions) -> std::sync::Arc<dyn Tool> {
    std::sync::Arc::new(SdkShellTool::powershell(options))
}
