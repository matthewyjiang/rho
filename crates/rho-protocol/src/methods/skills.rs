//! The skills a session would find, used or not, and the user's own, the
//! folders of `~/.rho/skills/` and `~/.agents/skills/`, changed one at a
//! time, for a settings screen. A person loads one with `$<name>` in a
//! prompt.
//!
//! Every method acts on the daemon's machine. The user's folders are in the
//! user's home whatever `RHO_HOME` says. No method writes any file of a
//! skill but its `SKILL.md`; a client reads the others with
//! [`super::FS_READ`]. Each request reads the skills again. A daemon that
//! predates these methods answers [`crate::ErrorCode::MethodNotFound`].

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ClientEnvironment, ConfigRevision, PluginScope};

/// List every skill a session in the params' workspace would find, those it
/// does not use included, each with why.
pub const SKILLS_LIST: &str = "rho/skills/list";
/// Read the `SKILL.md` of one skill [`SKILLS_LIST`] lists, and the names of
/// its other files, with the revision [`SKILLS_FILE_SET`] and
/// [`SKILLS_DELETE`] send back.
pub const SKILLS_FILE_GET: &str = "rho/skills/file/get";
/// Add one of the user's own skills, or replace the `SKILL.md` of one whose
/// [`SkillInfo::access`] is [`SkillAccess::Editable`]. Needs capability
/// `answer`, since a skill tells every later session what to do.
pub const SKILLS_FILE_SET: &str = "rho/skills/file/set";
/// Delete one of the user's own skills for good: its folder with every file
/// in it, or, for a linked one, only the link. A folder that a link of
/// another of the user's skills ends in is refused. The request is the
/// confirmation, so a client asks its user first. Needs capability
/// `answer`.
pub const SKILLS_DELETE: &str = "rho/skills/delete";

/// Params of [`SKILLS_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SkillsListParams {
    /// The absolute path of a directory a session would open in, whose
    /// project's skills are listed with the user's. Absent, the daemon
    /// user's home directory, which has no project's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// The asking client's environment, whose `RHO_TRUST_PROJECT_PLUGINS`
    /// decides whether the project's plugins' skills are found, as for a
    /// session that client opens. Absent, they are not. A project's own
    /// skills need no trust.
    #[serde(default, skip_serializing_if = "ClientEnvironment::is_empty")]
    pub environment: ClientEnvironment,
}

impl SkillsListParams {
    /// Builds it from each of its fields.
    pub fn new(workspace: Option<PathBuf>, environment: ClientEnvironment) -> Self {
        Self {
            workspace,
            environment,
        }
    }
}

/// Result of [`SKILLS_LIST`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SkillsListResponse {
    /// Highest precedence first: built-in, `~/.rho/skills`,
    /// `~/.agents/skills`, the project's from the nearest folder up, the
    /// project's plugins', the user's plugins'; by folder name within each.
    /// No two have the same `source` and `name`.
    pub skills: Vec<SkillInfo>,
}

impl SkillsListResponse {
    /// Builds it from each of its fields.
    pub fn new(skills: Vec<SkillInfo>) -> Self {
        Self { skills }
    }
}

/// One skill, used or not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SkillInfo {
    /// What follows `$` in a prompt. For a skipped one, its folder's name.
    pub name: String,
    /// What its `SKILL.md` says it is for; absent for a skipped one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Where it comes from.
    pub source: SkillSource,
    /// Its `SKILL.md`, for showing; absent for a built-in one, which rho
    /// embeds, and for one whose path is not Unicode. A link there is not
    /// resolved. A skipped one may have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// Where the link leads, for showing; present whenever its folder or its
    /// `SKILL.md` is one. Characters that are not Unicode are replaced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<PathBuf>,
    /// How many files its folder holds, `SKILL.md` and those in folders
    /// below included, which is what [`SKILLS_DELETE`] would delete. Present
    /// only for a [`SkillSource::User`] one whose folder is no link and whose
    /// files can all be listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<u64>,
    /// Whether [`SKILLS_FILE_SET`] may change it.
    pub access: SkillAccess,
    /// Whether the model may load it itself; false when its `SKILL.md` says
    /// `disable-model-invocation`, so only a person can. Absent for a
    /// skipped one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_invocation: Option<bool>,
    /// Whether a session uses it.
    pub status: SkillStatus,
}

