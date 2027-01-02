//! The daemon's setting that trusts projects' hooks, changed:
//! `rho/hooks/trust/set`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Save whether sessions trust projects' hooks: the agent setting
/// `behavior.trust_project_hooks`, unset until the first call, which
/// [`super::CONFIG_GET`] reads and [`super::CONFIG_SET`] refuses to change.
/// Needs capability `answer`: a trusted project's hooks run commands as the
/// user. A daemon that predates it answers
/// [`crate::ErrorCode::MethodNotFound`].
///
/// It decides for a request whose `environment` leaves
/// `RHO_TRUST_PROJECT_HOOKS` out, from a client that knows it
/// ([`super::HelloParams::hooks_setting`]). A session keeps the trust it
/// opened with. One the daemon opens again with no client keeps it too while
/// this is on, loses it while this is off, and is not opened at all while
/// this was never set.
pub const HOOKS_TRUST_SET: &str = "rho/hooks/trust/set";

/// Params of [`HOOKS_TRUST_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HooksTrustSetParams {
    pub trusted: bool,
}

impl HooksTrustSetParams {
    /// Builds it from each of its fields.
    pub fn new(trusted: bool) -> Self {
        Self { trusted }
    }
}

/// Result of [`HOOKS_TRUST_SET`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HooksTrustSetResponse {}
