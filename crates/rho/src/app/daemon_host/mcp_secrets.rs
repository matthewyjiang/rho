//! `rho/mcp/secret/set` and `rho/mcp/secret/delete`: the secrets MCP servers
//! read from the daemon's own credential store (#2103,
//! [`crate::tools::mcp::secrets`]).
//!
//! Each write goes to the store the daemon's config selects when the request
//! runs, never one a client's environment names, since the servers that read
//! it run on this machine. A session's servers read a value when they next
//! connect, so a write forgets how their last start ended
//! ([`McpSightings`]). Nothing here logs a value.

use rho_protocol::{
    ErrorCode, McpSecretDeleteParams, McpSecretDeleteResponse, McpSecretSetParams,
    McpSecretSetResponse, RpcError,
};

use rho_providers::credentials::CredentialError;

use super::auth::{off_workers, repository};
use crate::{
    app::credential_writes,
    credential_store::UntrackedCredentialStore,
    tools::mcp::{secrets, validate_identity, validate_secret_name, McpSightings},
};

pub(super) async fn set(params: McpSecretSetParams) -> Result<McpSecretSetResponse, RpcError> {
    let McpSecretSetParams {
        server,
        name,
        value,
        ..
    } = params;
    store(server, name, value).await?;
    Ok(McpSecretSetResponse::default())
}

/// Stores `value` as MCP server `server`'s secret `name`, as
/// `rho/mcp/secret/set` does and as a person's answer to a secret ask does.
pub(super) async fn store(server: String, name: String, value: String) -> Result<(), RpcError> {
    validate(&server, &name)?;
    if value.is_empty() {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!("MCP secret `{name}` must not be empty"),
        ));
    }
    off_workers(move || {
        open_store()?;
        secrets::store(&UntrackedCredentialStore, &server, &name, &value).map_err(store_error)?;
        McpSightings::process().forget(&server);
        tracing::info!(server = %server, secret = %name, "stored an MCP secret");
        Ok(())
    })
    .await?
}

pub(super) async fn delete(
    params: McpSecretDeleteParams,
) -> Result<McpSecretDeleteResponse, RpcError> {
    let McpSecretDeleteParams { server, name, .. } = params;
    validate(&server, &name)?;
    off_workers(move || {
        open_store()?;
        let deleted =
            secrets::delete(&UntrackedCredentialStore, &server, &name).map_err(store_error)?;
        McpSightings::process().forget(&server);
        Ok(McpSecretDeleteResponse::new(deleted))
    })
    .await?
}

fn validate(server: &str, name: &str) -> Result<(), RpcError> {
    validate_identity(server)
        .and_then(|()| validate_secret_name(name))
        .map_err(|error| RpcError::new(ErrorCode::InvalidParams, format!("{error:#}")))
}

/// Moves to the store the daemon's config selects now.
pub(super) fn open_store() -> Result<(), RpcError> {
    credential_writes::load_config_and_store(&repository())
        .map(drop)
        .map_err(|error| RpcError::new(ErrorCode::InternalError, error.to_string()))
}

/// A store the daemon cannot reach is `CredentialStoreUnavailable`, so a
/// client can say how to choose another, as it does for a sign-in.
pub(super) fn store_error(error: anyhow::Error) -> RpcError {
    let code = match error.downcast_ref::<CredentialError>() {
        Some(CredentialError::StoreUnavailable(_)) => ErrorCode::CredentialStoreUnavailable,
        Some(CredentialError::InvalidData(_)) | None => ErrorCode::InternalError,
    };
    RpcError::new(code, format!("{error:#}"))
}
