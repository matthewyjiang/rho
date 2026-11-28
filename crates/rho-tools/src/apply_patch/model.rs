//! Planned filesystem changes and their presentation metadata.

use std::path::{Path, PathBuf};

use rho_sdk::tool::ToolFileChange;

use crate::{diff::unified_diff, host_files::TextRoute};

#[derive(Debug, Clone)]
pub(super) struct MoveSource {
    pub(super) path: PathBuf,
    pub(super) display_path: String,
    pub(super) content: String,
    /// The source's mode, which the moved file keeps.
    pub(super) permissions: std::fs::Permissions,
    /// The route serving the destination. The move itself runs on disk, but
    /// must not land on a file the host holds.
    pub(super) destination_route: TextRoute,
}

/// One planned filesystem operation. Impossible states are unrepresentable.
#[derive(Debug, Clone)]
pub(super) enum FileChange {
    Add {
        target: PathBuf,
        display_path: String,
        new_content: String,
        /// Decided once at planning, so every later phase uses the same one.
        route: TextRoute,
    },
    Delete {
        target: PathBuf,
        display_path: String,
        previous_content: String,
        previous_permissions: std::fs::Permissions,
    },
    Update {
        target: PathBuf,
        display_path: String,
        old_content: String,
        new_content: String,
        move_from: Option<MoveSource>,
        /// Decided once at planning. Always `Disk` when `move_from` is set:
        /// ACP-style hosts cannot rename or delete files.
        route: TextRoute,
    },
}

impl FileChange {
    pub(super) fn into_file_changes(self) -> Vec<ToolFileChange> {
        match self {
            Self::Add {
                target,
                new_content,
                ..
            } => {
                vec![ToolFileChange::created(target, new_content)]
            }
            Self::Delete {
                target,
                previous_content,
                ..
            } => {
                vec![ToolFileChange::deleted(target, previous_content)]
            }
            Self::Update {
                target,
                old_content,
                new_content,
                move_from,
                ..
            } => match move_from {
                Some(source) => vec![
                    ToolFileChange::deleted(&source.path, source.content),
                    ToolFileChange::moved(source.path, target, new_content),
                ],
                None => vec![ToolFileChange::modified(target, old_content, new_content)],
            },
        }
    }

    pub(super) fn summary_line(&self) -> String {
        match self {
            Self::Add { display_path, .. } => format!("A {display_path}"),
            Self::Delete { display_path, .. } => format!("D {display_path}"),
            Self::Update { display_path, .. } => format!("M {display_path}"),
        }
    }

    pub(super) fn affected_display_paths(&self) -> impl Iterator<Item = &str> {
        let paths = match self {
            Self::Update {
                display_path,
                move_from: Some(source),
                ..
            } => [
                Some(source.display_path.as_str()),
                Some(display_path.as_str()),
            ],
            Self::Add { display_path, .. }
            | Self::Delete { display_path, .. }
            | Self::Update { display_path, .. } => [Some(display_path.as_str()), None],
        };
        paths.into_iter().flatten()
    }

    pub(super) fn diff(&self) -> String {
        match self {
            Self::Add {
                display_path,
                new_content,
                ..
            } => unified_diff("", new_content, display_path, /*created*/ true),
            Self::Delete {
                display_path,
                previous_content,
                ..
            } => unified_diff(previous_content, "", display_path, /*created*/ false),
            Self::Update {
                display_path,
                old_content,
                new_content,
                ..
            } => unified_diff(
                old_content,
                new_content,
                display_path,
                /*created*/ false,
            ),
        }
    }

    pub(super) fn chain_snapshot(&self) -> Option<String> {
        match self {
            Self::Add {
                display_path,
                new_content,
                ..
            }
            | Self::Update {
                display_path,
                new_content,
                ..
            } => Some(crate::text_view::format_chain_snapshot(
                display_path,
                new_content,
                &[],
            )),
            Self::Delete { .. } => None,
        }
    }

    /// Records the text the host holds after writing this change, which it
    /// may have formatted, so the result and rollback use it.
    pub(super) fn record_saved(&mut self, saved: String) {
        match self {
            Self::Add { new_content, .. } | Self::Update { new_content, .. } => {
                *new_content = saved;
            }
            Self::Delete { .. } => {}
        }
    }

    pub(super) fn write_target(&self) -> Option<(&Path, &str)> {
        match self {
            Self::Add {
                target,
                display_path,
                ..
            }
            | Self::Update {
                target,
                display_path,
                ..
            } => Some((target, display_path)),
            Self::Delete { .. } => None,
        }
    }

    pub(super) fn delete_target(&self) -> Option<(&Path, &str)> {
        match self {
            Self::Delete {
                target,
                display_path,
                ..
            } => Some((target, display_path)),
            Self::Update {
                move_from: Some(source),
                ..
            } => Some((&source.path, &source.display_path)),
            Self::Add { .. }
            | Self::Update {
                move_from: None, ..
            } => None,
        }
    }
}