impl SkillInfo {
    /// Builds it from each of its fields.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        name: String,
        description: Option<String>,
        source: SkillSource,
        path: Option<PathBuf>,
        link: Option<PathBuf>,
        files: Option<u64>,
        access: SkillAccess,
        model_invocation: Option<bool>,
        status: SkillStatus,
    ) -> Self {
        Self {
            name,
            description,
            source,
            path,
            link,
            files,
            access,
            model_invocation,
            status,
        }
    }
}

/// Where a listed skill comes from. With the skill's name it names one
/// entry of [`SkillsListResponse::skills`]; send it back as listed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SkillSource {
    /// Ships with rho. Nothing overrides it.
    BuiltIn,
    /// One of the user's own, in one of the two user folders.
    User { folder: SkillFolder },
    /// The workspace's project's.
    Project {
        /// The `.agents/skills` it is in; a project has one for each
        /// directory from the workspace up to the repository's root.
        directory: PathBuf,
    },
    /// An enabled plugin's.
    Plugin {
        /// The plugin's name.
        plugin: String,
        /// Whose plugins root the plugin is in.
        scope: PluginScope,
        /// The skill's folder in the plugin's `skills`, which may differ
        /// from the skill's name when it is a link.
        directory: String,
    },
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A folder of the user's own skills.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SkillFolder {
    /// `~/.rho/skills`, which only rho reads.
    Rho,
    /// `~/.agents/skills`, shared with other agents.
    Agents,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it, and refuse it with
    /// [`crate::ErrorCode::InvalidParams`].
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Whether a client may change a listed skill's `SKILL.md`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SkillAccess {
    /// A [`SkillSource::User`] skill whose folder and `SKILL.md` are no
    /// links, whose folder's name can be a skill's, and whose text
    /// [`SKILLS_FILE_GET`] gives: [`SKILLS_FILE_SET`].
    Editable,
    /// Any other. [`SKILLS_DELETE`] still deletes a
    /// [`SkillSource::User`] one.
    ReadOnly,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Whether a session uses a listed skill.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SkillStatus {
    /// `$<name>` loads it.
    Used,
    /// Another skill of the same name wins over it.
    Overridden { by: SkillOverride },
    /// rho cannot use it; `message` says why, for people.
    Skipped { message: String },
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// The skill that wins over an overridden one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SkillOverride {
    pub source: SkillSource,
    /// Its [`SkillInfo::path`]; absent for a built-in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

impl SkillOverride {
    /// Builds it from each of its fields.
    pub fn new(source: SkillSource, path: Option<PathBuf>) -> Self {
        Self { source, path }
    }
}

/// Params of [`SKILLS_FILE_GET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SkillsFileGetParams {
    /// The skill's [`SkillInfo::source`].
    pub source: SkillSource,
    /// The skill's [`SkillInfo::name`]. One [`SKILLS_LIST`] would not list
    /// with this `source`, `workspace` and `environment` is refused with
    /// [`crate::ErrorCode::InvalidParams`].
    pub name: String,
    /// As for [`SkillsListParams::workspace`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// As for [`SkillsListParams::environment`].
    #[serde(default, skip_serializing_if = "ClientEnvironment::is_empty")]
    pub environment: ClientEnvironment,
}

impl SkillsFileGetParams {
    /// Builds it from each of its fields.
    pub fn new(
        source: SkillSource,
        name: String,
        workspace: Option<PathBuf>,
        environment: ClientEnvironment,
    ) -> Self {
        Self {
            source,
            name,
            workspace,
            environment,
        }
    }
}

