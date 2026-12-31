//! Which sessions the list holds: `/resume` lists one folder's.

use std::path::{Path, PathBuf};

use super::nodes::Node;

/// Which sessions the list holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) enum Scope {
    All,
    /// Those that work in a folder, or in a worktree of it.
    Folder(ScopeFolder),
}

/// A folder as given and as the disk names it: a session is saved under one
/// or the other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) struct ScopeFolder {
    given: PathBuf,
    resolved: PathBuf,
}

impl Scope {
    pub(in crate::tui) fn folder(path: &Path) -> Self {
        Self::Folder(ScopeFolder {
            given: path.to_path_buf(),
            resolved: rho_other_agents::paths::canonicalize(path)
                .unwrap_or_else(|_| path.to_path_buf()),
        })
    }

    pub(super) fn holds(&self, node: &Node) -> bool {
        match self {
            Self::All => true,
            Self::Folder(folder) => [&node.path, &node.project_path]
                .into_iter()
                .any(|path| *path == folder.given || *path == folder.resolved),
        }
    }

    pub(super) fn title(&self) -> String {
        match self {
            Self::All => "Sessions".into(),
            Self::Folder(folder) => {
                format!(
                    "Sessions · {}",
                    rho_other_agents::paths::dir_name(&folder.given)
                )
            }
        }
    }
}
