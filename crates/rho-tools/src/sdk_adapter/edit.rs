//! SDK adapters and authorization policy for file edit tools.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    sync::Arc,
};

use serde::Deserialize;
use serde_json::Value;

use rho_sdk::{
    tool::{
        AuthorizedToolContext, OperationKind, PreparedToolInvocation, Tool, ToolError,
        ToolErrorKind, ToolFuture, ToolInvocation, ToolMetadata, ToolPreparationContext,
        ToolPrepareFuture, ToolProgress, ToolResource, ToolResourceAccess, ToolSecurity,
    },
    CapabilityKind, CapabilityRequest, ResolvedWorkspacePath, Workspace, WorkspacePathState,
};

use crate::{
    apply_patch::{
        apply_hunks, parse_patch, patch_paths_lenient, reject_symlink_entry, ApplyPatch, Hunk,
    },
    sdk_support::{
        check_preparation_cancelled, map_invalid_app_error, map_path_error, parse_args,
        path_request, preparation_workspace, PathCapability,
    },
    str_replace::{str_replace_content, StrReplace, StrReplaceArgs},
    tool::{compact_display_path, Tool as AppTool, ToolError as AppToolError},
};

use super::{mutation_output, path_start_metadata, run_observed_mutation, write_accesses};

struct ApplyPatchTool {
    max_output_bytes: usize,
    mutation_observer: Option<Arc<dyn crate::WorkspaceMutationObserver>>,
    host_files: Option<Arc<dyn crate::HostTextFiles>>,
    seen_files: crate::SeenFiles,
}

struct StrReplaceTool {
    max_output_bytes: usize,
    mutation_observer: Option<Arc<dyn crate::WorkspaceMutationObserver>>,
    host_files: Option<Arc<dyn crate::HostTextFiles>>,
    seen_files: crate::SeenFiles,
    limit: Option<Arc<dyn crate::FileLimit>>,
}

pub(super) fn build_sdk_tool(
    format: crate::EditFormat,
    max_output_bytes: usize,
    mutation_observer: Option<Arc<dyn crate::WorkspaceMutationObserver>>,
    host_files: Option<Arc<dyn crate::HostTextFiles>>,
    seen_files: crate::SeenFiles,
    limit: Option<Arc<dyn crate::FileLimit>>,
) -> Arc<dyn Tool> {
    match format {
        crate::EditFormat::ApplyPatch => Arc::new(ApplyPatchTool {
            max_output_bytes,
            mutation_observer,
            host_files,
            seen_files,
        }),
        crate::EditFormat::StrReplace => Arc::new(StrReplaceTool {
            max_output_bytes,
            mutation_observer,
            host_files,
            seen_files,
            limit,
        }),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyPatchArgs {
    input: String,
}

impl Tool for StrReplaceTool {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        StrReplace.spec()
    }

    fn security(&self) -> ToolSecurity {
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
            let args: StrReplaceArgs = parse_args(invocation.into_arguments())?;
            args.validate().map_err(map_invalid_app_error)?;
            let workspace = preparation_workspace(&context)?.clone();
            // A few calls would make a file grow a thousandfold each.
            if self.limit.is_some() && args.replace_all {
                return Err(ToolError::new(
                    ToolErrorKind::InvalidArguments,
                    "You can't use replace_all here. Name each place.",
                ));
            }
            let resolved =
                crate::file_limit::resolve_for_write(&workspace, &args.path, self.limit.as_ref())
                    .await?;
            let metadata = path_start_metadata(
                &serde_json::json!({"path": args.path}),
                OperationKind::Write,
            );
            Ok(PreparedToolInvocation::resource_aware(
                [ToolResourceAccess::exclusive(ToolResource::workspace_path(
                    resolved.path(),
                ))],
                [
                    path_request(&resolved, PathCapability::Write, "str_replace"),
                    path_request(&resolved, PathCapability::Read, "str_replace"),
                ],
                metadata,
                move |context| {
                    execute_prepared_string_edit(self, workspace, resolved, args, context)
                },
            ))
        })
    }
}

