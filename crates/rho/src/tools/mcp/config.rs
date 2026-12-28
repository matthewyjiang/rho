use std::{collections::BTreeMap, path::PathBuf};

use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct McpConfig {
    pub(crate) servers: BTreeMap<String, McpServerConfig>,
    #[serde(skip)]
    pub(crate) invalid_servers: Vec<InvalidMcpServer>,
}

impl McpConfig {
    pub(crate) fn has_enabled_servers(&self) -> bool {
        self.servers.values().any(|server| server.enabled)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.servers.is_empty()
    }

    /// Merge source-scoped identities, preserving the existing `other`-wins
    /// behavior. Native and plugin identities use disjoint namespaces.
    pub(crate) fn merge(&mut self, other: Self) {
        for (identity, server) in other.servers {
            if self.servers.insert(identity.clone(), server).is_some() {
                tracing::warn!(server = %identity, "MCP server definition replaced during merge");
            }
        }
        self.invalid_servers.extend(other.invalid_servers);
    }
}

impl<'de> Deserialize<'de> for McpConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct RawConfig {
            #[serde(default)]
            servers: BTreeMap<String, toml::Value>,
        }

        let raw = RawConfig::deserialize(deserializer)?;
        let mut config = McpConfig::default();
        for (identity, value) in raw.servers {
            if let Err(error) = super::validate_identity(&identity) {
                config.invalid_servers.push(InvalidMcpServer {
                    identity,
                    error: error.to_string(),
                });
                continue;
            }
            match crate::toml_text::from_value::<McpServerConfig>(value) {
                Ok(server) => {
                    config.servers.insert(identity, server);
                }
                Err(error) => config.invalid_servers.push(InvalidMcpServer {
                    identity,
                    error: error.to_string(),
                }),
            }
        }
        Ok(config)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct InvalidMcpServer {
    pub(crate) identity: String,
    pub(crate) error: String,
}

/// Filesystem constraints attached to a package-provided MCP server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct McpFilesystemPolicy {
    /// Canonical directory that owns `directory_relative_to_root`.
    pub(crate) directory_root: PathBuf,
    /// Directory to create before launch, relative to `directory_root`.
    pub(crate) directory_relative_to_root: PathBuf,
    /// Filesystem roots that absolute commands and working directories may use.
    pub(crate) allowed_roots: Vec<PathBuf>,
}

/// Severity a server should log at, mirroring the MCP `logging/setLevel`
/// levels. Kept as Rho's own enum so config never depends on the client crate's
/// type, and so an unset value means "do not send `logging/setLevel`".
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum McpLogLevel {
    Debug,
    Info,
    Notice,
    Warning,
    Error,
    Critical,
    Alert,
    Emergency,
}

// `logging` carries a SEP-2577 deprecation marker in rmcp while every
// shipping server still uses it. Rho implements the current wire protocol.
#[expect(deprecated)]
impl From<McpLogLevel> for rmcp::model::LoggingLevel {
    fn from(level: McpLogLevel) -> Self {
        match level {
            McpLogLevel::Debug => Self::Debug,
            McpLogLevel::Info => Self::Info,
            McpLogLevel::Notice => Self::Notice,
            McpLogLevel::Warning => Self::Warning,
            McpLogLevel::Error => Self::Error,
            McpLogLevel::Critical => Self::Critical,
            McpLogLevel::Alert => Self::Alert,
            McpLogLevel::Emergency => Self::Emergency,
        }
    }
}

/// Whether a server may ask Rho's model for a completion through
/// `sampling/createMessage`.
///
/// Rho reads and writes the setting but declares `sampling` to no server, so
/// every server is refused whatever it says.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum McpSamplingPolicy {
    /// Reject every `sampling/createMessage` and never declare the capability.
    #[default]
    Deny,
    /// Accepted so a config that sets it still loads. It has no effect.
    Ask,
}

