//! The hooks files the daemon reads and writes for its clients, and the one
//! rule every write follows. `rho/hooks/file/*` (`hooks_file.rs`) reads and
//! replaces the user's file whole; `rho/hooks/config/*` (`hooks_config.rs`)
//! edits the user's or a project's one hook at a time. Both go through
//! [`HooksStore::snapshot`] and [`HooksStore::edit`], so they agree on a
//! file's revision and on what may be written.
//!
//! A file's revision is the SHA-256 of its bytes. A write lands only when
//! it adds no wrong entry ([`HooksSave`]): one that was wrong before may stay
//! as it was, so a file with several is fixed one at a time. Sessions read
//! the file as they open and on `rho/session/hooks/reload`. A write whose
//! client asks for it also reaches the loaded ones ([`Saved`]).
//!
//! An edit holds the file's edit lock from the read its revision is checked
//! against through its write, as a `config.toml` edit does, so no other rho
//! process replaces the file in between. A text editor takes no lock; its
//! save in that window is a conflict too, and stays.

use std::{
    io,
    path::{Path, PathBuf},
};

use rho_protocol::{ConfigRevision, ErrorCode, RpcError};

use super::text_file;
use rho_atomic_file::{replace_if_unchanged, replace_regular_if_unchanged, ReplacedAccess};
use rho_sessions::hooks::{EditedHooks, HookConfigError, HooksSave, SavedHooks, SavedPart};

/// The hooks files the daemon writes: the user's, and any project's a
/// client names.
pub(super) struct HooksStore {
    /// The user's hooks file.
    user: PathBuf,
    /// Held from an edit's read through its write, so this daemon's edits
    /// wait for each other instead of finding the edit lock held. One for
    /// every file, since edits are rare.
    edits: tokio::sync::Mutex<()>,
}

/// One hooks file, with the rules a session loads it by.
pub(super) enum HooksTarget {
    /// The user's file.
    User(PathBuf),
    /// The file of the project at `root`, at `path`.
    Project { root: PathBuf, path: PathBuf },
}

/// What an edit leaves at its file.
pub(super) enum Replacement {
    /// The file's new text, which may add no wrong entry.
    Edited(EditedHooks),
    /// No file.
    Delete,
}

/// A hooks file as an edit left it.
pub(super) struct Saved {
    pub(super) revision: ConfigRevision,
    /// What of it loaded sessions may take; `None` when nothing in it can be
    /// read, which is only so for one that was as wrong before.
    pub(super) hooks: Option<SavedHooks>,
}

/// A hooks file as read at one moment.
pub(super) struct Snapshot {
    /// Where the file is, as clients are shown it.
    pub(super) path: PathBuf,
    /// The revision of `bytes`.
    pub(super) revision: ConfigRevision,
    /// Its bytes; `None` when there is no file.
    bytes: Option<Vec<u8>>,
}

impl HooksStore {
    pub(super) fn new(rho_home: &Path) -> Self {
        Self {
            user: rho_sessions::hooks::user_hooks_path(rho_home),
            edits: tokio::sync::Mutex::new(()),
        }
    }

    /// The user's hooks file.
    pub(super) fn user(&self) -> HooksTarget {
        HooksTarget::User(self.user.clone())
    }

