//! What `read_file`, `grep` and `glob` may reach where the host lets a
//! session see only part of the machine.

use std::{path::Path, sync::Arc};

use rho_sdk::{
    tool::{ToolError, ToolErrorKind},
    ResolvedWorkspacePath, Workspace,
};

use crate::sdk_support::map_path_error;

/// The host's say over what the read tools reach, for a session that must
/// not learn of anything else, not even that it exists. With one, a path it
/// doesn't allow and a path that isn't there get the same answer, and
/// searches go by Git's ignore rules alone.
///
/// Implementors must allow only what [`crate::workspace_walk::lists`] finds
/// from a folder they share: a search judges its root here and trusts the
/// walk for what is in it. The tools ask on a blocking thread, each time
/// anew.
pub trait ReadLimit: Send + Sync {
    /// Whether the session may see `path`, as [`std::fs::canonicalize`]
    /// writes it.
    fn allows(&self, path: &Path) -> bool;

    /// What `read_file` adds below what it shows of `path`.
    fn note(&self, path: &Path) -> Option<String>;
}

/// Resolves `path` for reading, if `limit` allows it.
pub(crate) async fn resolve(
    workspace: &Workspace,
    path: &str,
    limit: Option<&Arc<dyn ReadLimit>>,
) -> Result<ResolvedWorkspacePath, ToolError> {
    let resolved = workspace.resolve_for_read(path);
    let Some(limit) = limit else {
        return resolved.map_err(map_path_error);
    };
    let nothing = || {
        ToolError::new(
            ToolErrorKind::Execution,
            format!("There is nothing you can read at '{path}'."),
        )
    };
    let resolved = resolved.map_err(|_| nothing())?;
    let (limit, asked) = (Arc::clone(limit), resolved.path().to_path_buf());
    match tokio::task::spawn_blocking(move || limit.allows(&asked)).await {
        Ok(true) => Ok(resolved),
        Ok(false) | Err(_) => Err(nothing()),
    }
}

#[cfg(test)]
#[path = "read_limit_tests.rs"]
mod tests;
