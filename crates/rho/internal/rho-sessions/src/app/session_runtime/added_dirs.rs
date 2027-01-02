//! Directories a host adds to a session's workspace, or removes from it,
//! between its turns.
//!
//! The set is saved with the session's snapshot (`persist.rs`). Changing it
//! rebuilds the SDK runtime, so the next tool call sees the new roots.

use std::path::{Path, PathBuf};

use rho_sdk::model::Message;

use super::{model_scoped_config, SessionRuntime, SettingChangeError};
use crate::{
    added_dirs::{AddedDirs, Insertion},
    config::Config,
};

/// Why [`SessionRuntime::add_dir`] added nothing.
#[derive(Debug, thiserror::Error)]
pub enum AddDirError {
    /// The workspace already reaches the directory through this root.
    #[error("{} is already in scope through {}", rho_other_agents::paths::display(.dir), rho_other_agents::paths::display(.root))]
    Covered { dir: PathBuf, root: PathBuf },
    #[error(transparent)]
    Change(SettingChangeError),
}

impl SessionRuntime {
    /// The directories the session's tools reach besides its workspace.
    pub fn added_dirs(&self) -> &AddedDirs {
        &self.added_dirs
    }

    /// Adds the canonical `dir` to the session's workspace scope and saves
    /// a row saying so.
    ///
    /// The live system prompt stays fixed for prompt-cache stability; the
    /// directory and its new AGENTS.md files reach the model as added
    /// context. Later prompt rebuilds (model switch, resume) include them.
    /// On error the session keeps the directories it had.
    pub async fn add_dir(
        &mut self,
        dir: PathBuf,
        process_config: &Config,
    ) -> Result<(), AddDirError> {
        let mut added = self.added_dirs.clone();
        // `dir` is canonical, so the workspace it is checked against must
        // be: one opened through a symlink still covers what is under it.
        let workspace = &self.permission.workspace_root;
        let workspace = workspace
            .canonicalize()
            .unwrap_or_else(|_| workspace.clone());
        if let Insertion::Covered(root) = added.insert(&workspace, dir.clone()) {
            return Err(AddDirError::Covered { dir, root });
        }
        self.change_added_dirs(
            added,
            |new_files| crate::prompt::added_dir_context(&dir, new_files),
            process_config,
        )
        .await
        .map_err(AddDirError::Change)
    }

    /// Takes the added directory at `path` out of the session's workspace
    /// scope and saves a row saying so, as [`Self::add_dir`] adds one; it
    /// may be gone from the disk. Returns it as the session held it. On
    /// error the session keeps the directories it had.
    pub async fn remove_dir(
        &mut self,
        path: &Path,
        process_config: &Config,
    ) -> Result<PathBuf, SettingChangeError> {
        let mut added = self.added_dirs.clone();
        let dir = added.remove(path).ok_or_else(|| not_added(path))?;
        self.change_added_dirs(
            added,
            |_| crate::prompt::removed_dir_context(&dir),
            process_config,
        )
        .await?;
        Ok(dir)
    }

    /// Replaces the added directories with `added`, and saves a row with
    /// what `context` says of it, to the model and to the person, given the
    /// AGENTS.md files the session had not loaded before.
    async fn change_added_dirs(
        &mut self,
        added: AddedDirs,
        context: impl FnOnce(&[(PathBuf, String)]) -> (String, String),
        process_config: &Config,
    ) -> Result<(), SettingChangeError> {
        let previous = self.added_dirs.clone();
        self.install_added_dirs(added.clone(), process_config)
            .await?;
        let new_files = self
            .built
            .prompt_template
            .as_mut()
            .map(|template| template.set_added_dirs(&added))
            .unwrap_or_default();
        // The row also advances the revision the saved set rides on.
        let (model, display) = context(&new_files);
        if let Err(error) = self.append_context(
            model,
            Message::user_text(display),
            /*display_key*/ None,
            [],
        ) {
            if let Some(template) = self.built.prompt_template.as_mut() {
                template.set_added_dirs(&previous);
            }
            let error = match self.install_added_dirs(previous, process_config).await {
                Ok(()) => error,
                Err(rollback) => error.context(format!("rollback failed: {rollback}")),
            };
            return Err(SettingChangeError::Apply(error));
        }
        self.report_prompt_problems();
        Ok(())
    }

    /// Rebuilds the runtime onto a workspace granting `added`, which later
    /// subagents are launched with too. On error the session keeps the
    /// directories and the runtime it had.
    async fn install_added_dirs(
        &mut self,
        added: AddedDirs,
        process_config: &Config,
    ) -> Result<(), SettingChangeError> {
        let config = model_scoped_config(&self.current_model(), process_config);
        // The rebuild reads the session's set.
        let previous = std::mem::replace(&mut self.added_dirs, added);
        let (mode, writes) = (self.permission.mode, self.permission.writes.clone());
        if let Err(error) = self.rebuild_runtime(&config, mode, writes).await {
            self.added_dirs = previous;
            return Err(error);
        }
        if let Some(manager) = self.built.tools.subagents() {
            manager.update_added_dirs(self.added_dirs.clone());
        }
        Ok(())
    }
}

/// Refuses to remove `path`, which the session was never given.
pub(crate) fn not_added(path: &Path) -> SettingChangeError {
    SettingChangeError::Unsupported(format!(
        "{} is not one of the session's added directories",
        rho_other_agents::paths::display(path)
    ))
}

#[cfg(test)]
#[path = "added_dirs_tests.rs"]
mod tests;
