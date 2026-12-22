//! The daemon user's global prompt templates, the files of
//! `~/.rho/prompts/`, listed and changed one at a time, for a settings
//! screen. A session expands each with `/prompt:<name>`.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::ConfigRevision;

/// List the daemon user's global prompt templates: the `.md` and `.txt`
/// files of `~/.rho/prompts/`, those rho skips included, and the
/// `[prompt_templates]` of `config.toml`, each with whether a session uses
/// it. The folder is in the user's home whatever `RHO_HOME` says. A daemon
/// that predates it answers [`crate::ErrorCode::MethodNotFound`].
pub const PROMPT_TEMPLATES_LIST: &str = "rho/prompt_templates/list";
/// Add, edit or rename one global prompt template file. Needs capability
/// `answer`, since a person sends the template's text as their own prompt.
/// A daemon that predates it answers [`crate::ErrorCode::MethodNotFound`].
pub const PROMPT_TEMPLATES_FILE_SET: &str = "rho/prompt_templates/file/set";
/// Delete one global prompt template file. Needs capability `answer`. A
/// daemon that predates it answers [`crate::ErrorCode::MethodNotFound`].
pub const PROMPT_TEMPLATES_FILE_DELETE: &str = "rho/prompt_templates/file/delete";

/// Params of [`PROMPT_TEMPLATES_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PromptTemplatesListParams {
    /// The absolute path of a directory a session would open in. The
    /// statuses then say what a new session there would use, so a project's
    /// template may override a global one. Absent, no project counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

impl PromptTemplatesListParams {
    /// Builds it from each of its fields.
    pub fn new(workspace: Option<PathBuf>) -> Self {
        Self { workspace }
    }
}

/// Result of [`PROMPT_TEMPLATES_LIST`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PromptTemplatesListResponse {
    /// The folder of the global files on the daemon's machine, which may not
    /// exist yet. A link there is not resolved.
    pub directory: PathBuf,
    /// The global files in file name order, then `config.toml`'s templates
    /// in name order. A project's are not listed.
    pub templates: Vec<PromptTemplate>,
}

impl PromptTemplatesListResponse {
    /// Builds it from each of its fields.
    pub fn new(directory: PathBuf, templates: Vec<PromptTemplate>) -> Self {
        Self {
            directory,
            templates,
        }
    }
}

/// One global prompt template, used or not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PromptTemplate {
    /// What follows `/prompt:`. For a file, its name without the extension,
    /// which may be one rho skips the file for.
    pub name: String,
    /// The template's whole text, as the file holds it; absent when the file
    /// could not be read as UTF-8 text, which its status then says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Where it comes from.
    pub source: PromptTemplateSource,
    /// Whether a session uses it.
    pub status: PromptTemplateStatus,
}

impl PromptTemplate {
    /// Builds it from each of its fields.
    pub fn new(
        name: String,
        text: Option<String>,
        source: PromptTemplateSource,
        status: PromptTemplateStatus,
    ) -> Self {
        Self {
            name,
            text,
            source,
            status,
        }
    }
}

/// Where a listed prompt template comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum PromptTemplateSource {
    /// A file of the global folder.
    File {
        /// The file's name in [`PromptTemplatesListResponse::directory`],
        /// which names it to [`PROMPT_TEMPLATES_FILE_SET`] and
        /// [`PROMPT_TEMPLATES_FILE_DELETE`].
        file: String,
        /// The file's whole path, for showing.
        path: PathBuf,
        /// Send it to change the file. Any byte of the file changes it.
        revision: ConfigRevision,
    },
    /// `config.toml`'s `[prompt_templates]`, which these methods do not
    /// change.
    Config,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Whether a session uses a listed prompt template.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum PromptTemplateStatus {
    /// `/prompt:<name>` expands it.
    Used,
    /// Another template of the same name, ignoring case, wins over it.
    Overridden { by: PromptTemplateOverride },
    /// rho cannot use the file; `message` says why, for people.
    Skipped { message: String },
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// The template that wins over an overridden one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum PromptTemplateOverride {
    /// `config.toml`'s.
    Config,
    /// The workspace's project's, in the file at `path`.
    Project { path: PathBuf },
    /// Another file of the global folder, by its name there.
    File { file: String },
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`PROMPT_TEMPLATES_FILE_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PromptTemplatesFileSetParams {
    /// The file to edit; absent adds `<name>.md`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<PromptTemplateFile>,
    /// The template's name: letters, numbers, `-` and `_`, not a built-in
    /// command's. One another global file has, ignoring case, is refused
    /// with [`crate::ErrorCode::InvalidParams`]. When it differs from the
    /// edited file's, the file is renamed, keeping its extension.
    pub name: String,
    /// The file's new text, written as sent. One that is empty or only
    /// whitespace is refused with [`crate::ErrorCode::InvalidParams`].
    pub text: String,
}

impl PromptTemplatesFileSetParams {
    /// Builds it from each of its fields.
    pub fn new(replaces: Option<PromptTemplateFile>, name: String, text: String) -> Self {
        Self {
            replaces,
            name,
            text,
        }
    }
}

/// One global prompt template file as a client read it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PromptTemplateFile {
    /// Its name in [`PromptTemplatesListResponse::directory`], never a path.
    pub file: String,
    /// Its revision when read. A stale one is refused with
    /// [`crate::ErrorCode::ConfigConflict`].
    pub revision: ConfigRevision,
}

impl PromptTemplateFile {
    /// Builds it from each of its fields.
    pub fn new(file: String, revision: ConfigRevision) -> Self {
        Self { file, revision }
    }
}

/// Result of [`PROMPT_TEMPLATES_FILE_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PromptTemplatesFileSetResponse {
    /// The file's name now.
    pub file: String,
    /// The file's revision with the new text.
    pub revision: ConfigRevision,
}

impl PromptTemplatesFileSetResponse {
    /// Builds it from each of its fields.
    pub fn new(file: String, revision: ConfigRevision) -> Self {
        Self { file, revision }
    }
}

/// Params of [`PROMPT_TEMPLATES_FILE_DELETE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PromptTemplatesFileDeleteParams {
    /// The file's name in [`PromptTemplatesListResponse::directory`], never
    /// a path. Deleting a link leaves its target.
    pub file: String,
    /// Its revision when read. A stale one is refused with
    /// [`crate::ErrorCode::ConfigConflict`].
    pub revision: ConfigRevision,
}

impl PromptTemplatesFileDeleteParams {
    /// Builds it from each of its fields.
    pub fn new(file: String, revision: ConfigRevision) -> Self {
        Self { file, revision }
    }
}

/// Result of [`PROMPT_TEMPLATES_FILE_DELETE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PromptTemplatesFileDeleteResponse {}

impl PromptTemplatesFileDeleteResponse {
    /// Builds it; it has no fields.
    pub fn new() -> Self {
        Self {}
    }
}
