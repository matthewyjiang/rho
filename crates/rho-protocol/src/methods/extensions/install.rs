//! Review a managed copy before adding, updating or removing it on the daemon's machine.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ExtensionDefinition, ExtensionOrigin};

/// Resolve a source or inspect a managed copy without changing the installation.
/// Needs `answer`: even a preview can fetch a repository or read local files.
pub const EXTENSIONS_PREPARE: &str = "rho/extensions/prepare";
/// Apply the reviewed change and return a fresh listing. Needs `answer`.
/// Adding an extension does not enable it.
pub const EXTENSIONS_APPLY: &str = "rho/extensions/apply";

/// Provenance of a managed copy, not a grant to run it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ExtensionInstall {
    /// Canonical local path or credential-free repository URL.
    pub source: String,
    /// Selector within the repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Requested Git ref, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    /// Resolved commit for a Git source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The current script is not the one added from this source.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub script_changed: bool,
}

impl ExtensionInstall {
    pub fn new(
        source: String,
        path: Option<String>,
        git_ref: Option<String>,
        commit: Option<String>,
    ) -> Self {
        Self {
            source,
            path,
            git_ref,
            commit,
            script_changed: false,
        }
    }
}

/// A requested change, resolved on the daemon's machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ExtensionAction {
    Add {
        /// Local path, extension name, repository shorthand or Git URL.
        source: String,
        /// Selector within the repository, including a name returned by `select`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        git_ref: Option<String>,
        origin: ExtensionOrigin,
    },
    /// Check the installed copy against its recorded source, preserving its ref.
    Update { id: String },
    Remove {
        /// Scoped identifier of a managed entry in the listing.
        id: String,
    },
    /// An action from a newer client. Do not apply it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`EXTENSIONS_PREPARE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ExtensionsPrepareParams {
    /// Absolute directory on the daemon's machine for project scope and relative sources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    pub action: ExtensionAction,
}

impl ExtensionsPrepareParams {
    pub fn new(workspace: Option<PathBuf>, action: ExtensionAction) -> Self {
        Self { workspace, action }
    }
}

/// Result of [`EXTENSIONS_PREPARE`]. Only a review can be confirmed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ExtensionsPrepareResponse {
    /// Prepare again with the chosen name in the add action's `path`.
    Select {
        names: Vec<String>,
    },
    /// The entire package matches. No change or confirmation is needed.
    Unchanged {
        id: String,
    },
    /// Local edits must be kept. Do not offer to confirm or overwrite them.
    Edited {
        id: String,
        path: PathBuf,
    },
    Review {
        preview: Box<ExtensionReview>,
    },
    /// A result from a newer daemon.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// The old side of a reviewed update. Compare its permissions first. Only
/// an enabled copy receives approval for the new script on confirmation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ExtensionUpdate {
    pub previous: ExtensionDefinition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare_url: Option<String>,
    pub enabled: bool,
    pub script_changed: bool,
}

impl ExtensionUpdate {
    pub fn new(
        previous: ExtensionDefinition,
        previous_commit: Option<String>,
        compare_url: Option<String>,
        enabled: bool,
        script_changed: bool,
    ) -> Self {
        Self {
            previous,
            previous_commit,
            compare_url,
            enabled,
            script_changed,
        }
    }
}

/// The exact copy and destination to show before asking for confirmation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ExtensionReview {
    pub id: String,
    pub destination: PathBuf,
    pub install: ExtensionInstall,
    pub definition: ExtensionDefinition,
    /// Opaque token for [`EXTENSIONS_APPLY`], not an approval revision.
    pub revision: String,
    /// Present only for an update. Never confirm an update without this comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<ExtensionUpdate>,
    /// Settings file left in place on removal, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_path: Option<PathBuf>,
}

impl ExtensionReview {
    pub fn new(
        id: String,
        destination: PathBuf,
        install: ExtensionInstall,
        definition: ExtensionDefinition,
        revision: String,
    ) -> Self {
        Self {
            id,
            destination,
            install,
            definition,
            revision,
            update: None,
            settings_path: None,
        }
    }
}

/// Params of [`EXTENSIONS_APPLY`]. If the review is stale, prepare and confirm again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ExtensionsApplyParams {
    /// The exact request that produced the confirmed review.
    pub request: ExtensionsPrepareParams,
    pub revision: String,
}

impl ExtensionsApplyParams {
    pub fn new(request: ExtensionsPrepareParams, revision: String) -> Self {
        Self { request, revision }
    }
}
