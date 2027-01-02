//! The hooks the daemon's hooks files define, read without a session.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ClientEnvironment, HookContract, MissingHook};

/// List the hooks files a session would load and the hooks they define,
/// without loading a session or running a hook: the user's
/// `~/.rho/hooks.toml` and, given a workspace, its project's
/// `.rho/hooks.toml`. A file that cannot be read or parsed is listed with
/// its error. Each request reads the files again; what hooks did is per
/// session, in [`super::SessionReport::Hooks`]. A daemon that predates it
/// answers [`crate::ErrorCode::MethodNotFound`].
pub const HOOKS_LIST: &str = "rho/hooks/list";

/// Params of [`HOOKS_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HooksListParams {
    /// The directory a session would open in, whose project's hooks file
    /// to list. Absent, only the user's is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// The asking client's environment, whose `RHO_TRUST_PROJECT_HOOKS`
    /// decides whether the project's hooks file loads, as for a session that
    /// client opens. Without it, the daemon's setting decides for a client
    /// that knows it ([`super::HelloParams::hooks_setting`]), and the file
    /// does not load for any other.
    #[serde(default, skip_serializing_if = "ClientEnvironment::is_empty")]
    pub environment: ClientEnvironment,
}

impl HooksListParams {
    /// Builds it from each of its fields.
    pub fn new(workspace: Option<PathBuf>, environment: ClientEnvironment) -> Self {
        Self {
            workspace,
            environment,
        }
    }
}

/// Result of [`HOOKS_LIST`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HooksListResponse {
    /// The user's hooks file, then the project's when the params name a
    /// workspace, each listed whether or not it exists. Their hooks run in
    /// this order.
    pub files: Vec<HooksFile>,
}

impl HooksListResponse {
    /// Builds it from each of its fields.
    pub fn new(files: Vec<HooksFile>) -> Self {
        Self { files }
    }
}

/// One hooks file and the hooks it defines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HooksFile {
    pub path: PathBuf,
    #[serde(flatten)]
    pub scope: HooksFileScope,
    pub status: HooksFileStatus,
    /// The hooks it defines, in file order, each with the
    /// [`super::HookStatus`] it has in a session: `untrusted` in a project's
    /// file the client does not trust, else `active` or `off`. Empty when the
    /// file is absent or could not be read or parsed.
    pub hooks: Vec<HookContract>,
    /// The entries of a `valid` file that do not run because something in
    /// them is wrong, in file order; `hooks` lists the others.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<MissingHook>,
}

impl HooksFile {
    /// Builds it from each of its fields.
    pub fn new(
        path: PathBuf,
        scope: HooksFileScope,
        status: HooksFileStatus,
        hooks: Vec<HookContract>,
    ) -> Self {
        Self {
            path,
            scope,
            status,
            hooks,
            missing: Vec::new(),
        }
    }

    /// This file, with the entries that do not run.
    pub fn with_missing(self, missing: Vec<MissingHook>) -> Self {
        Self { missing, ..self }
    }
}

/// Whether the asking client trusts a project, so a session it opens loads
/// the project's hooks file: its environment sets
/// `RHO_TRUST_PROJECT_HOOKS=1`, as [`HooksListParams::environment`] says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HooksProjectTrust {
    /// A session loads the file and runs its hooks, when it is `valid`.
    Trusted,
    /// A session skips the file; its hooks are listed `untrusted`.
    Untrusted,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Whose hooks file it is, which decides whether a session loads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "scope", rename_all = "snake_case")]
#[non_exhaustive]
pub enum HooksFileScope {
    /// The user's, which always loads.
    User,
    /// The workspace's project's, which loads only when the client trusts
    /// the project. `trust` is given whether or not the file exists, so a
    /// client can say whether a first project hook will run.
    Project { trust: HooksProjectTrust },
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl HooksFileScope {
    /// Whether a session loads a file of this scope.
    pub fn loads(self) -> bool {
        match self {
            Self::User => true,
            Self::Project { trust } => trust == HooksProjectTrust::Trusted,
            Self::Unknown => false,
        }
    }
}

/// What a hooks file holds; [`HooksFile::scope`] says whether a session
/// loads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum HooksFileStatus {
    /// No file is there.
    Absent,
    /// Hooks, but for those in [`HooksFile::missing`].
    Valid,
    /// It could not be read or parsed; `error` says why, without the path
    /// [`HooksFile::path`] gives. A session runs none of its hooks.
    Invalid { error: String },
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