/// Result of [`SKILLS_FILE_GET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SkillsFileGetResponse {
    /// As [`SkillInfo::path`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// The whole `SKILL.md`, frontmatter included; absent when there is none
    /// that can be read as UTF-8 text. Such a skill can still be deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Send it to change or delete the skill.
    pub revision: ConfigRevision,
    /// The other files of its folder and of the folders below, in path
    /// order. A link is listed as itself and never followed.
    pub files: Vec<SkillFile>,
}

impl SkillsFileGetResponse {
    /// Builds it from each of its fields.
    pub fn new(
        path: Option<PathBuf>,
        text: Option<String>,
        revision: ConfigRevision,
        files: Vec<SkillFile>,
    ) -> Self {
        Self {
            path,
            text,
            revision,
            files,
        }
    }
}

/// A file of a skill's folder other than its `SKILL.md`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SkillFile {
    /// Its path from the skill's folder, with `/` between names on every
    /// platform.
    pub path: String,
    /// Its size in bytes; a link's own, not its target's.
    pub size: u64,
}

impl SkillFile {
    /// Builds it from each of its fields.
    pub fn new(path: String, size: u64) -> Self {
        Self { path, size }
    }
}

/// Params of [`SKILLS_FILE_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SkillsFileSetParams {
    /// The user folder the skill is in, or is added to.
    pub folder: SkillFolder,
    /// The skill's name, which is its folder's and the one `text` gives it.
    pub name: String,
    /// The skill's revision when read; only its `SKILL.md` is compared, and
    /// a stale one is refused with [`crate::ErrorCode::ConfigConflict`].
    /// Absent adds a skill, refused with
    /// [`crate::ErrorCode::InvalidParams`] when either user folder has one
    /// of the name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<ConfigRevision>,
    /// The whole new `SKILL.md`, written as sent. Text a session would skip
    /// is refused with [`crate::ErrorCode::InvalidParams`] and the reason.
    pub text: String,
}

impl SkillsFileSetParams {
    /// Builds it from each of its fields.
    pub fn new(
        folder: SkillFolder,
        name: String,
        revision: Option<ConfigRevision>,
        text: String,
    ) -> Self {
        Self {
            folder,
            name,
            revision,
            text,
        }
    }
}

/// Result of [`SKILLS_FILE_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SkillsFileSetResponse {
    /// The skill's `SKILL.md`, for showing.
    pub path: PathBuf,
    /// The skill's revision with the new text. For an edit, it stands for
    /// the other files as the params' revision did, so a
    /// [`SKILLS_DELETE`] with it still refuses one changed since that read.
    pub revision: ConfigRevision,
}

impl SkillsFileSetResponse {
    /// Builds it from each of its fields.
    pub fn new(path: PathBuf, revision: ConfigRevision) -> Self {
        Self { path, revision }
    }
}

/// Params of [`SKILLS_DELETE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SkillsDeleteParams {
    /// The user folder the skill is in.
    pub folder: SkillFolder,
    /// The skill's [`SkillInfo::name`]: the name of an entry of the folder,
    /// never a path.
    pub name: String,
    /// The skill's revision when read. When its `SKILL.md`, the list of its
    /// files, or any file's size or modification time has changed since, or
    /// where its link leads, it is refused with
    /// [`crate::ErrorCode::ConfigConflict`] and nothing is deleted.
    pub revision: ConfigRevision,
}

impl SkillsDeleteParams {
    /// Builds it from each of its fields.
    pub fn new(folder: SkillFolder, name: String, revision: ConfigRevision) -> Self {
        Self {
            folder,
            name,
            revision,
        }
    }
}

/// Result of [`SKILLS_DELETE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SkillsDeleteResponse {}

impl SkillsDeleteResponse {
    /// Builds it; it has no fields.
    pub fn new() -> Self {
        Self {}
    }
}
