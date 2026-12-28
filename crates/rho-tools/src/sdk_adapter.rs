//! Compatibility adapter that exposes application coding tools through the
//! public [`rho_sdk::tool::Tool`] contract.
//!
//! Shared filesystem implementations live with the application tools. This
//! module only supplies SDK-facing wrappers that require an explicit workspace
//! and authorize every read or write through
//! [`WorkspacePolicy`](rho_sdk::WorkspacePolicy) and
//! [`ApprovalHandler`](rho_sdk::ApprovalHandler). Default SDK construction still
//! grants no capabilities.
//!
//! Resource-aware adapters implement [`Tool::prepare`] only and rely on the
//! default [`Tool::call`] body from `rho-sdk`. That default must stay available
//! in the crates.io `rho-sdk` version pinned by this crate; bump both together
//! when the prepare-only contract changes.
//!
//! The interactive and automation runtimes register these adapters on the public
//! SDK runtime. They do not participate in tool presentation, which is derived
//! from SDK events and metadata by the application presenter.

use std::sync::Arc;

use base64::Engine as _;
use serde::Deserialize;
use serde_json::Value;

use rho_sdk::{
    model::ImageContent,
    tool::{
        AuthorizedToolContext, OperationKind, PreparedToolInvocation, Tool, ToolAsset, ToolFuture,
        ToolInvocation, ToolMetadata, ToolPreparationContext, ToolPrepareFuture, ToolProgress,
        ToolResource, ToolResourceAccess, ToolSecurity,
    },
    CapabilityKind, ResolvedWorkspacePath, Workspace, WorkspacePathState,
};

use crate::{
    sdk_support::{
        check_preparation_cancelled, map_app_error, map_path_error, parse_args, path_request,
        preparation_workspace, PathCapability,
    },
    tool::{compact_display_path, Tool as AppTool},
};

use super::{
    file_limit,
    list_dir::{list_directory, ListDir},
    read_file::{read_file_content, read_file_display_content, ReadFile},
    write_file::{write_file_content, WriteFile},
};

#[path = "sdk_adapter/edit.rs"]
mod edit;
pub(crate) fn build_edit_sdk_tool(
    format: crate::EditFormat,
    max_output_bytes: usize,
    mutation_observer: Option<Arc<dyn crate::WorkspaceMutationObserver>>,
    host_files: Option<Arc<dyn crate::HostTextFiles>>,
    seen_files: crate::SeenFiles,
    limit: Option<Arc<dyn crate::FileLimit>>,
) -> Arc<dyn Tool> {
    edit::build_sdk_tool(
        format,
        max_output_bytes,
        mutation_observer,
        host_files,
        seen_files,
        limit,
    )
}

#[path = "sdk_adapter/mutation.rs"]
mod mutation;
use mutation::{mutation_output, run_observed_mutation};

#[path = "sdk_adapter/registry.rs"]
mod registry;
pub use registry::{coding_tool, coding_tools, CodingToolKind, CodingToolOptions};

// Tool selection and registry mechanics live in `registry`; adapters below
// only translate individual filesystem operations to the SDK contract.

pub(super) struct ListDirTool {
    pub(super) max_output_bytes: usize,
}

pub(super) struct ReadFileTool {
    pub(super) max_output_bytes: usize,
    pub(super) host_files: Option<Arc<dyn crate::HostTextFiles>>,
    pub(super) seen_files: crate::SeenFiles,
    pub(super) limit: Option<Arc<dyn crate::FileLimit>>,
}

pub(super) struct WriteFileTool {
    pub(super) max_output_bytes: usize,
    pub(super) mutation_observer: Option<Arc<dyn crate::WorkspaceMutationObserver>>,
    pub(super) host_files: Option<Arc<dyn crate::HostTextFiles>>,
    pub(super) seen_files: crate::SeenFiles,
    pub(super) limit: Option<Arc<dyn crate::FileLimit>>,
}

#[derive(Deserialize)]
struct PathArgs {
    path: String,
}

#[derive(Deserialize)]
struct ReadArgs {
    path: String,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct WriteArgs {
    path: String,
    content: String,
}

impl Tool for ListDirTool {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        ListDir.spec()
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([CapabilityKind::Read])
    }

    fn output_schema(&self) -> Option<Value> {
        Some(crate::output_schema::<crate::list_dir::Listing>())
    }

    fn start_metadata(&self, arguments: &Value) -> ToolMetadata {
        path_start_metadata(arguments, OperationKind::Read)
    }

