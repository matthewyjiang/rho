use std::{sync::Arc, time::Duration};

use rho_sdk::{
    tool::{
        OperationKind, PreparedToolInvocation, Tool, ToolContext, ToolError, ToolErrorKind,
        ToolInvocation, ToolMetadata, ToolOutput, ToolPreparationContext, ToolPrepareFuture,
        ToolProgress, ToolResource, ToolResourceAccess, ToolSecurity,
    },
    CapabilityKind, CapabilityRequest, CapabilitySource, ProcessExecution, ProcessOutputLimits,
    ToolCallId,
};
use rho_tools::tool::{Tool as LegacyTool, ToolContext as LegacyToolContext};

use super::{Process, ProcessArgs};

pub(crate) struct SdkProcess {
    process: Process,
    max_output_bytes: usize,
    environment: rho_tools::SharedProcessEnvironment,
    mutation_observer: Arc<dyn rho_tools::WorkspaceMutationObserver>,
    hooks: Option<Arc<dyn rho_tools::CommandHooks>>,
}

impl SdkProcess {
    #[cfg(test)]
    pub(crate) fn new(
        process: Process,
        max_output_bytes: usize,
        environment: rho_sdk::ProcessEnvironment,
    ) -> Self {
        Self::with_mutation_observer(
            process,
            max_output_bytes,
            environment.into(),
            Arc::new(()),
            /*hooks*/ None,
        )
    }

    pub(crate) fn with_mutation_observer(
        process: Process,
        max_output_bytes: usize,
        environment: rho_tools::SharedProcessEnvironment,
        mutation_observer: Arc<dyn rho_tools::WorkspaceMutationObserver>,
        hooks: Option<Arc<dyn rho_tools::CommandHooks>>,
    ) -> Self {
        Self {
            process,
            max_output_bytes,
            environment,
            mutation_observer,
            hooks,
        }
    }

    async fn execute(
        &self,
        call: &ToolCallId,
        args: ProcessArgs,
        context: &ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        match args {
            ProcessArgs::Start {
                command,
                title,
                timeout_seconds,
                kind,
                keep_warm,
            } => {
                let role = self.process.role_for(kind, keep_warm);
                self.execute_start(
                    call,
                    command,
                    title,
                    timeout_seconds.map(Duration::from_secs),
                    role,
                    context,
                )
                .await
            }
            args => {
                self.mutation_observer.mark_untracked_effect(
                    rho_tools::UntrackedWorkspaceEffect::MutatingTool,
                    "process",
                );
                execute_prepared(
                    &self.process,
                    args,
                    context.workspace_root(),
                    self.max_output_bytes,
                    context.cancellation(),
                    context.progress(),
                )
                .await
            }
        }
    }

    async fn execute_start(
        &self,
        call: &ToolCallId,
        command: String,
        title: Option<String>,
        timeout: Option<Duration>,
        role: super::ProcessRole,
        context: &ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let workspace = context.workspace().ok_or_else(|| {
            ToolError::new(
                ToolErrorKind::Execution,
                "process requires a configured workspace",
            )
        })?;
        let cwd = workspace
            .resolve_for_read(workspace.root())
            .map_err(|error| ToolError::new(ToolErrorKind::PolicyDenied, error.to_string()))?;
        let environment = self.environment.current();
        let restriction = if let Some(hooks) = &self.hooks {
            let mut input = rho_tools::CommandInput::new(
                command.clone(),
                cwd.path().to_owned(),
                environment.clone(),
                context.cancellation().clone(),
            );
            input.guard_only = true;
            hooks.before(input).await.restriction
        } else {
            None
        };
        let execution = ProcessExecution::new(
            cwd.path(),
            rho_tools::shell_invocation(command),
            environment,
            ProcessOutputLimits::new(self.max_output_bytes, timeout),
        )
        .with_restriction(restriction);
        context
            .authorize(CapabilityRequest::process(
                execution.clone(),
                CapabilitySource::built_in_tool("process"),
            ))
            .await
            .map_err(|error| {
                if error.kind() == rho_sdk::AuthorizationDenialKind::Cancelled {
                    ToolError::cancelled()
                } else {
                    ToolError::policy_denied(&error)
                }
            })?;
        workspace
            .revalidate(&cwd)
            .map_err(|error| ToolError::new(ToolErrorKind::PolicyDenied, error.to_string()))?;

        // Cancel only before spawn. Once start_execution begins, its result is
        // the source of truth so a registered process is never dropped on a
        // select race with cancellation.
        if context.cancellation().is_cancelled() {
            return Err(ToolError::cancelled());
        }
        self.mutation_observer
            .mark_untracked_effect(rho_tools::UntrackedWorkspaceEffect::MutatingTool, "process");
        let snapshot = self
            .process
            .start_execution(execution, title, role)
            .await
            .map_err(|error| ToolError::new(ToolErrorKind::Execution, error))?;
        self.process
            .record_starter(&snapshot.process_id, call.as_str());
        let mut updates = Vec::new();
        let mut collect_update = |lines| updates.push(lines);
        collect_update(super::display::snapshot_progress_lines(&snapshot));
        for lines in updates {
            if !context
                .progress()
                .send(ToolProgress::new(lines.join("\n")))
                .await
            {
                break;
            }
        }
        super::output::limit_process_data(
            super::output::render_start(snapshot, role),
            self.max_output_bytes,
        )?
        .limit_data(self.max_output_bytes)?
        .into_tool_output(process_metadata())
    }
}

