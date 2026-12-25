//! What a session that answers in a channel of the bot reads with: rho's own
//! `read_file`, `grep` and `glob`, held to the folders its channel may read.
//! One of those on a linked machine is named `machine:path`, and read there.
//! The two that write do so only here, in the bot's memory.

use std::sync::Arc;

use rho_protocol::BotReadTool;
use rho_sdk::{
    model::ToolSpec,
    tool::{
        PreparedToolInvocation, Tool, ToolError, ToolErrorKind, ToolInvocation, ToolMetadata,
        ToolOutput, ToolPreparationContext, ToolPrepareFuture, ToolSecurity,
    },
};
use rho_tools::{coding_tool, CodingToolKind, CodingToolOptions, EditFormat, SeenFiles};
use serde_json::Value;

use super::sdk_registry::StaticToolBundle;
use crate::app::bot::ChannelSession;

pub(super) fn bundle(
    channel: &ChannelSession,
    max_output_bytes: usize,
    seen_files: SeenFiles,
) -> StaticToolBundle {
    let options = CodingToolOptions::new()
        .max_output_bytes(max_output_bytes)
        .seen_files(seen_files)
        // The one that keeps to a limit.
        .edit_tool(EditFormat::StrReplace)
        .file_limit(Arc::new(channel.clone()));
    let reads = [
        (CodingToolKind::ReadFile, BotReadTool::ReadFile),
        (CodingToolKind::Grep, BotReadTool::Grep),
        (CodingToolKind::Glob, BotReadTool::Glob),
    ];
    let reads = reads.map(|(kind, tool)| {
        Arc::new(ChannelRead {
            here: coding_tool(kind, options.clone()),
            tool,
            channel: channel.clone(),
            max_output_bytes,
        }) as Arc<dyn Tool>
    });
    let writes = [CodingToolKind::WriteFile, CodingToolKind::Edit]
        .map(|kind| coding_tool(kind, options.clone()));
    StaticToolBundle::new(reads.into_iter().chain(writes).collect())
}

struct ChannelRead {
    /// The same tool on this machine.
    here: Arc<dyn Tool>,
    tool: BotReadTool,
    channel: ChannelSession,
    max_output_bytes: usize,
}

impl Tool for ChannelRead {
    fn spec(&self) -> ToolSpec {
        self.here.spec()
    }

    fn security(&self) -> ToolSecurity {
        self.here.security()
    }

    fn output_schema(&self) -> Option<Value> {
        self.here.output_schema()
    }

    fn start_metadata(&self, arguments: &Value) -> ToolMetadata {
        self.here.start_metadata(arguments)
    }

    fn prepare<'a>(
        &'a self,
        invocation: ToolInvocation,
        context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        let Some(read) = self.channel.named_there(self.tool, invocation.arguments()) else {
            return self.here.prepare(invocation, context);
        };
        let metadata = self.start_metadata(invocation.arguments());
        Box::pin(async move {
            // It touches nothing of this machine's, and that one asks its
            // link what it may read.
            Ok(PreparedToolInvocation::resource_aware(
                [],
                [],
                metadata.clone(),
                move |_context| {
                    Box::pin(async move {
                        let read = self.channel.read_there(read, self.max_output_bytes).await;
                        let text =
                            read.map_err(|why| ToolError::new(ToolErrorKind::Execution, why))?;
                        Ok(ToolOutput::text(text).metadata(metadata))
                    })
                },
            ))
        })
    }
}
