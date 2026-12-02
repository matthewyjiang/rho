//! `rho/mcp/probe`: a settings form's "Test connection". The server is
//! started as a session the asking client opened would start it, in that
//! client's environment, then stopped. It never writes `config.toml` or a
//! stored secret; a saved server's refreshed OAuth tokens are saved, as a
//! session's are.

use std::collections::BTreeMap;

use rho_protocol::{
    ErrorCode, McpProbeDraft, McpProbeParams, McpProbeResponse, McpProbeServer, McpSecretKind,
    McpSecretSlot, RpcError,
};

use super::{sessions::session_environment, settings::ConfigStore};
use crate::{
    session_environment::SessionEnvironment,
    tools::mcp::{
        config::{McpConfig, McpServerConfig, McpTransport},
        validate_identity, McpAuthorizationMode, McpProbeSecrets, McpProbeStoredSecrets,
        McpProbeTokens, McpRoots, McpSessionOptions,
    },
};

/// The name an unnamed draft starts under. No saved server can have it, since
/// an identity holds only `[A-Za-z0-9_-]`, so no stored secret or OAuth token
/// is read for it.
const UNNAMED: &str = "(unnamed)";

/// Answers `rho/mcp/probe`.
pub(super) async fn probe(
    params: McpProbeParams,
    settings: &ConfigStore,
) -> Result<McpProbeResponse, RpcError> {
    let environment = SessionEnvironment::new(session_environment(&params.environment)?);
    let config = settings
        .config_to_open()
        .await
        .map_err(|error| RpcError::new(ErrorCode::InternalError, error.to_string()))?;
    let (identity, server, secrets) = match params.server {
        McpProbeServer::Saved { identity } => {
            let server = saved(&config.mcp, &identity)?;
            let secrets = McpProbeSecrets {
                unsaved: BTreeMap::new(),
                stored: McpProbeStoredSecrets::Read,
                tokens: McpProbeTokens::Saved,
                kept: Vec::new(),
            };
            (identity, server, secrets)
        }
        McpProbeServer::Draft(draft) => draft_server(draft, &config.mcp)?,
    };
    let options = McpSessionOptions::new(
        config.max_output_bytes,
        McpRoots::default(),
        McpAuthorizationMode::NonInteractive,
        environment,
    );
    let outcome = crate::tools::mcp::probe(&identity, &server, options, secrets).await;
    Ok(McpProbeResponse::new(outcome))
}

/// Server `identity` of `config`, which must hold it and load it.
fn saved(config: &McpConfig, identity: &str) -> Result<McpServerConfig, RpcError> {
    if let Some(server) = config.servers.get(identity) {
        return Ok(server.clone());
    }
    let error = match config
        .invalid_servers
        .iter()
        .find(|invalid| invalid.identity == identity)
    {
        Some(invalid) => format!("MCP server `{identity}` is invalid: {}", invalid.error),
        None => format!("config.toml holds no MCP server `{identity}`"),
    };
    Err(invalid_params(error))
}

