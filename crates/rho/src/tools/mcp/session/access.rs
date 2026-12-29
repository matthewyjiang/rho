//! What a server's start sends it, and what a person's sign-in to it
//! sends: its stored secrets, its headers, and the HTTP client its
//! authorization settled on.

use std::{collections::BTreeMap, sync::Arc};

use anyhow::{bail, Context};
use http::{HeaderName, HeaderValue};

use super::{
    super::{
        oauth::{self, McpAuthorizationMode, McpHttpClient, Prepared},
        secrets::{self, StoredSecrets},
        McpSessionOptions,
    },
    MCP_SERVER_STARTUP_BUDGET,
};
use crate::config::mcp::validate;
use crate::config::mcp::{McpServerConfig, McpSignIn, McpTransport};
use crate::session_environment::Ambient;

/// Resolve the HTTP client a remote session runs on. A stdio server has none.
///
/// Headers are resolved here and again when the transport is built. Resolution
/// is a pure read of config plus `environment`, so repeating it costs nothing
/// and keeps each step's inputs local to it. A server's OAuth tokens are
/// kept in `tokens`, the session's own store.
pub(super) async fn resolve_http_client(
    identity: &str,
    server: &McpServerConfig,
    authorization: McpAuthorizationMode,
    environment: &Ambient,
    secrets: &BTreeMap<String, String>,
    tokens: Arc<dyn rho_providers::credentials::CredentialStore>,
) -> anyhow::Result<Prepared> {
    let McpTransport::StreamableHttp {
        url,
        headers: literal_headers,
        headers_from_env,
        headers_from_secret: _,
        oauth: oauth_config,
        allow_insecure_http,
    } = &server.transport
    else {
        return Ok(Prepared::Client(McpHttpClient::Default));
    };
    validate::parse_remote_url_with(
        url,
        validate::McpHttpSecurity::from_allow_insecure_http(*allow_insecure_http),
    )?;
    let headers = resolve_headers(literal_headers, headers_from_env, environment, secrets)?;
    oauth::prepare_http_client(identity, url, oauth_config, &headers, authorization, tokens).await
}

/// A server's stored secrets, read as its start reads them. A store that
/// stops answering, as a keyring can, must not hold anything else up, so
/// the read gets the startup budget; its blocking thread ends when the
/// store does.
pub(super) async fn stored_secrets(
    options: &McpSessionOptions,
    identity: &str,
    names: &[String],
) -> anyhow::Result<StoredSecrets> {
    tokio::time::timeout(
        MCP_SERVER_STARTUP_BUDGET,
        secrets::resolve(Arc::clone(&options.secrets), identity, names),
    )
    .await
    .map_err(|_| {
        anyhow::anyhow!(
            "the credential store did not return its stored secrets within MCP_SERVER_STARTUP_BUDGET ({}s)",
            MCP_SERVER_STARTUP_BUDGET.as_secs()
        )
    })?
}

/// Starts a person's sign-in to `server` (`identity`): its stored secrets
/// and headers read as its start reads them, so the request whose 401
/// starts discovery carries what a session's would.
pub(crate) async fn begin_login(
    identity: &str,
    server: &McpSignIn,
    options: &McpSessionOptions,
    redirect: oauth::login::Redirect,
) -> anyhow::Result<oauth::login::McpLogin> {
    validate::parse_remote_url_with(
        &server.url,
        validate::McpHttpSecurity::from_allow_insecure_http(server.allow_insecure_http),
    )?;
    let secrets = match stored_secrets(options, identity, &server.headers_from_secret).await? {
        StoredSecrets::Ready(values) => values,
        StoredSecrets::Missing(names) => bail!(
            "`{identity}` needs stored secret {} before it can sign in",
            names.join(", ")
        ),
    };
    let environment = options.environment.current();
    let headers = resolve_headers(
        &server.headers,
        &server.headers_from_env,
        &environment,
        &secrets,
    )?;
    let auth = oauth::login::McpServerAuth {
        identity,
        url: &server.url,
        config: &server.config,
        headers: &headers,
        tokens: options.oauth_tokens(),
    };
    oauth::login::McpLogin::start(&auth, redirect).await
}

/// The headers a Streamable HTTP server is sent: `literal_headers`, then
/// `headers_from_env` read from `environment`, then `secrets`, the values of
/// its `headers_from_secret` by name, which config keeps apart from the
/// others.
pub(super) fn resolve_headers(
    literal_headers: &BTreeMap<String, String>,
    headers_from_env: &BTreeMap<String, String>,
    environment: &Ambient,
    secrets: &BTreeMap<String, String>,
) -> anyhow::Result<std::collections::HashMap<HeaderName, HeaderValue>> {
    validate::validate_literal_headers(literal_headers)?;
    validate::validate_environment_header_names(headers_from_env)?;
    let mut headers = std::collections::HashMap::new();
    // Literal headers apply first; environment-derived headers override them
    // on a name collision.
    for (name, value) in literal_headers {
        headers.insert(header_name(name)?, header_value(name, value)?);
    }
    for (name, variable) in headers_from_env {
        let value = environment.read(variable).with_context(|| {
            format!(
                "the environment variable that MCP header `{name}` takes its value from is not set"
            )
        })?;
        headers.insert(header_name(name)?, header_value(name, &value)?);
    }
    for (name, value) in secrets {
        headers.insert(header_name(name)?, header_value(name, value)?);
    }
    Ok(headers)
}

fn header_name(name: &str) -> anyhow::Result<HeaderName> {
    HeaderName::try_from(name).with_context(|| format!("invalid header `{name}`"))
}

fn header_value(name: &str, value: &str) -> anyhow::Result<HeaderValue> {
    HeaderValue::try_from(value).with_context(|| format!("invalid value for MCP header `{name}`"))
}