impl Tool for ApplyPatchTool {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        ApplyPatch.spec()
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([CapabilityKind::Write, CapabilityKind::Read])
    }

    fn start_metadata(&self, arguments: &Value) -> ToolMetadata {
        patch_start_metadata(arguments)
    }

    fn prepare<'a>(
        &'a self,
        invocation: ToolInvocation,
        context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        Box::pin(async move {
            check_preparation_cancelled(&context)?;
            let metadata = patch_start_metadata(invocation.arguments());
            let args: ApplyPatchArgs = parse_args(invocation.into_arguments())?;
            let hunks = parse_patch(&args.input).map_err(|error| {
                ToolError::new(ToolErrorKind::InvalidArguments, error.to_string())
            })?;
            let workspace = preparation_workspace(&context)?.clone();
            let mut path_set = PatchPathSet::default();
            for hunk in &hunks {
                path_set.collect(
                    &workspace,
                    hunk.source_path(),
                    /*require_existing*/ hunk.requires_existing_source(),
                    /*reject_symlink_leaf*/ hunk.mutates_source_entry(),
                )?;
                if let Some(destination) = hunk.move_destination() {
                    path_set.collect(
                        &workspace,
                        destination,
                        /*require_existing*/ false,
                        /*reject_symlink_leaf*/ false,
                    )?;
                }
            }
            let PatchPathSet {
                resolved_by_request,
                validation_by_request: _,
                resolved_by_canonical,
                read_capabilities: _,
                accesses,
                capabilities,
            } = path_set;
            Ok(PreparedToolInvocation::resource_aware(
                accesses,
                capabilities,
                metadata,
                move |context| {
                    execute_prepared_patch(
                        self,
                        workspace,
                        resolved_by_canonical,
                        resolved_by_request,
                        hunks,
                        context,
                    )
                },
            ))
        })
    }
}

#[derive(Default)]
struct PatchPathSet {
    resolved_by_request: HashMap<String, PathBuf>,
    validation_by_request: HashMap<String, PatchPathValidation>,
    resolved_by_canonical: BTreeMap<PathBuf, ResolvedWorkspacePath>,
    read_capabilities: BTreeSet<PathBuf>,
    accesses: Vec<ToolResourceAccess>,
    capabilities: Vec<CapabilityRequest>,
}

#[derive(Clone, Copy, Default)]
struct PatchPathValidation {
    require_existing: bool,
    reject_symlink_leaf: bool,
}

impl PatchPathSet {
    fn collect(
        &mut self,
        workspace: &Workspace,
        requested_path: &str,
        require_existing: bool,
        reject_symlink_leaf: bool,
    ) -> Result<(), ToolError> {
        let prior = self
            .validation_by_request
            .get(requested_path)
            .copied()
            .unwrap_or_default();
        if (!require_existing || prior.require_existing)
            && (!reject_symlink_leaf || prior.reject_symlink_leaf)
            && self.resolved_by_request.contains_key(requested_path)
        {
            return Ok(());
        }
        let required = PatchPathValidation {
            require_existing: prior.require_existing || require_existing,
            reject_symlink_leaf: prior.reject_symlink_leaf || reject_symlink_leaf,
        };
        if required.reject_symlink_leaf {
            let lexical = workspace.resolve(requested_path).map_err(map_path_error)?;
            reject_symlink_entry(&lexical, requested_path).map_err(map_invalid_app_error)?;
        }
        let resolved = if required.require_existing {
            workspace
                .resolve_for_read(requested_path)
                .map_err(map_path_error)?
        } else {
            workspace
                .resolve_for_write(requested_path)
                .map_err(map_path_error)?
        };
        self.validation_by_request
            .insert(requested_path.to_string(), required);
        let canonical = resolved.path().to_path_buf();
        self.resolved_by_request
            .insert(requested_path.to_string(), canonical.clone());
        if !self.resolved_by_canonical.contains_key(&canonical) {
            self.accesses.extend(write_accesses(&resolved));
            self.capabilities.push(path_request(
                &resolved,
                PathCapability::Write,
                "apply_patch",
            ));
        }
        if (required.require_existing || resolved.state() == WorkspacePathState::Existing)
            && self.read_capabilities.insert(canonical.clone())
        {
            self.capabilities
                .push(path_request(&resolved, PathCapability::Read, "apply_patch"));
        }
        self.resolved_by_canonical
            .entry(canonical)
            .or_insert(resolved);
        Ok(())
    }
}

