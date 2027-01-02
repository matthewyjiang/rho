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
    pub scope: HooksFileScope,
    pub status: HooksFileStatus,
    /// The hooks it defines, in file order, each with the
    /// [`super::HookStatus`] its file's status gives it: `active` when
    /// `loaded`, `untrusted` when `untrusted`, `disabled` when `disabled`.
    /// Empty when it is absent or could not be read or parsed.
    pub hooks: Vec<HookContract>,
    /// The project's file only: whether the asking client trusts the
    /// project, so a session it opens loads the file. Given whether or not
    /// the file exists, so a client can say whether a first project hook
    /// will run. Absent for the user's file, which always loads, and from a
    /// daemon before rho 3.10.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): require `trust` on a project's file and drop `HooksFileStatus::Untrusted`, so `status` says only what the file holds and `trust` whether it loads.
    ///
    /// A minor can only add an optional field, and clients already read
    /// `untrusted` from `status`, so both say it until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust: Option<HooksProjectTrust>,
    /// The entries of a `loaded` file that do not run because something in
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
            trust: None,
            missing: Vec::new(),
        }
    }

    /// This file, with the entries that do not run.
    pub fn with_missing(self, missing: Vec<MissingHook>) -> Self {
        Self { missing, ..self }
    }

    /// This file, a project's, loaded under `trust`.
    pub fn with_trust(self, trust: HooksProjectTrust) -> Self {
        Self {
            trust: Some(trust),
            ..self
        }
    }
}

/// Whether the asking client trusts a project, so a session it opens loads
/// the project's hooks file: its environment sets
/// `RHO_TRUST_PROJECT_HOOKS=1`, as [`HooksListParams::environment`] says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HooksProjectTrust {
    /// A session loads the file and runs its hooks.
    Trusted,
    /// A session skips the file; its hooks are listed `untrusted`.
    Untrusted,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Whose hooks file it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HooksFileScope {
    /// The user's, which always loads.
    User,
    /// The workspace's project's, which loads only when the client trusts
    /// the project.
    Project,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Whether a session would load a hooks file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum HooksFileStatus {
    /// No file is there.
    Absent,
    /// A session loads it and runs its hooks, but for those in
    /// [`HooksFile::missing`].
    Loaded,
    /// It parses and would load, but the file at `by` is `invalid`, so a
    /// session runs no hooks at all, this file's included. Only a daemon of
    /// an earlier minor sends it.
    ///
    /// NEXT_MAJOR(rho-protocol): remove HooksFileStatus::Disabled, which no daemon sends since one wrong hooks file stopped switching off the other.
    Disabled { by: PathBuf },
    /// The project's file, which a session skips because the client does
    /// not trust the project; `error` says why it could not be read or
    /// parsed, or else what is wrong in its first wrong entry, without the
    /// path [`HooksFile::path`] gives.
    Untrusted {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// A file a session would load could not be read or parsed; `error`
    /// says why, without the path [`HooksFile::path`] gives. A session runs
    /// none of its hooks.
    Invalid { error: String },
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