/// Whether, and how, one Streamable HTTP server signs in with OAuth 2.1.
/// No default: `Off` is the boundary a package's server must not cross, so
/// every server names its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum McpOAuth {
    /// A server of the user's config with no `oauth` table: it signs in
    /// with full discovery and dynamic client registration when its 401
    /// points at OAuth metadata, and connects as configured otherwise.
    Discover,
    /// A server of the user's config with an `oauth` table.
    Configured(McpOAuthConfig),
    /// A server a plugin or an ACP host declared: OAuth is the user's
    /// decision in their own config, not something a package can ask for.
    Off,
}

impl McpOAuth {
    /// The settings a sign-in runs with, `None` for a server that never
    /// signs in.
    pub(crate) fn config(&self) -> Option<std::borrow::Cow<'_, McpOAuthConfig>> {
        match self {
            Self::Discover => Some(std::borrow::Cow::Owned(McpOAuthConfig::default())),
            Self::Configured(config) => Some(std::borrow::Cow::Borrowed(config)),
            Self::Off => None,
        }
    }

    /// The `oauth` table config holds for it, if any.
    fn table(&self) -> Option<&McpOAuthConfig> {
        match self {
            Self::Configured(config) => Some(config),
            Self::Discover | Self::Off => None,
        }
    }

    /// Whether config holds no `oauth` table for it.
    fn is_unconfigured(&self) -> bool {
        self.table().is_none()
    }
}

/// Only a configured table is written back: the other two are what a
/// missing table means where the server comes from.
impl Serialize for McpOAuth {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.table().serialize(serializer)
    }
}

/// The `oauth` table of one Streamable HTTP server: optional tuning of a
/// sign-in. An empty table asks for what no table does, full discovery with
/// dynamic client registration. Nothing secret belongs here: tokens live in
/// the credential store, never in config.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct McpOAuthConfig {
    /// Client id issued out of band. Unset asks for dynamic client
    /// registration (RFC 7591) against the discovered registration endpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) client_id: Option<String>,
    /// Scopes to request. Empty lets the server's own metadata pick them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) scopes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct McpServerConfig {
    pub(crate) enabled: bool,
    pub(crate) tools: McpToolFilter,
    /// Severity requested through `logging/setLevel` after the handshake.
    /// Unset leaves the server's own default in place.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) log_level: Option<McpLogLevel>,
    /// Whether this server may ask Rho's model for completions.
    pub(crate) sampling: McpSamplingPolicy,
    #[serde(flatten)]
    pub(crate) transport: McpTransport,
    #[serde(skip)]
    pub(crate) filesystem: Option<McpFilesystemPolicy>,
}

