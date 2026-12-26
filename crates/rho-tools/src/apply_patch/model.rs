//! Planned filesystem changes and their presentation metadata.

use std::path::{Path, PathBuf};

use rho_sdk::tool::ToolFileChange;

use crate::{
    diff::unified_diff,
    host_files::TextRoute,
    text_view::{Place, Receipt},
};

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
        /// Where `new_content` differs from `old_content`.
        places: Vec<Place>,
        move_from: Option<MoveSource>,
        /// Decided once at planning. Always `Disk` when `move_from` is set:
        /// ACP-style hosts cannot rename or delete files.
        route: TextRoute,
    },
}

/// What the result says about one applied change.
pub(super) struct Applied {
    /// Its line in the list of files.
    pub(super) summary: String,
    pub(super) path: String,
    /// Numbered lines, or empty when there is nothing the model must see.
    pub(super) detail: String,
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

    /// Describes this change, now applied. `saved` is the text a host holds
    /// after writing it, which it may have formatted: the diff and the file
    /// changes use that text from here on.
    pub(super) fn applied(&mut self, saved: Option<String>) -> Applied {
        let (action, places, path, new_content) = match self {
            Self::Delete { display_path, .. } => {
                return Applied {
                    summary: format!("D {display_path}"),
                    path: display_path.clone(),
                    detail: String::new(),
                };
            }
            Self::Add {
                display_path,
                new_content,
                ..
            } => ('A', None, display_path, new_content),
            Self::Update {
                display_path,
                new_content,
                places,
                ..
            } => ('M', Some(&places[..]), display_path, new_content),
        };
        let saved = saved.unwrap_or_else(|| new_content.clone());
        let receipt = Receipt::new(places.unwrap_or_default(), new_content, &saved);
        *new_content = saved;
        let mut summary = format!("{action} {path} ({})", receipt.length);
        match places {
            None => {}
            Some([]) => summary.push_str(": the patch changed no lines"),
            Some(_) => {
                summary.push_str(": ");
                summary.push_str(&receipt.changed);
            }
        }
        Applied {
            summary,
            path: path.clone(),
            detail: receipt.detail,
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
