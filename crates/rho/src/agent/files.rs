//! The user's own agent files, as `/agents` changes them: which file an id
//! names, saving new text to it, and deleting it. The TUI's delete and the
//! daemon's `rho/agents/file/*` share these, so both refuse the same agents
//! and re-authorize the file the same way before touching it.

use crate::config::agent_keys::is_internal_agent_id;
use std::path::{Path, PathBuf};

use thiserror::Error;

use super::{
    authorize::AuthorizeAgentPathError,
    authorize_existing_agent_file,
    edit::{remove_agent_file, replace_agent_file},
    parse_definition, AgentAccess, AgentCatalog, AgentCatalogError, AgentOrigin,
    SaveDefinitionError,
};

/// The definition file of one of the user's agents: the effective
/// definition of its id, from `~/.rho/agents` or a trusted project's
/// `.agents/agents`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UserAgentFile {
    pub(crate) id: String,
    pub(crate) origin: AgentOrigin,
    pub(crate) path: PathBuf,
}

#[derive(Debug, Error)]
pub(crate) enum AgentFileError {
    /// No agent of the id loads, or a skipped file keeps it unavailable.
    #[error(transparent)]
    NotFound(AgentCatalogError),
    #[error("agent '{id}' is not one of your agent files")]
    NotEditable { id: String },
    /// The file or its directory is no longer one the user may edit, such
    /// as a directory swapped for a symlink since discovery.
    #[error(transparent)]
    Unsafe(AuthorizeAgentPathError),
    /// The new text does not define the agent as the editor would save it.
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Save(SaveDefinitionError),
}

impl UserAgentFile {
    /// The file that saving or deleting `id` changes, when `catalog`'s
    /// definition of it is one of the user's files.
    pub(crate) fn find(catalog: &AgentCatalog, id: &str) -> Result<Self, AgentFileError> {
        let not_editable = || AgentFileError::NotEditable { id: id.to_owned() };
        // Internal agents are not in `find`, which would call them unknown.
        if is_internal_agent_id(id) {
            return Err(not_editable());
        }
        let entry = catalog.find(id).map_err(AgentFileError::NotFound)?;
        let path = match (AgentAccess::of(entry), &entry.metadata.path) {
            (AgentAccess::Editable, Some(path)) => path.clone(),
            _ => return Err(not_editable()),
        };
        Ok(Self {
            id: id.to_owned(),
            origin: entry.metadata.origin,
            path,
        })
    }

    /// Replaces the file with `text`, written as given, as the editor saves
    /// a draft: the text must define this agent and pass
    /// [`super::AgentDefinition::validate_for_edit`], the file must still be
    /// in its agent directory for `cwd` and `home`, and `unchanged` must
    /// accept what the file holds now.
    pub(crate) fn save_text(
        &self,
        text: &str,
        cwd: &Path,
        home: Option<&Path>,
        unchanged: impl FnOnce(&str) -> bool,
    ) -> Result<(), AgentFileError> {
        let definition = parse_definition(&self.path, &self.id, text)
            .map_err(|error| AgentFileError::Invalid(error.to_string()))?;
        if definition.id.as_str() != self.id {
            return Err(AgentFileError::Invalid(format!(
                "the text defines agent '{}', not '{}'; rename the file to change an agent's id",
                definition.id, self.id
            )));
        }
        if let Some(problem) = definition.validate_for_edit() {
            return Err(AgentFileError::Invalid(problem));
        }
        self.authorize(cwd, home)?;
        replace_agent_file(&self.path, text, unchanged).map_err(AgentFileError::Save)
    }

    /// Deletes the file once it is still in its agent directory for `cwd`
    /// and `home`, and `unchanged` accepts what it holds now.
    pub(crate) fn delete(
        &self,
        cwd: &Path,
        home: Option<&Path>,
        unchanged: impl FnOnce(&str) -> bool,
    ) -> Result<(), AgentFileError> {
        self.authorize(cwd, home)?;
        remove_agent_file(&self.path, unchanged).map_err(AgentFileError::Save)
    }

    /// Checks the file against the discovery roots again: its directory may
    /// have changed since the catalog read it.
    fn authorize(&self, cwd: &Path, home: Option<&Path>) -> Result<(), AgentFileError> {
        authorize_existing_agent_file(self.origin, &self.path, cwd, home)
            .map(drop)
            .map_err(AgentFileError::Unsafe)
    }
}

#[cfg(test)]
#[path = "files_tests.rs"]
mod tests;