    /// The hooks file of the project a session opened in `workspace` loads,
    /// found as `rho/hooks/list` finds it. Refused when that is the user's
    /// file, as when `workspace` is the home outside a repository or the
    /// project's `.rho` links to the Rho home: edited as a project's, the
    /// user's file would be held to the project rules.
    pub(super) fn project(&self, workspace: &Path) -> Result<HooksTarget, RpcError> {
        let root = rho_sessions::workspace::known_project_root(workspace).ok_or_else(|| {
            RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "{}: rho does not know the folder these worktrees were made for, so no project's hooks run here",
                    workspace.display()
                ),
            )
        })?;
        let path = rho_sessions::hooks::project_hooks_path(&root);
        let shared = matches!(
            (path.parent(), self.user.parent()),
            (Some(project), Some(user)) if rho_sessions::plugins::state::same_location(project, user)
        );
        if shared {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "{}: this project's hooks file is the user's; use scope `user`",
                    path.display()
                ),
            ));
        }
        Ok(HooksTarget::Project { root, path })
    }

    /// The file `target` names as it is now.
    pub(super) fn snapshot(&self, target: &HooksTarget) -> Result<Snapshot, RpcError> {
        Snapshot::read(target.path())
    }

    /// While the file `target` names is still at revision `expected`,
    /// replaces it with what `edit` makes of it, which changes `part` of the
    /// file. A stale `expected` is a conflict before `edit` runs. New text
    /// is written atomically, creating its directory, unless it adds a wrong
    /// entry to `target`; [`Replacement::Delete`] removes the file.
    pub(super) async fn edit(
        &self,
        target: &HooksTarget,
        expected: &ConfigRevision,
        part: SavedPart,
        edit: impl FnOnce(&Snapshot) -> Result<Replacement, RpcError>,
    ) -> Result<Saved, RpcError> {
        let path = target.path();
        let _editing = self.edits.lock().await;
        let _locked = rho_sessions::edit_lock::acquire_edit_lock(path)
            .map_err(|error| text_file::not_locked(path, &error))?;
        let current = Snapshot::read(path)?;
        if current.revision != *expected {
            return Err(text_file::changed(&current.path));
        }
        let replacement = edit(&current)?;
        let written = match &replacement {
            Replacement::Edited(edited) => {
                target.refuse_project_link()?;
                let save = HooksSave {
                    before: current.text().ok().flatten(),
                    edited,
                };
                target
                    .check(&save)
                    .map_err(|error| RpcError::new(ErrorCode::InvalidParams, error.to_string()))?;
                let replace = match target {
                    HooksTarget::User(_) => replace_if_unchanged,
                    HooksTarget::Project { .. } => replace_regular_if_unchanged,
                };
                let replaced = replace(
                    path,
                    current.bytes.as_deref(),
                    edited.text.as_bytes(),
                    ReplacedAccess::KeptOrPrivate,
                );
                text_file::saved(path, replaced)
            }
            // Already gone. A link that leads nowhere is still there to delete.
            Replacement::Delete
                if path
                    .symlink_metadata()
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound) =>
            {
                Ok(())
            }
            Replacement::Delete => text_file::remove(path, current.bytes.as_deref()),
        };
        written?;
        let text = match &replacement {
            Replacement::Edited(edited) => Some(edited.text.as_str()),
            Replacement::Delete => None,
        };
        Ok(Saved {
            revision: text_file::revision(text.map(str::as_bytes)),
            hooks: target.saved(text, part).ok(),
        })
    }
}

impl HooksTarget {
    fn path(&self) -> &Path {
        match self {
            Self::User(path) | Self::Project { path, .. } => path,
        }
    }

    /// Refuses new text for a project's file that is itself a link: a project
    /// may come from anyone, and could have the edit land in the user's. Its
    /// `.rho` folder may be one, as when checkouts share it.
    fn refuse_project_link(&self) -> Result<(), RpcError> {
        match self {
            Self::Project { path, .. } if path.is_symlink() => Err(text_file::invalid(format!(
                "{} is a link, so rho does not change it",
                path.display()
            ))),
            Self::Project { .. } | Self::User(_) => Ok(()),
        }
    }

    /// What was saved of the file, now `text`, read as a session reads it.
    fn saved(&self, text: Option<&str>, part: SavedPart) -> Result<SavedHooks, HookConfigError> {
        match self {
            Self::User(path) => SavedHooks::user(path, text, part),
            Self::Project { root, .. } => SavedHooks::project(root, text, part),
        }
    }

    /// Checks `save` as a session loads this file: a project's under the
    /// project rules, such as naming each program by path.
    fn check(&self, save: &HooksSave<'_>) -> Result<(), HookConfigError> {
        match self {
            Self::User(path) => save.check_user(path),
            Self::Project { root, .. } => save.check_project(root),
        }
    }
}

impl Snapshot {
    fn read(path: &Path) -> Result<Self, RpcError> {
        let bytes = text_file::read(path)?;
        Ok(Self {
            path: rho_other_agents::paths::without_verbatim_prefix(path.to_path_buf()),
            revision: text_file::revision(bytes.as_deref()),
            bytes,
        })
    }

    /// The file's text; `None` when there is no file. TOML is UTF-8, so
    /// other bytes are a file only a hand edit fixes.
    pub(super) fn text(&self) -> Result<Option<&str>, RpcError> {
        self.bytes
            .as_deref()
            .map(|bytes| text_file::utf8(&self.path, bytes))
            .transpose()
    }
}

#[cfg(test)]
#[path = "hooks_store_tests.rs"]
mod tests;
