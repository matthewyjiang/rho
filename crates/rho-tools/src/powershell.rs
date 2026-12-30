use crate::cancellation::RunCancellation;
use crate::long_command::HandOver;
use crate::shell_process::{self, ProcessSupervisor, ShellArgs};
use crate::tool::*;
use rho_sdk::{ProcessEnvironment, ProcessExecution, ProcessInvocation, ProcessOutputLimits};
use std::time::Duration;
use tokio::process::Command;

/// The application PowerShell tool. It runs commands unchanged; agent hosts use
/// [`crate::shell_tool`], which adds authorization and the optional RTK rewrite
/// configured through [`crate::ShellToolOptions::rtk`].
#[derive(Clone, Copy, Debug, Default)]
pub struct PowerShell;

impl PowerShell {
    pub const fn new() -> Self {
        Self
    }
}

/// The spec, for commands that end in their call or go to the host after
/// `hand_over_after`.
pub(crate) fn spec(hand_over_after: Option<Duration>) -> ToolSpec {
    shell_process::shell_tool_spec(
        "powershell",
        "For new UTF-8 files use `write` or `Set-Content -Encoding UTF8` (adds a BOM). `>` and `>>` write UTF-16; use `Add-Content` to follow an existing BOM. Runs a PowerShell command with `powershell.exe -NoProfile -NonInteractive -Command`",
        "`New-TemporaryFile` or under `$env:TEMP`, never to a fixed path such as `C:\\Temp\\out.md`",
        hand_over_after,
    )
}

impl Tool for PowerShell {
    fn spec(&self) -> ToolSpec {
        spec(/*hand_over_after*/ None)
    }

    fn call<'a>(
        &'a self,
        args: serde_json::Value,
        ctx: ToolContext,
        id: String,
    ) -> AppToolFuture<'a> {
        Box::pin(async move { self.call_with_updates(args, ctx, id, &mut |_| {}).await })
    }

    fn call_with_updates<'a>(
        &'a self,
        args: serde_json::Value,
        ctx: ToolContext,
        id: String,
        on_update: &'a mut (dyn FnMut(Vec<String>) + Send),
    ) -> AppToolFuture<'a> {
        Box::pin(async move {
            self.call_with_updates_and_cancellation(
                args,
                ctx,
                id,
                RunCancellation::default(),
                on_update,
            )
            .await
        })
    }

    fn call_with_updates_and_cancellation<'a>(
        &'a self,
        args: serde_json::Value,
        ctx: ToolContext,
        id: String,
        cancellation: RunCancellation,
        on_update: &'a mut (dyn FnMut(Vec<String>) + Send),
    ) -> AppToolFuture<'a> {
        Box::pin(async move {
            let args = ShellArgs::parse(args)?;
            let timeout = args.timeout()?;
            let execution = ProcessExecution::new(
                &ctx.cwd,
                ProcessInvocation::shell_from_path(
                    "powershell.exe",
                    vec![
                        "-NoProfile".into(),
                        "-NonInteractive".into(),
                        "-Command".into(),
                    ],
                    wrapped_command(&args.command),
                ),
                ProcessEnvironment::InheritAll,
                ProcessOutputLimits::new(ctx.max_output_bytes, timeout),
            );
            Ok(
                execute_process(execution, cancellation, on_update, /*hand_over*/ None)
                    .await?
                    .into_result(id),
            )
        })
    }
}

pub(super) async fn execute_process(
    execution: ProcessExecution,
    cancellation: RunCancellation,
    on_update: &mut (dyn FnMut(Vec<String>) + Send),
    hand_over: Option<HandOver>,
) -> Result<crate::Rendered<shell_process::ShellOutcome>, ToolError> {
    shell_process::run::<ProcessTreeGuard>(
        execution,
        "PowerShell",
        cancellation,
        on_update,
        hand_over,
    )
    .await
}

struct ProcessTreeGuard(crate::process_supervision::WindowsJob);

impl ProcessSupervisor for ProcessTreeGuard {
    fn prepare(command: &mut Command) {
        crate::process_supervision::WindowsJob::prepare(command);
    }

    fn attach(child: &tokio::process::Child) -> Result<Self, ToolError> {
        crate::process_supervision::WindowsJob::attach(child)
            .map(Self)
            .map_err(|error| ToolError::Message(error.to_string()))
    }

    fn kill(&mut self) {
        self.0.kill();
    }

    fn let_go(self) -> crate::process_supervision::WindowsJob {
        self.0
    }
}

/// Wrap a PowerShell command with UTF-8 output and reliable exit-code handling.
pub fn wrapped_command(command: &str) -> String {
    format!(
        "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); \
         $OutputEncoding = [Console]::OutputEncoding; \
         & {{ {command} }}; \
         if ($null -ne $LASTEXITCODE) {{ exit $LASTEXITCODE }}; \
         if (-not $?) {{ exit 1 }}; \
         exit 0"
    )
}