    fn prepare<'a>(
        &'a self,
        invocation: ToolInvocation,
        context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        Box::pin(async move {
            check_preparation_cancelled(&context)?;
            let args: PathArgs = parse_args(invocation.into_arguments())?;
            let workspace = preparation_workspace(&context)?.clone();
            let resolved = workspace
                .resolve_for_read(&args.path)
                .map_err(map_path_error)?;
            let capability = path_request(&resolved, PathCapability::Read, "list_dir");
            let accesses = [
                ToolResourceAccess::shared(ToolResource::directory_tree(resolved.path())),
                ToolResourceAccess::shared(ToolResource::directory_membership(resolved.path())),
            ];
            let metadata =
                path_start_metadata(&serde_json::json!({"path": args.path}), OperationKind::Read);
            Ok(PreparedToolInvocation::resource_aware(
                accesses,
                [capability],
                metadata,
                move |_context| {
                    Box::pin(async move {
                        workspace.revalidate(&resolved).map_err(map_path_error)?;
                        let content = list_directory(resolved.path())
                            .await
                            .map_err(map_app_error)?;
                        let display = compact_display_path(workspace.root(), &args.path);
                        crate::list_dir::render_listing(content, self.max_output_bytes)
                            .limit_data(self.max_output_bytes)?
                            .into_tool_output(
                                ToolMetadata::new()
                                    .operation(OperationKind::Read)
                                    .affected_path(display),
                            )
                    })
                },
            ))
        })
    }
}

impl Tool for ReadFileTool {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        ReadFile.spec()
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([CapabilityKind::Read])
    }

    fn output_schema(&self) -> Option<Value> {
        Some(crate::output_schema::<crate::text_view::TextWindow>())
    }

    fn start_metadata(&self, arguments: &Value) -> ToolMetadata {
        path_start_metadata(arguments, OperationKind::Read)
    }

    fn prepare<'a>(
        &'a self,
        invocation: ToolInvocation,
        context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        Box::pin(async move {
            check_preparation_cancelled(&context)?;
            let args: ReadArgs = parse_args(invocation.into_arguments())?;
            let workspace = preparation_workspace(&context)?.clone();
            let resolved = file_limit::resolve(&workspace, &args.path, self.limit.as_ref()).await?;
            let metadata =
                path_start_metadata(&serde_json::json!({"path": args.path}), OperationKind::Read);
            Ok(PreparedToolInvocation::resource_aware(
                [ToolResourceAccess::shared(ToolResource::workspace_path(
                    resolved.path(),
                ))],
                [path_request(&resolved, PathCapability::Read, "read_file")],
                metadata,
                move |_context| {
                    Box::pin(async move {
                        workspace.revalidate(&resolved).map_err(map_path_error)?;
                        let display_path = compact_display_path(workspace.root(), &args.path);
                        let mut output = read_file_content(
                            resolved.path(),
                            &display_path,
                            args.offset,
                            args.limit,
                            self.max_output_bytes,
                            self.host_files.as_ref(),
                            &self.seen_files,
                        )
                        .await
                        .map_err(map_app_error)?;
                        if let Some(note) = self
                            .limit
                            .as_ref()
                            .and_then(|limit| limit.note(resolved.path()))
                        {
                            output.content = format!("{}\n{note}", output.content.trim_end());
                        }
                        let display = read_file_display_content(
                            workspace.root(),
                            &args.path,
                            &serde_json::json!({"offset": args.offset, "limit": args.limit}),
                        );
                        let mut metadata = ToolMetadata::new()
                            .operation(OperationKind::Read)
                            .affected_path(display);
                        // The same bounded thumbnail feeds the card preview and
                        // the model. Providers strip it for text-only models.
                        let mut images = Vec::new();
                        if let Some(image) = output.image {
                            images.push(ImageContent {
                                data: base64::engine::general_purpose::STANDARD
                                    .encode(&image.bytes),
                                mime_type: image.media_type.to_string(),
                            });
                            metadata =
                                metadata.asset(ToolAsset::new(image.media_type, image.bytes));
                        }
                        if let Some(error) = output.preview_error {
                            metadata = metadata.presentation_notice(error);
                        }
                        let rendered = match output.window {
                            Some(window) => crate::Rendered::new(output.content, window),
                            None => crate::Rendered::text_only(output.content),
                        };
                        // Content and window are already bounded together.
                        Ok(rendered.into_tool_output(metadata)?.with_images(images))
                    })
                },
            ))
        })
    }
}

