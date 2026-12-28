//! The shell of a session that answers in a channel of the bot: each command
//! runs in a sandbox (`rho_tools::sandbox`), so nobody is asked. There is none
//! while its owner doesn't let it run commands.

use std::sync::Arc;

use rho_sdk::{
    model::ToolSpec,
    tool::{
        OperationKind, Tool, ToolContext, ToolError, ToolErrorKind, ToolFuture, ToolInvocation,
        ToolMetadata, ToolSecurity,
    },
    CapabilityKind, CapabilityRequest, CapabilitySource, ProcessEnvironment, ProcessExecution,
    ProcessInvocation, ProcessOutputLimits,
};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Mutex;

use super::sdk_registry::StaticToolBundle;
use crate::app::bot::ChannelSession;

pub(crate) const TOOL_NAME: &str = if cfg!(windows) { "powershell" } else { "bash" };

/// Held by the one command that runs, whichever channel's it is. What a
/// command may use is measured for one, and many people can ask for some.
pub(crate) static RUNNING: Mutex<()> = Mutex::const_new(());

/// Whose the commands are, for the session's policy.
pub(crate) fn source() -> CapabilitySource {
    CapabilitySource::built_in_tool(TOOL_NAME)
}

pub(super) fn bundle(channel: ChannelSession, max_output_bytes: usize) -> StaticToolBundle {
    StaticToolBundle::new(vec![Arc::new(ChannelShell {
        channel,
        max_output_bytes,
    })])
}

struct ChannelShell {
    channel: ChannelSession,
    max_output_bytes: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    command: String,
}

impl Tool for ChannelShell {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: TOOL_NAME.into(),
            description: format!("Runs a {} command in a fresh sandbox and returns what it prints. The command starts in an empty folder of its own. There, each Git project among this machine's folders you can read is checked out anew by its folder's name, so `/home/me/code/app` is `./app`, at the commit it is on, with its whole history as last fetched. Its full path, which your read tools use, doesn't work here. If two have one name, the second is `./app-2`. Uncommitted changes, folders that are no Git project and linked machines' folders are not there: use your read tools for those. A project that can't be checked out is named. The command can write only in that folder, and all of it is gone when it ends, so do a job's steps in one command. It has the system's programs, no internet and nothing else of the home folder. A command can take 2 minutes, 4 GiB of memory, which its files can count in, and 512 processes, with threads counted on Linux. One runs at a time.", if cfg!(windows) { "PowerShell" } else { "bash" }),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "Command text to run."}
                },
                "required": ["command"],
                "additionalProperties": false
            }),
        }
    }

    /// The sandbox holds what a command can reach. This is for the policy, and
    /// for the owner's hooks, which can forbid a command here too.
    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([CapabilityKind::Process])
    }

    fn start_metadata(&self, arguments: &Value) -> ToolMetadata {
        let metadata = ToolMetadata::new().operation(OperationKind::Execute);
        match arguments.get("command").and_then(Value::as_str) {
            Some(command) => metadata.command_line(command),
            None => metadata,
        }
    }

    fn call<'a>(&'a self, invocation: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let Arguments { command } = serde_json::from_value(invocation.into_arguments())
                .map_err(|error| {
                    ToolError::new(ToolErrorKind::InvalidArguments, error.to_string())
                })?;
            // As the owner's hooks and policy see it.
            let (folder, shell, flag) = if cfg!(windows) {
                (
                    r"C:\",
                    r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
                    "-Command",
                )
            } else {
                ("/tmp", "/usr/bin/bash", "-c")
            };
            let execution = ProcessExecution::new(
                folder,
                ProcessInvocation::shell(shell, vec![flag.into()], &command),
                ProcessEnvironment::Empty,
                ProcessOutputLimits::new(self.max_output_bytes, /*timeout*/ None),
            );
            let request = CapabilityRequest::process(execution, source());
            rho_tools::sdk_security::authorize_request(&context, request).await?;
            let refused = |why: &str| ToolError::new(ToolErrorKind::Execution, why);
            // First, as a folder on a dead share holds this up, and must not
            // hold up others.
            let channel = self.channel.clone();
            let folders = tokio::task::spawn_blocking(move || channel.command_folders())
                .await
                .map_err(|error| refused(&error.to_string()))?;
            // Again, as hooks and the disk can take a while.
            if !self.channel.may_run_commands() {
                return Err(refused("The bot's owner doesn't let it run commands here."));
            }
            let _running = RUNNING.try_lock().map_err(|_| {
                refused("Limit reached: 1 command at a time on this machine, for all channels. Try again when the other one has ended.")
            })?;
            rho_tools::sandbox::run(
                &command,
                folders,
                self.max_output_bytes,
                context.cancellation(),
            )
            .await
        })
    }
}
