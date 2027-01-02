//! `rho/instructions/file/*`, `rho/prompt_templates/*` and
//! `rho/model_prompts/*`: the daemon user's global instructions,
//! `~/.rho/AGENTS.md` (`instructions.rs`), global prompt templates,
//! `~/.rho/prompts/` (`templates.rs`), and per-model prompts,
//! `~/.rho/model-prompts/` (`model_prompts.rs`).
//!
//! All are found through the home, not `RHO_HOME`, as a session finds
//! them. The sessions rho runs read the instructions as they open, a model's
//! prompt also as they switch to it, and the templates as they use them, and those on another runtime hear of changed
//! instructions at their next turn, so a write tells no session.
//!
//! A write holds its files' lock from the read its revision is checked
//! against through its last change, so no other rho process changes them in
//! between. A text editor takes no lock, nor does `/remember` under another
//! `RHO_HOME` take the same one, so their saves can still land in that
//! window, which lasts microseconds.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use rho_protocol::{
    InstructionsFileGetResponse, InstructionsFileSetParams, InstructionsFileSetResponse,
    ModelPromptsFileDeleteParams, ModelPromptsFileDeleteResponse, ModelPromptsFileSetParams,
    ModelPromptsFileSetResponse, ModelPromptsListResponse, PromptTemplatesFileDeleteParams,
    PromptTemplatesFileDeleteResponse, PromptTemplatesFileSetParams,
    PromptTemplatesFileSetResponse, PromptTemplatesListParams, PromptTemplatesListResponse,
    RpcError,
};

use super::{agents, configured, sessions::Workspace, settings::ConfigStore, text_file::fitting};
use rho_sessions::blocking::host_work as blocking;

mod instructions;
mod model_prompts;
mod templates;

/// The daemon user's global instructions, prompt templates and per-model
/// prompts.
pub(super) struct GlobalFiles {
    /// The home they are under, when there is one.
    home: Option<PathBuf>,
    /// Where `/remember` locks instructions.
    lock_dir: PathBuf,
    /// Held through an edit, so this daemon's edits wait for each other
    /// instead of finding a lock held. One for every file, since edits are
    /// rare.
    edits: Mutex<()>,
}

impl GlobalFiles {
    pub(super) fn new(rho_home: &Path) -> Self {
        Self {
            home: rho_other_agents::paths::home_dir(),
            lock_dir: rho_other_agents::paths::state_path(rho_home, "locks"),
            edits: Mutex::new(()),
        }
    }

    pub(super) async fn read_instructions(
        self: &Arc<Self>,
    ) -> Result<InstructionsFileGetResponse, RpcError> {
        let files = Arc::clone(self);
        blocking(move || {
            let read = instructions::get(files.home()?)?;
            fitting(read, || "the global instructions".to_owned())
        })
        .await?
    }

    pub(super) async fn write_instructions(
        self: &Arc<Self>,
        params: InstructionsFileSetParams,
    ) -> Result<InstructionsFileSetResponse, RpcError> {
        self.edit(move |files, home| instructions::set(home, &files.lock_dir, params))
            .await
    }

    /// The templates of `config.toml` are those of the last one that loaded,
    /// as for `rho/agents/list`, so a hand edit that breaks the file leaves
    /// the page as it was.
    pub(super) async fn list_templates(
        self: &Arc<Self>,
        params: PromptTemplatesListParams,
        settings: &ConfigStore,
    ) -> Result<PromptTemplatesListResponse, RpcError> {
        let workspace = params
            .workspace
            .map(|path| Workspace::parse("workspace", &path))
            .transpose()?;
        let config = agents::config(settings).await?;
        let files = Arc::clone(self);
        blocking(move || {
            let listed = templates::list(
                files.home()?,
                workspace.as_ref().map(Workspace::path),
                config.prompt_templates.clone(),
            )?;
            let folder = listed.directory.clone();
            fitting(listed, || {
                format!("the prompt templates in {}", folder.display())
            })
        })
        .await?
    }

    pub(super) async fn write_template(
        self: &Arc<Self>,
        params: PromptTemplatesFileSetParams,
    ) -> Result<PromptTemplatesFileSetResponse, RpcError> {
        self.edit(move |_, home| templates::set(home, params)).await
    }

    pub(super) async fn delete_template(
        self: &Arc<Self>,
        params: PromptTemplatesFileDeleteParams,
    ) -> Result<PromptTemplatesFileDeleteResponse, RpcError> {
        self.edit(move |_, home| templates::delete(home, params))
            .await
    }

    pub(super) async fn list_model_prompts(
        self: &Arc<Self>,
    ) -> Result<ModelPromptsListResponse, RpcError> {
        let files = Arc::clone(self);
        blocking(move || {
            let listed = model_prompts::list(files.home()?)?;
            let folder = listed.directory.clone();
            fitting(listed, || {
                format!("the model prompts in {}", folder.display())
            })
        })
        .await?
    }

    pub(super) async fn write_model_prompt(
        self: &Arc<Self>,
        params: ModelPromptsFileSetParams,
    ) -> Result<ModelPromptsFileSetResponse, RpcError> {
        self.edit(move |_, home| model_prompts::set(home, params))
            .await
    }

    pub(super) async fn delete_model_prompt(
        self: &Arc<Self>,
        params: ModelPromptsFileDeleteParams,
    ) -> Result<ModelPromptsFileDeleteResponse, RpcError> {
        self.edit(move |_, home| model_prompts::delete(home, params))
            .await
    }

    /// Runs `edit`, given the home, off the async workers once this daemon's
    /// other edits are done.
    async fn edit<T: Send + 'static>(
        self: &Arc<Self>,
        edit: impl FnOnce(&Self, &Path) -> Result<T, RpcError> + Send + 'static,
    ) -> Result<T, RpcError> {
        let files = Arc::clone(self);
        blocking(move || {
            let _editing = files.edits.lock().unwrap_or_else(PoisonError::into_inner);
            edit(&files, files.home()?)
        })
        .await?
    }

    fn home(&self) -> Result<&Path, RpcError> {
        self.home.as_deref().ok_or_else(configured::no_home)
    }
}

#[cfg(test)]
#[path = "global_files_tests.rs"]
mod tests;
