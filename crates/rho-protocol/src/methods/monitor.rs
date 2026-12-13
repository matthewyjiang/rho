//! Local CLIProxyAPI quota monitoring. One setup per socket connection;
//! neither a stored destination nor a credential is ever read back.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Inspect or preview without contacting the management service.
pub const LIMITS_CLIPROXYAPI_GET: &str = "rho/limits/cliproxyapi/get";
/// Check the dedicated key and discover plugin coverage without saving.
pub const LIMITS_CLIPROXYAPI_VALIDATE: &str = "rho/limits/cliproxyapi/validate";
/// Install the validated credential after explicit confirmation.
pub const LIMITS_CLIPROXYAPI_ENABLE: &str = "rho/limits/cliproxyapi/enable";

/// A new get discards this connection's previous draft, including its key.
#[derive(Clone, Default, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MonitorGetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
}

impl MonitorGetParams {
    pub fn preview(address: impl Into<String>) -> Self {
        Self {
            address: Some(address.into()),
        }
    }
}

impl fmt::Debug for MonitorGetParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MonitorGetParams").finish_non_exhaustive()
    }
}

/// Association, not an access grant. Device visibility also requires selectable models.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MonitorState {
    Off,
    CurrentProfile,
    /// A standalone monitor or one associated with another inference base.
    Other,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MonitorGetResponse {
    pub state: MonitorState,
    /// Compare with the intended inference base before asking for a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inference_base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<MonitorPreview>,
}

impl MonitorGetResponse {
    pub fn new(
        state: MonitorState,
        inference_base: Option<String>,
        preview: Option<MonitorPreview>,
    ) -> Self {
        Self {
            state,
            inference_base,
            preview,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MonitorPreview {
    /// Show this entire normalized management root before key entry.
    pub destination: String,
    pub id: String,
}

impl MonitorPreview {
    pub fn new(destination: String, id: String) -> Self {
        Self { destination, id }
    }
}

impl fmt::Debug for MonitorPreview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MonitorPreview").finish_non_exhaustive()
    }
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MonitorValidateParams {
    pub preview: String,
    /// Dedicated management key, not an inference credential. Never log.
    pub key: String,
}

impl MonitorValidateParams {
    pub fn new(preview: &MonitorPreview, key: impl Into<String>) -> Self {
        Self {
            preview: preview.id.clone(),
            key: key.into(),
        }
    }
}

impl fmt::Debug for MonitorValidateParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MonitorValidateParams")
            .finish_non_exhaustive()
    }
}

/// Counts refer to advertised plugin coverage, not successful quota reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
#[non_exhaustive]
pub enum MonitorValidateResponse {
    Ready {
        validation: String,
        eligible: usize,
        skipped: usize,
    },
    Failed {
        reason: MonitorFailure,
    },
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum MonitorFailure {
    TooLarge {
        budget: String,
        limit: usize,
        observed: usize,
    },
    TimedOut {
        seconds: u64,
    },
    Certificate,
    Connection,
    Denied,
    Unsupported,
    Redirect,
    RateLimited,
    Incomplete,
    Service,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MonitorEnableParams {
    /// One-use validation on the same connection only.
    pub validation: String,
}

impl MonitorEnableParams {
    pub fn new(validation: impl Into<String>) -> Self {
        Self {
            validation: validation.into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MonitorEnableResponse {
    /// Enabled, but the old credential could not be removed.
    pub cleanup_pending: bool,
}

impl MonitorEnableResponse {
    pub fn new(cleanup_pending: bool) -> Self {
        Self { cleanup_pending }
    }
}
