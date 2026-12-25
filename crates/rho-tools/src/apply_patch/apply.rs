//! Apply parsed Codex-style patch hunks to the filesystem.
//!
//! Pipeline:
//! 1. plan all changes and reject conflicts
//! 2. derive presentation output from the plan
//! 3. revalidate and commit in patch order
//! 4. roll back complete mutations and report any dirty targets

use std::{path::PathBuf, sync::Arc};

use crate::{
    file_mutation::FileMutationOutcome,
    host_files::HostTextFiles,
    tool::{truncate, ToolError},
};

#[cfg(test)]
use crate::file_mutation::{AtomicCreateFaultInjector, RewriteFaultInjector};

use super::{
    parser::Hunk,
    planning::plan_hunks,
    transaction::{commit_changes, CreateFault, RewriteFault},
};

pub(super) use super::model::FileChange;
pub(crate) use super::planning::reject_symlink_entry;
#[cfg(test)]
pub(super) use super::transaction::rollback_one;

/// Applies `hunks`. Additions and in-place updates of paths `host_files`
/// serves go through the host; deletions and moves stay on disk.
pub(crate) async fn apply_hunks(
    hunks: Vec<Hunk>,
    resolve_path: impl Fn(&str) -> Result<PathBuf, ToolError>,
    display_path: impl Fn(&str) -> String,
    max_output_bytes: usize,
    host_files: Option<&Arc<dyn HostTextFiles>>,
) -> Result<FileMutationOutcome, ToolError> {
    apply_hunks_inner(
        hunks,
        resolve_path,
        display_path,
        max_output_bytes,
        host_files,
        /*rewrite_fault*/ None,
        /*create_fault*/ None,
    )
    .await
}

#[cfg(test)]
pub(super) async fn apply_hunks_with_faults(
    hunks: Vec<Hunk>,
    resolve_path: impl Fn(&str) -> Result<PathBuf, ToolError>,
    display_path: impl Fn(&str) -> String,
    max_output_bytes: usize,
    rewrite_fault: Option<Arc<dyn RewriteFaultInjector>>,
    create_fault: Option<Arc<dyn AtomicCreateFaultInjector>>,
) -> Result<FileMutationOutcome, ToolError> {
    apply_hunks_inner(
        hunks,
        resolve_path,
        display_path,
        max_output_bytes,
        /*host_files*/ None,
        rewrite_fault,
        create_fault,
    )
    .await
}

async fn apply_hunks_inner(
    hunks: Vec<Hunk>,
    resolve_path: impl Fn(&str) -> Result<PathBuf, ToolError>,
    display_path: impl Fn(&str) -> String,
    max_output_bytes: usize,
    host_files: Option<&Arc<dyn HostTextFiles>>,
    rewrite_fault: RewriteFault,
    create_fault: CreateFault,
) -> Result<FileMutationOutcome, ToolError> {
    let mut planned = plan_hunks(&hunks, &resolve_path, &display_path, host_files).await?;
    // The commit runs to its end, rollback included, even when the call is
    // cancelled, so a dropped call never leaves only some changes applied.
    let (returned, saved) = tokio::spawn(async move {
        let saved = commit_changes(&planned, rewrite_fault, create_fault).await;
        (planned, saved)
    })
    .await
    .map_err(|error| ToolError::Message(format!("patch task failed: {error}")))?;
    planned = returned;
    let saved = saved?;
    let receipts = planned
        .iter_mut()
        .zip(saved)
        .map(|(change, saved)| change.record_saved(saved))
        .collect::<Vec<_>>();

    let summary_lines = planned
        .iter()
        .zip(&receipts)
        .map(|(change, receipt)| change.summary_line(receipt.as_ref()))
        .collect::<Vec<_>>();
    let diff = planned
        .iter()
        .map(FileChange::diff)
        .collect::<Vec<_>>()
        .join("\n\n");
    let display_paths = planned
        .iter()
        .flat_map(FileChange::affected_display_paths)
        .map(str::to_string)
        .collect::<Vec<_>>();
    let mut content = format!(
        "Success. Updated the following files:\n{}",
        summary_lines.join("\n")
    );
    for (change, receipt) in planned.iter().zip(&receipts) {
        let (Some((_, path)), Some(receipt)) = (change.write_target(), receipt) else {
            continue;
        };
        if receipt.detail.is_empty() {
            continue;
        }
        // The summary names the file when there is only one.
        if planned.len() > 1 {
            content.push_str("\n\n");
            content.push_str(path);
        }
        content.push('\n');
        content.push_str(&receipt.detail);
    }
    Ok(FileMutationOutcome {
        content: truncate(content, max_output_bytes),
        display_paths,
        diff,
        file_changes: planned
            .into_iter()
            .flat_map(FileChange::into_file_changes)
            .collect(),
    })
}