impl Tool for WriteFileTool {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        WriteFile.spec()
    }

    fn security(&self) -> ToolSecurity {
        // Diff-producing writes read existing content, so both capabilities are
        // independently required and independently authorized.
        ToolSecurity::built_in([CapabilityKind::Write, CapabilityKind::Read])
    }

    fn start_metadata(&self, arguments: &Value) -> ToolMetadata {
        path_start_metadata(arguments, OperationKind::Write)
    }

    fn prepare<'a>(
        &'a self,
        invocation: ToolInvocation,
        context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        Box::pin(async move {
            check_preparation_cancelled(&context)?;
            let args: WriteArgs = parse_args(invocation.into_arguments())?;
            let workspace = preparation_workspace(&context)?.clone();
            let resolved =
                file_limit::resolve_for_write(&workspace, &args.path, self.limit.as_ref()).await?;
            let mut capabilities = vec![path_request(&resolved, PathCapability::Write, "write")];
            if resolved.state() == WorkspacePathState::Existing {
                capabilities.push(path_request(&resolved, PathCapability::Read, "write"));
            }
            let accesses = write_accesses(&resolved);
            let metadata = path_start_metadata(
                &serde_json::json!({"path": args.path}),
                OperationKind::Write,
            );
            Ok(PreparedToolInvocation::resource_aware(
                accesses,
                capabilities,
                metadata,
                move |context| execute_prepared_write(self, workspace, resolved, args, context),
            ))
        })
    }
}

fn execute_prepared_write(
    tool: &WriteFileTool,
    workspace: Workspace,
    resolved: ResolvedWorkspacePath,
    args: WriteArgs,
    context: AuthorizedToolContext,
) -> ToolFuture<'static> {
    let max_output_bytes = tool.max_output_bytes;
    let mutation_observer = tool.mutation_observer.clone();
    let host_files = tool.host_files.clone();
    let seen_files = tool.seen_files.clone();
    Box::pin(async move {
        let display = compact_display_path(workspace.root(), &args.path);
        let _ = context
            .progress()
            .send(
                ToolProgress::new(format!("writing {display}"))
                    .with_metadata(ToolMetadata::new().operation(OperationKind::Write)),
            )
            .await;
        workspace.revalidate(&resolved).map_err(map_path_error)?;
        let mutation_paths = [resolved.path()];
        let outcome = run_observed_mutation(
            mutation_observer.as_ref(),
            &mutation_paths,
            write_file_content(
                resolved.path(),
                &display,
                &args.content,
                max_output_bytes,
                host_files.as_ref(),
                &seen_files,
            ),
        )
        .await?;
        Ok(mutation_output(outcome))
    })
}

// Mutation observation is shared by write and every edit adapter; its paired
// before/after semantics live in the focused `mutation` module.

pub(super) fn write_accesses(path: &ResolvedWorkspacePath) -> Vec<ToolResourceAccess> {
    let mut accesses = vec![ToolResourceAccess::exclusive(ToolResource::workspace_path(
        path.path(),
    ))];
    if path.state() != WorkspacePathState::MissingWriteTarget {
        return accesses;
    }
    let mut child = path.path();
    while let Some(parent) = child.parent() {
        accesses.push(ToolResourceAccess::exclusive(
            ToolResource::directory_membership(parent),
        ));
        if parent.exists() {
            break;
        }
        child = parent;
    }
    accesses
}

pub(super) fn path_start_metadata(arguments: &Value, operation: OperationKind) -> ToolMetadata {
    let mut metadata = ToolMetadata::new().operation(operation);
    if let Some(path) = arguments.get("path").and_then(Value::as_str) {
        metadata = metadata.affected_path(path);
    }
    metadata
}

/// Test helper: build a deny-by-default tool context rooted at `workspace`.
#[cfg(test)]
pub(crate) fn deny_context(
    workspace: Option<rho_sdk::Workspace>,
) -> (
    rho_sdk::tool::ToolContext,
    rho_sdk::tool::ToolProgressReceiver,
) {
    use rho_sdk::tool::ToolContext;

    let (progress, receiver) =
        rho_sdk::tool::tool_progress_channel(std::num::NonZeroUsize::new(4).unwrap());
    (
        ToolContext::new(workspace, rho_sdk::CancellationToken::new(), progress),
        receiver,
    )
}

#[cfg(test)]
#[path = "sdk_adapter_tests.rs"]
mod tests;