impl Tool for SdkProcess {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        self.process.spec()
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([CapabilityKind::Process])
    }

    fn output_schema(&self) -> Option<serde_json::Value> {
        Some(rho_tools::output_schema::<super::output::ProcessOutput>())
    }

    /// Replay's view of what [`Self::prepare`] reports; arguments that do
    /// not parse report only the operation.
    fn start_metadata(&self, arguments: &serde_json::Value) -> ToolMetadata {
        ProcessArgs::parse(arguments.clone())
            .map_or_else(|_| process_metadata(), |args| start_metadata(&args))
    }

    fn prepare<'a>(
        &'a self,
        invocation: ToolInvocation,
        _context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        let call = invocation.id().clone();
        let args = parse_args(invocation.into_arguments());
        Box::pin(async move {
            let args = args?;
            let metadata = start_metadata(&args);
            match &args {
                ProcessArgs::Start { .. } => Ok(PreparedToolInvocation::exclusive(
                    metadata,
                    move |context| {
                        Box::pin(async move { self.execute(&call, args, &context).await })
                    },
                )),
                ProcessArgs::Poll { process_id, .. } => {
                    let access =
                        ToolResourceAccess::shared(ToolResource::managed_process(process_id));
                    Ok(PreparedToolInvocation::resource_aware(
                        [access],
                        [],
                        metadata,
                        move |context| {
                            Box::pin(async move {
                                execute_prepared(
                                    &self.process,
                                    args,
                                    context.workspace_root(),
                                    self.max_output_bytes,
                                    context.cancellation(),
                                    context.progress(),
                                )
                                .await
                            })
                        },
                    ))
                }
                ProcessArgs::Stop { process_id } => {
                    let access =
                        ToolResourceAccess::exclusive(ToolResource::managed_process(process_id));
                    Ok(PreparedToolInvocation::resource_aware(
                        [access],
                        [],
                        metadata,
                        move |context| {
                            Box::pin(async move {
                                execute_prepared(
                                    &self.process,
                                    args,
                                    context.workspace_root(),
                                    self.max_output_bytes,
                                    context.cancellation(),
                                    context.progress(),
                                )
                                .await
                            })
                        },
                    ))
                }
            }
        })
    }
}

fn parse_args(arguments: serde_json::Value) -> Result<ProcessArgs, ToolError> {
    ProcessArgs::parse(arguments)
        .map_err(|error| ToolError::new(ToolErrorKind::InvalidArguments, error.to_string()))
}

async fn execute_prepared(
    process: &Process,
    args: ProcessArgs,
    workspace_root: Option<&std::path::Path>,
    max_output_bytes: usize,
    cancellation: &rho_sdk::CancellationToken,
    progress: &rho_sdk::tool::ToolProgressSender,
) -> Result<ToolOutput, ToolError> {
    let cwd = workspace_root.ok_or_else(|| {
        ToolError::new(
            ToolErrorKind::Execution,
            "process requires a configured workspace",
        )
    })?;
    let mut updates = Vec::new();
    let mut collect_update = |lines| updates.push(lines);
    let execution = process.execute(
        args,
        LegacyToolContext {
            cwd: cwd.to_path_buf(),
            max_output_bytes,
        },
        &mut collect_update,
    );
    let run = tokio::select! {
        result = execution => result,
        () = cancellation.cancelled() => return Err(ToolError::cancelled()),
    }
    .map_err(map_legacy_error)?;
    for lines in updates {
        if !progress.send(ToolProgress::new(lines.join("\n"))).await {
            break;
        }
    }
    super::output::limit_process_data(run, max_output_bytes)?
        .limit_data(max_output_bytes)?
        .into_tool_output(process_metadata())
}

fn process_metadata() -> ToolMetadata {
    ToolMetadata::new().operation(OperationKind::Execute)
}

/// What a call reports as it starts, live and on replay: a start carries its
/// command line, as a shell call does, so hosts can show what runs.
fn start_metadata(args: &ProcessArgs) -> ToolMetadata {
    match args {
        ProcessArgs::Start { command, .. } => process_metadata().command_line(command),
        ProcessArgs::Poll { .. } | ProcessArgs::Stop { .. } => process_metadata(),
    }
}

fn map_legacy_error(error: rho_tools::tool::ToolError) -> ToolError {
    match error {
        rho_tools::tool::ToolError::InvalidArguments(error) => {
            ToolError::new(ToolErrorKind::InvalidArguments, error.to_string())
        }
        rho_tools::tool::ToolError::Cancelled => ToolError::cancelled(),
        error => ToolError::new(ToolErrorKind::Execution, error.to_string()),
    }
}

pub(super) fn tool(
    process: Process,
    max_output_bytes: usize,
    environment: rho_tools::SharedProcessEnvironment,
    mutation_observer: Arc<dyn rho_tools::WorkspaceMutationObserver>,
    hooks: Option<Arc<dyn rho_tools::CommandHooks>>,
) -> Arc<dyn rho_sdk::tool::Tool> {
    Arc::new(SdkProcess::with_mutation_observer(
        process,
        max_output_bytes,
        environment,
        mutation_observer,
        hooks,
    ))
}