/// The server `draft` describes, the name it starts under, and where its
/// secrets come from: the draft's values, then, for a named draft, the
/// daemon's store, and the saved entry's `headers` and `env` values it
/// keeps. Its OAuth tokens are the saved server's own only when it logs in
/// where that server does; otherwise it starts without any.
fn draft_server(
    draft: McpProbeDraft,
    config: &McpConfig,
) -> Result<(String, McpServerConfig, McpProbeSecrets), RpcError> {
    let mut server = crate::config::mcp_server_from_json(&draft.value)
        .map_err(|error| invalid_params(format!("the draft server is invalid: {error}")))?;
    let names = server.transport.secret_names();
    let mut unsaved = BTreeMap::new();
    for secret in draft.secrets {
        if !names.contains(&secret.name) {
            return Err(invalid_params(format!(
                "the draft server reads no secret `{}`",
                secret.name
            )));
        }
        let value = secret.value.expose();
        if value.is_empty() {
            return Err(invalid_params(format!(
                "secret `{}` has an empty value; leave it out to use the stored one",
                secret.name
            )));
        }
        if unsaved
            .insert(secret.name.clone(), value.to_owned())
            .is_some()
        {
            return Err(invalid_params(format!(
                "the draft names secret `{}` twice",
                secret.name
            )));
        }
    }
    let Some(identity) = draft.identity else {
        if let Some(slot) = draft.keep.first() {
            return Err(invalid_params(format!(
                "the draft keeps `{}`, but names no saved server to keep it from",
                slot.name
            )));
        }
        let secrets = McpProbeSecrets {
            unsaved,
            stored: McpProbeStoredSecrets::Skip,
            tokens: McpProbeTokens::Scratch,
            kept: Vec::new(),
        };
        return Ok((UNNAMED.to_owned(), server, secrets));
    };
    validate_identity(&identity).map_err(|error| invalid_params(format!("{error:#}")))?;
    let saved = config.servers.get(&identity);
    let kept = keep(&mut server.transport, saved, &draft.keep)?;
    let tokens = match saved {
        Some(saved) if same_login(&saved.transport, &server.transport) => McpProbeTokens::Saved,
        Some(_) | None => McpProbeTokens::Scratch,
    };
    let secrets = McpProbeSecrets {
        unsaved,
        stored: McpProbeStoredSecrets::Read,
        tokens,
        kept,
    };
    Ok((identity, server, secrets))
}

/// Copies into `draft` each `headers` or `env` entry of `saved` that `slots`
/// names, as a `rho/mcp/config/set` put keeps it, and returns the copied
/// values.
fn keep(
    draft: &mut McpTransport,
    saved: Option<&McpServerConfig>,
    slots: &[McpSecretSlot],
) -> Result<Vec<String>, RpcError> {
    let mut kept = Vec::with_capacity(slots.len());
    for slot in slots {
        let saved = saved.and_then(|saved| secret_map(&saved.transport, slot.kind));
        let value = saved
            .and_then(|map| map.get(&slot.name))
            .ok_or_else(|| {
                invalid_params(format!(
                    "the draft keeps `{}`, which the saved server does not hold",
                    slot.name
                ))
            })?
            .clone();
        let target = secret_map_mut(draft, slot.kind).ok_or_else(|| {
            invalid_params(format!(
                "the draft keeps `{}`, which its transport has no map for",
                slot.name
            ))
        })?;
        if target.insert(slot.name.clone(), value.clone()).is_some() {
            return Err(invalid_params(format!(
                "the draft sets `{}` and keeps it too",
                slot.name
            )));
        }
        kept.push(value);
    }
    Ok(kept)
}

/// The `headers` or `env` map of `transport` that holds secrets of `kind`.
fn secret_map(transport: &McpTransport, kind: McpSecretKind) -> Option<&BTreeMap<String, String>> {
    match (transport, kind) {
        (McpTransport::Stdio { env, .. }, McpSecretKind::Env) => Some(env),
        (McpTransport::StreamableHttp { headers, .. }, McpSecretKind::Header) => Some(headers),
        (McpTransport::Stdio { .. } | McpTransport::StreamableHttp { .. }, _) => None,
    }
}

fn secret_map_mut(
    transport: &mut McpTransport,
    kind: McpSecretKind,
) -> Option<&mut BTreeMap<String, String>> {
    match (transport, kind) {
        (McpTransport::Stdio { env, .. }, McpSecretKind::Env) => Some(env),
        (McpTransport::StreamableHttp { headers, .. }, McpSecretKind::Header) => Some(headers),
        (McpTransport::Stdio { .. } | McpTransport::StreamableHttp { .. }, _) => None,
    }
}

/// Whether servers `saved` and `draft` log in to the same place with the
/// same OAuth settings, so the draft may use and refresh the saved tokens.
fn same_login(saved: &McpTransport, draft: &McpTransport) -> bool {
    match (saved, draft) {
        (
            McpTransport::StreamableHttp {
                url: saved_url,
                oauth: saved_oauth,
                ..
            },
            McpTransport::StreamableHttp {
                url: draft_url,
                oauth: draft_oauth,
                ..
            },
        ) => saved_url == draft_url && saved_oauth == draft_oauth,
        (McpTransport::Stdio { .. } | McpTransport::StreamableHttp { .. }, _) => false,
    }
}

fn invalid_params(message: String) -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, message)
}
