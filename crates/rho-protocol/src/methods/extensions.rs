//! Review and approve extensions on the daemon's machine. Listing reads
//! declarations without executing the extensions.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Read the user's extensions and, for a workspace, its project's too.
pub const EXTENSIONS_LIST: &str = "rho/extensions/list";
/// Approve the reviewed revision or revoke approval, then return a fresh
/// listing. Needs `answer`: an extension can run programs as the user.
pub const EXTENSIONS_SET_ENABLED: &str = "rho/extensions/setEnabled";

/// Params of [`EXTENSIONS_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ExtensionsListParams {
    /// Absolute directory on the daemon's machine. Omit for user extensions only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

impl ExtensionsListParams {
    pub fn new(workspace: Option<PathBuf>) -> Self {
        Self { workspace }
    }
}

/// Params of [`EXTENSIONS_SET_ENABLED`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ExtensionsSetEnabledParams {
    /// The workspace of the listing the user reviewed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// The listed [`ExtensionEntry::id`].
    pub id: String,
    pub enabled: bool,
    /// Required to enable. A changed revision needs another review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

impl ExtensionsSetEnabledParams {
    /// Approve only the exact revision the user saw.
    pub fn enable(workspace: Option<PathBuf>, id: String, revision: String) -> Self {
        Self {
            workspace,
            id,
            enabled: true,
            revision: Some(revision),
        }
    }

    /// Revoke approval even if the extension no longer parses.
    pub fn disable(workspace: Option<PathBuf>, id: String) -> Self {
        Self {
            workspace,
            id,
            enabled: false,
            revision: None,
        }
    }
}

/// Result of [`EXTENSIONS_LIST`] and [`EXTENSIONS_SET_ENABLED`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ExtensionsListResponse {
    pub entries: Vec<ExtensionEntry>,
}

impl ExtensionsListResponse {
    pub fn new(entries: Vec<ExtensionEntry>) -> Self {
        Self { entries }
    }
}

/// One extension, including those whose declarations could not be read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ExtensionEntry {
    /// Scoped identifier, e.g. `user/rtk` or `project/rtk`.
    pub id: String,
    /// Shortest name that identifies this entry in the inventory. Use `id` for requests.
    pub display_name: String,
    pub origin: ExtensionOrigin,
    /// Source on the daemon's machine, if file-backed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    pub status: ExtensionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<ExtensionDefinition>,
    /// Parts of the extension this daemon does not support yet.
    pub pending: Vec<String>,
    /// Opaque token to send back to enable this revision. Absent if invalid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

impl ExtensionEntry {
    pub fn new(
        id: String,
        display_name: String,
        origin: ExtensionOrigin,
        status: ExtensionStatus,
    ) -> Self {
        Self {
            id,
            display_name,
            origin,
            status,
            path: None,
            definition: None,
            pending: Vec::new(),
            revision: None,
        }
    }
}

/// Where the daemon found the extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ExtensionOrigin {
    User,
    Project,
    /// An origin from a newer daemon.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Only [`Self::Enabled`] means the current revision is approved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ExtensionStatus {
    Disabled,
    Enabled,
    /// The saved approval cannot establish which code was reviewed.
    NeedsApproval,
    /// Code changed and the prior approval did not record permissions.
    Changed,
    /// Code changed but the declared permissions did not.
    CodeChanged,
    /// Permissions as previously approved. The current ones are in the definition.
    PermissionsChanged {
        runs: Vec<String>,
        writes: Vec<String>,
    },
    Invalid {
        error: String,
        /// Whether there is a prior approval the user can revoke.
        has_grant: bool,
    },
    /// A status from a newer daemon.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Metadata and permissions declared by the current revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ExtensionDefinition {
    pub name: String,
    pub description: String,
    pub version: String,
    pub api: String,
    /// Programs the extension may run as the user.
    pub runs: Vec<String>,
    /// Folders the extension may write logs to.
    pub writes: Vec<String>,
}

impl ExtensionDefinition {
    pub fn new(
        name: String,
        description: String,
        version: String,
        api: String,
        runs: Vec<String>,
        writes: Vec<String>,
    ) -> Self {
        Self {
            name,
            description,
            version,
            api,
            runs,
            writes,
        }
    }
}
