//! What a session that answers in a channel of the bot reads with: rho's own
//! `read_file`, `grep` and `glob`, held to the folders its channel may read.
//! One of those on a linked machine is named `machine:path`, and read there.
//! The two that write do so only here, in the bot's memory.

use std::{path::Path, sync::Arc};

use rho_protocol::BotReadTool;
use rho_sdk::{
    model::ToolSpec,
    tool::{
        PreparedToolInvocation, Tool, ToolError, ToolErrorKind, ToolInvocation, ToolMetadata,
        ToolOutput, ToolPreparationContext, ToolPrepareFuture, ToolSecurity, ToolVisibility,
    },
};
use rho_tools::{coding_tool, CodingToolKind, CodingToolOptions, EditFormat, SeenFiles};
use serde_json::Value;

use super::{code_mode::CodeModeSurface, sdk_registry::StaticToolBundle};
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
    let tools = [
        (CodingToolKind::ReadFile, Some(BotReadTool::ReadFile)),
        (CodingToolKind::Grep, Some(BotReadTool::Grep)),
        (CodingToolKind::Glob, Some(BotReadTool::Glob)),
        (CodingToolKind::WriteFile, None),
        (CodingToolKind::Edit, None),
    ];
    let tools = tools.map(|(kind, there)| {
        Arc::new(ChannelFiles {
            here: coding_tool(kind, options.clone()),
            there,
            channel: channel.clone(),
            max_output_bytes,
        }) as Arc<dyn Tool>
    });
    StaticToolBundle::new(tools.into())
}

/// Offers a channel's model the web tools only while its turn may use the web.
/// A provider's own search is asked for by offering `web_search`, so this
/// decides that too.
pub(super) struct ChannelTools {
    pub(super) tools: Arc<CodeModeSurface>,
    pub(super) channel: ChannelSession,
}

impl ToolVisibility for ChannelTools {
    fn is_advertised(&self, name: &str) -> bool {
        (!super::web::TOOLS.contains(&name) || self.channel.may_browse())
            && self.tools.is_advertised(name)
    }
}

struct ChannelFiles {
    /// The same tool on this machine.
    here: Arc<dyn Tool>,
    /// What it is on a linked one, where only the tools that read work.
    there: Option<BotReadTool>,
    channel: ChannelSession,
    max_output_bytes: usize,
}

impl Tool for ChannelFiles {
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
        let named_there = |tool| self.channel.named_there(tool, invocation.arguments());
        let Some(read) = self.there.and_then(named_there) else {
            let root = context.workspace_root().map(Path::to_path_buf);
            let channel = self.channel.clone();
            return Box::pin(async move {
                // It resolves the folders, which one on a dead share holds up.
                let workspace = move || channel.workspace(&root?);
                let workspace = tokio::task::spawn_blocking(workspace).await;
                let workspace = workspace.ok().flatten();
                let context =
                    ToolPreparationContext::new(workspace, context.cancellation().clone());
                self.here.prepare(invocation, context).await
            });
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
