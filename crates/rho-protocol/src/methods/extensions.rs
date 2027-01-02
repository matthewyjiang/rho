//! Review, approve and configure extensions on the daemon's machine. Listing reads
//! declarations without executing the extensions.

mod install;

pub use install::*;

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Read the user's extensions and, for a workspace, its project's too.
pub const EXTENSIONS_LIST: &str = "rho/extensions/list";
/// Approve the reviewed revision or revoke approval, then return a fresh
/// listing. Needs `answer`: an extension can run programs as the user.
pub const EXTENSIONS_SET_ENABLED: &str = "rho/extensions/setEnabled";
/// Set or reset one override, then return a fresh listing. Needs `answer`.
pub const EXTENSIONS_SET_SETTING: &str = "rho/extensions/setSetting";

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

/// Params of [`EXTENSIONS_SET_SETTING`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ExtensionsSetSettingParams {
    /// The workspace of the listing the user reviewed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// The listed [`ExtensionEntry::id`].
    pub id: String,
    /// The listed [`ExtensionSettings::revision`], not the approval revision.
    pub revision: String,
    /// The declared [`ExtensionSetting::name`].
    pub key: String,
    /// The override, or explicit `null` to reset. Omission is not a reset.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schemars(schema_with = "Option::<ExtensionSettingValue>::json_schema")]
    pub value: Option<ExtensionSettingValue>,
}

impl ExtensionsSetSettingParams {
    pub fn new(
        workspace: Option<PathBuf>,
        id: String,
        revision: String,
        key: String,
        value: Option<ExtensionSettingValue>,
    ) -> Self {
        Self {
            workspace,
            id,
            revision,
            key,
            value,
        }
    }
}

/// Result of [`EXTENSIONS_LIST`], [`EXTENSIONS_APPLY`], [`EXTENSIONS_SET_ENABLED`] and [`EXTENSIONS_SET_SETTING`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ExtensionsListResponse {
    /// Real project root for project installs, absent when only user scope exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<PathBuf>,
    pub entries: Vec<ExtensionEntry>,
}

impl ExtensionsListResponse {
    pub fn new(entries: Vec<ExtensionEntry>) -> Self {
        Self {
            project: None,
            entries,
        }
    }
}

/// One extension, including those whose declarations could not be read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ExtensionEntry {
    /// Scoped identifier, e.g. `user/rtk`, `project/rtk` or `built-in/gitea`.
    pub id: String,
    /// What to show people: the name its file gives, with the ID when another
    /// extension has that name. Use `id` for requests.
    pub display_name: String,
    pub origin: ExtensionOrigin,
    /// Source on the daemon's machine, if file-backed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// Present only for managed copies. Hand-installed extensions cannot be removed by RPC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<ExtensionInstall>,
    pub status: ExtensionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<ExtensionDefinition>,
    /// Parts of the extension this daemon does not support yet.
    pub pending: Vec<String>,
    /// Opaque token to send back to enable this revision. Absent if invalid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// Present for declared settings, unused overrides or settings errors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<ExtensionSettings>,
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
            install: None,
            definition: None,
            pending: Vec::new(),
            revision: None,
            settings: None,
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
    /// It ships with Rho, which alone updates it. It can only be turned off
    /// and on, and a user extension of the same name takes its place.
    BuiltIn,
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
    /// Checks the final command and can stop it or require human approval.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guard: bool,
    /// Git hosts whose pull requests Rho reads through the extension.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub git_hosts: Vec<String>,
    /// Variables of the user's login environment that its programs get.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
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
            guard: false,
            git_hosts: Vec::new(),
            env: Vec::new(),
        }
    }
}

/// One extension's settings, stored separately from the daemon configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ExtensionSettings {
    /// Override file on the daemon's machine.
    pub path: PathBuf,
    /// Opaque token to send back when changing a setting.
    pub revision: String,
    /// Settings in declaration order.
    pub fields: Vec<ExtensionSetting>,
    /// Names of undeclared overrides, retained but not editable.
    pub unused: Vec<String>,
    /// File problem that prevents editing any setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ExtensionSettings {
    pub fn new(path: PathBuf, revision: String, fields: Vec<ExtensionSetting>) -> Self {
        Self {
            path,
            revision,
            fields,
            unused: Vec::new(),
            error: None,
        }
    }
}

/// A declared setting and its saved override, if any.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ExtensionSetting {
    pub name: String,
    pub description: String,
    /// The default also determines the accepted value type.
    pub default: ExtensionSettingValue,
    /// Allowed strings, empty unless this is a constrained string setting.
    pub choices: Vec<String>,
    /// Valid explicit override. If both this and `error` are absent, use `default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<ExtensionSettingValue>,
    /// Invalid type or choice. There is no effective value; the user can reset it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ExtensionSetting {
    pub fn new(
        name: String,
        description: String,
        default: ExtensionSettingValue,
        choices: Vec<String>,
    ) -> Self {
        Self {
            name,
            description,
            default,
            choices,
            value: None,
            error: None,
        }
    }
}

/// A scalar declared or saved for an extension setting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
#[non_exhaustive]
pub enum ExtensionSettingValue {
    Bool(bool),
    Int(i64),
    String(String),
    /// A value from a newer daemon. Show the setting read-only: serializing
    /// a unit variant as null would silently turn it into a reset.
    #[serde(
        deserialize_with = "discard_unknown",
        serialize_with = "reject_unknown"
    )]
    #[schemars(with = "serde_json::Value", extend("x-rho-other" = true))]
    Unknown,
}

fn discard_unknown<'de, D: serde::Deserializer<'de>>(input: D) -> Result<(), D::Error> {
    serde::de::IgnoredAny::deserialize(input).map(|_| ())
}

fn reject_unknown<S: serde::Serializer>(_: S) -> Result<S::Ok, S::Error> {
    Err(serde::ser::Error::custom(
        "cannot send an unknown extension setting value",
    ))
}
