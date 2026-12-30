use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Every `[openapi.<source>]` table, keyed by source name.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub(crate) struct OpenApiConfig {
    pub(crate) sources: BTreeMap<String, OpenApiSourceConfig>,
}

impl OpenApiConfig {
    pub(crate) fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }
}

/// One source as written in config.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct OpenApiSourceConfig {
    /// HTTP(S) URL or file path of a JSON or YAML OpenAPI 3.0/3.1 spec.
    pub(crate) spec: String,
    /// Replaces every server the spec declares. Required with credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) base_url: Option<String>,
    /// Literal headers sent to the `base_url` origin.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) headers: BTreeMap<String, String>,
    /// Header names mapped to environment variable names. User config only.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) headers_from_env: BTreeMap<String, String>,
    /// One credential for every request to the `base_url` origin. User config only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) auth: Option<AuthConfig>,
    /// Globs on the operationId or `METHOD /path`. Empty allows everything.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) allow: Vec<String>,
    /// Globs on the operationId or `METHOD /path`, applied before `allow`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) deny: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) timeout_secs: Option<u64>,
}

impl OpenApiSourceConfig {
    /// Whether requests carry anything that may be secret. Literal headers
    /// count: `Authorization = "Bearer ..."` is a secret written inline.
    pub(crate) fn has_credentials(&self) -> bool {
        self.auth.is_some() || !self.headers_from_env.is_empty() || !self.headers.is_empty()
    }
}

/// Where a credential comes from. Values are always read from the
/// environment, never written in config.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum AuthConfig {
    /// `Authorization: Bearer <token>`.
    Bearer { token_env: String },
    /// A key sent as one header or query parameter.
    ApiKey {
        value_env: String,
        #[serde(rename = "in")]
        location: ApiKeyLocation,
        name: String,
    },
    /// `Authorization: Basic <base64(username:password)>`.
    Basic {
        username_env: String,
        password_env: String,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ApiKeyLocation {
    Header,
    Query,
}