fn execute_prepared_string_edit(
    tool: &StrReplaceTool,
    workspace: Workspace,
    resolved: ResolvedWorkspacePath,
    args: StrReplaceArgs,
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
                ToolProgress::new(format!("editing {display}"))
                    .with_metadata(ToolMetadata::new().operation(OperationKind::Write)),
            )
            .await;
        workspace.revalidate(&resolved).map_err(map_path_error)?;
        let mutation_paths = [resolved.path()];
        let outcome = run_observed_mutation(mutation_observer.as_ref(), &mutation_paths, async {
            let outcome = str_replace_content(
                resolved.path(),
                &display,
                &args.old_string,
                &args.new_string,
                /*replace_all*/ args.replace_all,
                max_output_bytes,
                host_files.as_ref(),
            )
            .await?;
            seen_files.edited(&outcome.file_changes);
            Ok(outcome)
        })
        .await?;
        Ok(mutation_output(outcome))
    })
}

fn execute_prepared_patch(
    tool: &ApplyPatchTool,
    workspace: Workspace,
    resolved: BTreeMap<PathBuf, ResolvedWorkspacePath>,
    requested_paths: HashMap<String, PathBuf>,
    hunks: Vec<Hunk>,
    context: AuthorizedToolContext,
) -> ToolFuture<'static> {
    let max_output_bytes = tool.max_output_bytes;
    let mutation_observer = tool.mutation_observer.clone();
    let host_files = tool.host_files.clone();
    let seen_files = tool.seen_files.clone();
    Box::pin(async move {
        let total = hunks.len() as u64;
        let _ = context
            .progress()
            .send(
                ToolProgress::new(format!("applying patch ({total} file op(s))"))
                    .with_metadata(ToolMetadata::new().operation(OperationKind::Write)),
            )
            .await;
        let mutation_paths = resolved
            .values()
            .map(ResolvedWorkspacePath::path)
            .collect::<Vec<_>>();
        for prepared in resolved.values() {
            workspace.revalidate(prepared).map_err(map_path_error)?;
        }
        let outcome = run_observed_mutation(mutation_observer.as_ref(), &mutation_paths, async {
            let outcome = apply_hunks(
                hunks,
                |requested| {
                    let path = requested_paths.get(requested).ok_or_else(|| {
                        AppToolError::Message(format!(
                            "patch path '{requested}' was not prepared for this invocation"
                        ))
                    })?;
                    let prepared = resolved.get(path).ok_or_else(|| {
                        AppToolError::Message(format!(
                            "patch target '{}' was not prepared for this invocation",
                            path.display()
                        ))
                    })?;
                    workspace
                        .revalidate(prepared)
                        .map_err(|error| AppToolError::Message(error.to_string()))?;
                    Ok(path.clone())
                },
                |path| compact_display_path(workspace.root(), path),
                max_output_bytes,
                host_files.as_ref(),
            )
            .await?;
            seen_files.edited(&outcome.file_changes);
            Ok(outcome)
        })
        .await?;
        let _ = context
            .progress()
            .send(
                ToolProgress::new(format!("updated {} file(s)", outcome.display_paths.len()))
                    .units(total.max(1), total.max(1))
                    .with_metadata(ToolMetadata::new().operation(OperationKind::Write)),
            )
            .await;
        Ok(mutation_output(outcome))
    })
}

fn patch_start_metadata(arguments: &Value) -> ToolMetadata {
    let mut metadata = ToolMetadata::new().operation(OperationKind::Write);
    if let Some(input) = arguments.get("input").and_then(Value::as_str) {
        for path in patch_paths_lenient(input) {
            metadata = metadata.affected_path(path);
        }
    }
    metadata
}
