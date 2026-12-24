//! One temporary share per daemon. Requires `answer` and [`super::DaemonFeature::GuestHost`].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::SessionId;

/// Start sharing an already loaded session. Never replaces another grant.
pub const GUEST_CREATE: &str = "rho/host/guest/create";
/// Inspect the installed pack and any current grant, without its secret.
pub const GUEST_STATUS: &str = "rho/host/guest/status";
/// End only the named grant, even if called again after another was issued.
pub const GUEST_REVOKE: &str = "rho/host/guest/revoke";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum GuestAccess {
    #[default]
    View,
    /// Trusted guests only: the agent can run commands as the owner and reach linked machines.
    Prompt,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GuestCreateParams {
    pub session: SessionId,
    /// Dedicated HTTPS origin, or http://127.0.0.1:8788 for local testing.
    pub origin: String,
    pub access: GuestAccess,
}

impl GuestCreateParams {
    pub fn new(session: SessionId, origin: impl Into<String>, access: GuestAccess) -> Self {
        Self {
            session,
            origin: origin.into(),
            access,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GuestGrant {
    pub id: String,
    pub session: SessionId,
    pub origin: String,
    pub access: GuestAccess,
    /// Unix seconds.
    pub expires_at: u64,
}

impl GuestGrant {
    pub fn new(
        id: String,
        session: SessionId,
        origin: String,
        access: GuestAccess,
        expires_at: u64,
    ) -> Self {
        Self {
            id,
            session,
            origin,
            access,
            expires_at,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GuestCreateResponse {
    pub grant: GuestGrant,
    /// Includes the secret fragment. Never persist, log or automatically retry.
    pub url: String,
}

impl GuestCreateResponse {
    pub fn new(grant: GuestGrant, url: String) -> Self {
        Self { grant, url }
    }
}

impl std::fmt::Debug for GuestCreateResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GuestCreateResponse")
            .field("grant", &self.grant)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GuestStatusParams {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GuestStatusResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<GuestGrant>,
    /// Absent when the pack for the next grant is ready. Binding is checked at creation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack_error: Option<String>,
}

impl GuestStatusResponse {
    pub fn new(active: Option<GuestGrant>, pack_error: Option<String>) -> Self {
        Self { active, pack_error }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GuestRevokeParams {
    pub id: String,
}

impl GuestRevokeParams {
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GuestRevokeResponse {}