impl<'de> Deserialize<'de> for McpServerConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(tag = "transport", rename_all = "snake_case", deny_unknown_fields)]
        enum RawServer {
            Stdio {
                #[serde(default = "enabled_by_default")]
                enabled: bool,
                #[serde(default)]
                tools: McpToolFilter,
                #[serde(default)]
                log_level: Option<McpLogLevel>,
                #[serde(default)]
                sampling: McpSamplingPolicy,
                command: String,
                #[serde(default)]
                args: Vec<String>,
                cwd: Option<PathBuf>,
                #[serde(default)]
                env: BTreeMap<String, String>,
                #[serde(default)]
                env_from_env: BTreeMap<String, String>,
                #[serde(default)]
                env_from_secret: Vec<String>,
            },
            StreamableHttp {
                #[serde(default = "enabled_by_default")]
                enabled: bool,
                #[serde(default)]
                tools: McpToolFilter,
                #[serde(default)]
                log_level: Option<McpLogLevel>,
                #[serde(default)]
                sampling: McpSamplingPolicy,
                url: String,
                #[serde(default)]
                headers: BTreeMap<String, String>,
                #[serde(default)]
                headers_from_env: BTreeMap<String, String>,
                #[serde(default)]
                headers_from_secret: Vec<String>,
                #[serde(default)]
                oauth: Option<McpOAuthConfig>,
                /// Permit plain HTTP to a non-loopback host. Credentials on
                /// this session then travel unencrypted.
                #[serde(default)]
                allow_insecure_http: bool,
            },
        }

        let (enabled, tools, log_level, sampling, transport) =
            match RawServer::deserialize(deserializer)? {
                RawServer::Stdio {
                    enabled,
                    tools,
                    log_level,
                    sampling,
                    command,
                    args,
                    cwd,
                    env,
                    env_from_env,
                    env_from_secret,
                } => {
                    if command.trim().is_empty() {
                        return Err(serde::de::Error::custom("stdio command must not be empty"));
                    }
                    super::validate_stdio_environment(&env, &env_from_env, &env_from_secret)
                        .map_err(serde::de::Error::custom)?;
                    (
                        enabled,
                        tools,
                        log_level,
                        sampling,
                        McpTransport::Stdio {
                            command,
                            args,
                            cwd,
                            env,
                            env_from_env,
                            env_from_secret,
                        },
                    )
                }
                RawServer::StreamableHttp {
                    enabled,
                    tools,
                    log_level,
                    sampling,
                    url,
                    headers,
                    headers_from_env,
                    headers_from_secret,
                    oauth,
                    allow_insecure_http,
                } => {
                    super::parse_remote_url_with(
                        &url,
                        super::McpHttpSecurity::from_allow_insecure_http(allow_insecure_http),
                    )
                    .map_err(serde::de::Error::custom)?;
                    super::validate_literal_headers(&headers).map_err(serde::de::Error::custom)?;
                    super::validate_environment_header_names(&headers_from_env)
                        .map_err(serde::de::Error::custom)?;
                    super::validate_secret_header_names(
                        &headers,
                        &headers_from_env,
                        &headers_from_secret,
                    )
                    .map_err(serde::de::Error::custom)?;
                    if let Some(oauth) = &oauth {
                        super::validate_oauth_client(oauth.client_id.as_deref(), &oauth.scopes)
                            .map_err(serde::de::Error::custom)?;
                    }
                    let oauth = oauth.map_or(McpOAuth::Discover, McpOAuth::Configured);
                    (
                        enabled,
                        tools,
                        log_level,
                        sampling,
                        McpTransport::StreamableHttp {
                            url,
                            headers,
                            headers_from_env,
                            headers_from_secret,
                            oauth,
                            allow_insecure_http,
                        },
                    )
                }
            };
        Ok(Self {
            enabled,
            tools,
            log_level,
            sampling,
            transport,
            filesystem: None,
        })
    }
}

const fn enabled_by_default() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "transport", rename_all = "snake_case")]
pub(crate) enum McpTransport {
    Stdio {
        command: String,
        args: Vec<String>,
        cwd: Option<PathBuf>,
        env: BTreeMap<String, String>,
        /// Child variable names mapped to ambient variable names.
        env_from_env: BTreeMap<String, String>,
        /// Child variables read from this server's stored secrets
        /// ([`super::secrets`]), each under its own name.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        env_from_secret: Vec<String>,
    },
    StreamableHttp {
        url: String,
        /// Literal header values supplied with the configuration. Agent
        /// Plugins packages use these; plain config should prefer
        /// `headers_from_env` so secrets stay out of the file.
        headers: BTreeMap<String, String>,
        /// Header names mapped to environment variable names. Values never live in config.
        headers_from_env: BTreeMap<String, String>,
        /// Headers read from this server's stored secrets
        /// ([`super::secrets`]), each under its own name.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        headers_from_secret: Vec<String>,
        /// OAuth 2.1 authorization. A configured `Authorization` header
        /// suppresses it: the user already said which credential to send.
        #[serde(skip_serializing_if = "McpOAuth::is_unconfigured")]
        oauth: McpOAuth,
        /// User opt-in for cleartext HTTP to a non-loopback host. Plugins
        /// cannot set this. OAuth discovery still requires HTTPS or loopback.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        allow_insecure_http: bool,
    },
}

/// Why a server cannot be signed in with Rho's OAuth.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NoSignIn {
    #[error("it runs a command, which signs in as it chooses")]
    Stdio,
    #[error("its plugin or host decides how it signs in")]
    NotOffered,
    #[error("its config sends an Authorization header, which Rho sends instead")]
    OwnAuthorization,
}

/// A server a person may sign in with Rho's OAuth, with what its sign-in
/// reads: [`McpTransport::sign_in`] is the only way to get one.
#[derive(Clone, Debug)]
pub(crate) struct McpSignIn {
    pub(crate) url: String,
    pub(crate) headers: BTreeMap<String, String>,
    pub(crate) headers_from_env: BTreeMap<String, String>,
    pub(crate) headers_from_secret: Vec<String>,
    pub(crate) allow_insecure_http: bool,
    pub(crate) config: McpOAuthConfig,
}

