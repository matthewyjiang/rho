//! The daemon user's per-model prompts, the files of
//! `~/.rho/model-prompts/`, listed and changed one at a time, for a settings
//! screen. Each adds to or replaces rho's own instructions in the sessions
//! of one model.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::ConfigRevision;

/// List the daemon user's per-model prompts: every `.md` file of
/// `~/.rho/model-prompts/`, broken ones included, each with whether its
/// model's sessions use it. The folder is in the user's home whatever
/// `RHO_HOME` says. A daemon that predates it answers
/// [`crate::ErrorCode::MethodNotFound`].
pub const MODEL_PROMPTS_LIST: &str = "rho/model_prompts/list";
/// Add or edit one per-model prompt file; the daemon writes its
/// frontmatter. Needs capability `answer`, since the text joins the system
/// prompt of the model's later sessions. A daemon that predates it answers
/// [`crate::ErrorCode::MethodNotFound`].
pub const MODEL_PROMPTS_FILE_SET: &str = "rho/model_prompts/file/set";
/// Delete one per-model prompt file. Needs capability `answer`. A daemon
/// that predates it answers [`crate::ErrorCode::MethodNotFound`].
pub const MODEL_PROMPTS_FILE_DELETE: &str = "rho/model_prompts/file/delete";

/// Params of [`MODEL_PROMPTS_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ModelPromptsListParams {}

impl ModelPromptsListParams {
    /// Builds it; it has no fields.
    pub fn new() -> Self {
        Self {}
    }
}

/// Result of [`MODEL_PROMPTS_LIST`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ModelPromptsListResponse {
    /// The folder of the files on the daemon's machine, which may not exist
    /// yet. A link there is not resolved.
    pub directory: PathBuf,
    /// The files in file name order.
    pub prompts: Vec<ModelPrompt>,
}

impl ModelPromptsListResponse {
    /// Builds it from each of its fields.
    pub fn new(directory: PathBuf, prompts: Vec<ModelPrompt>) -> Self {
        Self { directory, prompts }
    }
}

/// One per-model prompt file, used or not.
///
/// `provider` and `model` are present exactly when the file names a model:
/// when both can be read from its frontmatter, even if the rest is wrong.
/// So an invalid prompt that has them keeps its model's sessions from
/// starting, and one that lacks them affects no session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ModelPrompt {
    /// The file's name in [`ModelPromptsListResponse::directory`], which
    /// names it to [`MODEL_PROMPTS_FILE_SET`] and
    /// [`MODEL_PROMPTS_FILE_DELETE`].
    pub file: String,
    /// The file's whole path, for showing.
    pub path: PathBuf,
    /// Send it to change the file. Any byte of the file changes it.
    pub revision: ConfigRevision,
    /// The provider of the model the file names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The id of the model the file names, as its provider spells it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// How the prompt joins rho's own; absent when it cannot be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ModelPromptMode>,
    /// The prompt without its frontmatter; the whole file when the
    /// frontmatter cannot be told apart from it; absent when the file could
    /// not be read as UTF-8 text, which its status then says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Whether the model's sessions use it.
    pub status: ModelPromptStatus,
}

impl ModelPrompt {
    /// Builds one that names no model and holds no text; set the other
    /// fields on it.
    pub fn new(
        file: String,
        path: PathBuf,
        revision: ConfigRevision,
        status: ModelPromptStatus,
    ) -> Self {
        Self {
            file,
            path,
            revision,
            provider: None,
            model: None,
            mode: None,
            text: None,
            status,
        }
    }
}

/// How a per-model prompt joins rho's own instructions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ModelPromptMode {
    /// After them.
    Append,
    /// In their place.
    Replace,
    /// A value a newer peer sends that this crate does not know. A daemon
    /// never sends it, and refuses to write it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Whether the sessions of its model use a listed per-model prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ModelPromptStatus {
    /// They do: it is valid, and the only file that names the model.
    Used,
    /// None can; `message` says why, for people.
    Invalid { message: String },
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`MODEL_PROMPTS_FILE_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ModelPromptsFileSetParams {
    /// The file to edit; absent adds one, named after the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<ModelPromptFile>,
    /// The model's provider, such as `openai-codex`. With `model`, it must
    /// be what an edited file that is valid says already; an invalid one
    /// may be given another model. A model another file names is refused
    /// with [`crate::ErrorCode::InvalidParams`].
    pub provider: String,
    /// The model's id, as its provider spells it, never an alias.
    pub model: String,
    /// How the prompt joins rho's own.
    pub mode: ModelPromptMode,
    /// The prompt, without frontmatter. One that is empty or only
    /// whitespace is refused with [`crate::ErrorCode::InvalidParams`].
    pub text: String,
}

impl ModelPromptsFileSetParams {
    /// Builds it from each of its fields.
    pub fn new(
        replaces: Option<ModelPromptFile>,
        provider: String,
        model: String,
        mode: ModelPromptMode,
        text: String,
    ) -> Self {
        Self {
            replaces,
            provider,
            model,
            mode,
            text,
        }
    }
}

/// One per-model prompt file as a client read it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ModelPromptFile {
    /// Its name in [`ModelPromptsListResponse::directory`], never a path.
    pub file: String,
    /// Its revision when read. A stale one is refused with
    /// [`crate::ErrorCode::ConfigConflict`].
    pub revision: ConfigRevision,
}

impl ModelPromptFile {
    /// Builds it from each of its fields.
    pub fn new(file: String, revision: ConfigRevision) -> Self {
        Self { file, revision }
    }
}

/// Result of [`MODEL_PROMPTS_FILE_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ModelPromptsFileSetResponse {
    /// The file's name.
    pub file: String,
    /// The file's revision with the new prompt.
    pub revision: ConfigRevision,
}

impl ModelPromptsFileSetResponse {
    /// Builds it from each of its fields.
    pub fn new(file: String, revision: ConfigRevision) -> Self {
        Self { file, revision }
    }
}

/// Params of [`MODEL_PROMPTS_FILE_DELETE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ModelPromptsFileDeleteParams {
    /// The file's name in [`ModelPromptsListResponse::directory`], never a
    /// path. Deleting a link leaves its target.
    pub file: String,
    /// Its revision when read. A stale one is refused with
    /// [`crate::ErrorCode::ConfigConflict`].
    pub revision: ConfigRevision,
}

impl ModelPromptsFileDeleteParams {
    /// Builds it from each of its fields.
    pub fn new(file: String, revision: ConfigRevision) -> Self {
        Self { file, revision }
    }
}

/// Result of [`MODEL_PROMPTS_FILE_DELETE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ModelPromptsFileDeleteResponse {}

impl ModelPromptsFileDeleteResponse {
    /// Builds it; it has no fields.
    pub fn new() -> Self {
        Self {}
    }
}
