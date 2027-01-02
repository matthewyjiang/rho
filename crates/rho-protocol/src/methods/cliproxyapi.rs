//! Opting in to CLIProxyAPI inference on the daemon's machine. An offer is
//! not a sign-in method: only a saved profile appears in the legacy `rho/provider/list`.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ClientEnvironment, CredentialStoreStatus, ModelListRefresh, UncheckedKey};

/// Read the current profile and preview a destination without contacting it.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): remove `rho/auth/cliproxyapi/get` and `rho/auth/cliproxyapi/set`; `rho/provider/list` and `rho/provider/setup` cover them.
pub const AUTH_CLIPROXYAPI_GET: &str = "rho/auth/cliproxyapi/get";
/// Save the confirmed preview and discover models at that destination only.
pub const AUTH_CLIPROXYAPI_SET: &str = "rho/auth/cliproxyapi/set";

/// The API used for turns. Both discover models at the same base.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum CliProxyApiWire {
    Responses,
    ChatCompletions,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// The full inference API base on the selected machine, including any prefix.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct CliProxyApiEndpoint {
    pub base_url: String,
    pub api: CliProxyApiWire,
}

impl CliProxyApiEndpoint {
    pub fn new(base_url: impl Into<String>, api: CliProxyApiWire) -> Self {
        Self {
            base_url: base_url.into(),
            api,
        }
    }
}

/// Params of [`AUTH_CLIPROXYAPI_GET`]. Needs capability `answer`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct CliProxyApiGetParams {
    pub environment: ClientEnvironment,
    /// Omit for the saved endpoint, or the daemon's defaults before opt-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<CliProxyApiEndpoint>,
}

impl CliProxyApiGetParams {
    pub fn new(environment: ClientEnvironment) -> Self {
        Self {
            environment,
            candidate: None,
        }
    }

    pub fn with_candidate(mut self, candidate: CliProxyApiEndpoint) -> Self {
        self.candidate = Some(candidate);
        self
    }
}

/// What leaving the key field blank means at the previewed destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CliProxyApiKeyState {
    Keyless,
    Stored,
    /// A client environment override wins. A replacement is refused.
    Environment,
    /// The store could not be read. Resolve this before confirming.
    StoreUnavailable,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Show the destination and key state together. Re-read after changing the
/// destination or choosing a store. Never transfer a key between drafts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct CliProxyApiPreview {
    /// Absent when the daemon is not yet configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<CliProxyApiEndpoint>,
    pub destination: CliProxyApiEndpoint,
    pub key_state: CliProxyApiKeyState,
    /// The store effective for the asking client's sessions.
    pub store: CredentialStoreStatus,
}

impl CliProxyApiPreview {
    pub fn new(
        current: Option<CliProxyApiEndpoint>,
        destination: CliProxyApiEndpoint,
        key_state: CliProxyApiKeyState,
        store: CredentialStoreStatus,
    ) -> Self {
        Self {
            current,
            destination,
            key_state,
            store,
        }
    }
}

/// Result of [`AUTH_CLIPROXYAPI_GET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct CliProxyApiGetResponse {
    /// Absent only for a legacy custom host. Use its normal sign-in instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<CliProxyApiPreview>,
}

impl CliProxyApiGetResponse {
    pub fn new(preview: Option<CliProxyApiPreview>) -> Self {
        Self { preview }
    }
}

/// Params of [`AUTH_CLIPROXYAPI_SET`]. Needs capability `answer`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct CliProxyApiSetParams {
    pub environment: ClientEnvironment,
    /// The preview the user confirmed. A stale preview is refused.
    pub preview: CliProxyApiPreview,
    /// An optional nonblank replacement inference key. Omit to keep the
    /// previewed state. To clear an installed key use `rho/auth/logout`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

impl CliProxyApiSetParams {
    pub fn new(environment: ClientEnvironment, preview: CliProxyApiPreview) -> Self {
        Self {
            environment,
            preview,
            key: None,
        }
    }

    pub fn with_key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }
}

impl fmt::Debug for CliProxyApiSetParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CliProxyApiSetParams")
            .field("preview", &self.preview)
            .finish_non_exhaustive()
    }
}

/// Result of [`AUTH_CLIPROXYAPI_SET`]. The profile is saved even when its
/// models could not be discovered.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct CliProxyApiSetResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unchecked: Option<UncheckedKey>,
    pub refreshed: Vec<ModelListRefresh>,
}

impl CliProxyApiSetResponse {
    pub fn new(unchecked: Option<UncheckedKey>, refreshed: Vec<ModelListRefresh>) -> Self {
        Self {
            unchecked,
            refreshed,
        }
    }
}