impl McpTransport {
    /// Whether a person may sign this server in with Rho's OAuth: a
    /// Streamable HTTP server of the user's config that names no
    /// `Authorization` header of its own.
    pub(crate) fn sign_in(&self) -> Result<McpSignIn, NoSignIn> {
        let Self::StreamableHttp {
            url,
            headers,
            headers_from_env,
            headers_from_secret,
            oauth,
            allow_insecure_http,
        } = self
        else {
            return Err(NoSignIn::Stdio);
        };
        let config = oauth.config().ok_or(NoSignIn::NotOffered)?;
        let named = headers
            .keys()
            .chain(headers_from_env.keys())
            .chain(headers_from_secret);
        if named
            .into_iter()
            .any(|name| name.eq_ignore_ascii_case("authorization"))
        {
            return Err(NoSignIn::OwnAuthorization);
        }
        Ok(McpSignIn {
            url: url.clone(),
            headers: headers.clone(),
            headers_from_env: headers_from_env.clone(),
            headers_from_secret: headers_from_secret.clone(),
            allow_insecure_http: *allow_insecure_http,
            config: config.into_owned(),
        })
    }

    /// The stored secrets ([`super::secrets`]) the server reads when it
    /// connects: a stdio server's `env_from_secret`, a Streamable HTTP
    /// server's `headers_from_secret`.
    pub(crate) fn secret_names(&self) -> &[String] {
        match self {
            Self::Stdio {
                env_from_secret, ..
            } => env_from_secret,
            Self::StreamableHttp {
                headers_from_secret,
                ..
            } => headers_from_secret,
        }
    }

    /// The values the server's config gives it by name: a stdio server's
    /// `env`, a Streamable HTTP server's `headers`.
    pub(crate) fn literal_values(&self) -> &BTreeMap<String, String> {
        match self {
            Self::Stdio { env, .. } => env,
            Self::StreamableHttp { headers, .. } => headers,
        }
    }

    /// The environment variables the server reads, by the name it gets
    /// each under: a stdio server's `env_from_env`, a Streamable HTTP
    /// server's `headers_from_env`.
    pub(crate) fn variables_read(&self) -> &BTreeMap<String, String> {
        match self {
            Self::Stdio { env_from_env, .. } => env_from_env,
            Self::StreamableHttp {
                headers_from_env, ..
            } => headers_from_env,
        }
    }

    /// Where each of [`Self::secret_names`] goes: a stdio server's
    /// variables, a Streamable HTTP server's headers.
    pub(crate) const fn secret_kind(&self) -> rho_protocol::McpSecretKind {
        match self {
            Self::Stdio { .. } => rho_protocol::McpSecretKind::Env,
            Self::StreamableHttp { .. } => rho_protocol::McpSecretKind::Header,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct McpToolFilter {
    #[serde(default)]
    pub(crate) allow: Vec<String>,
    #[serde(default)]
    pub(crate) deny: Vec<String>,
    /// The tools the user says only read, by name; see [`Self::only_reads`].
    /// Only the user's own config sets it: a server from elsewhere has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) read_only: Vec<String>,
}

impl McpToolFilter {
    pub(crate) fn includes(&self, name: &str) -> bool {
        (self.allow.is_empty() || self.allow.iter().any(|allowed| allowed == name))
            && !self.deny.iter().any(|denied| denied == name)
    }

    /// Whether the user says tool `name` only reads. A `*` anywhere in the
    /// list says it of the whole server, tools it adds later included.
    pub(crate) fn only_reads(&self, name: &str) -> bool {
        self.read_only
            .iter()
            .any(|marked| marked == "*" || marked == name)
    }
}

impl McpServerConfig {
    /// This configuration without what doesn't change how the server starts
    /// or which tools it exports, to tell whether a start still counts.
    pub(crate) fn as_started(&self) -> Self {
        let mut started = self.clone();
        started.tools.read_only.clear();
        started
    }
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
