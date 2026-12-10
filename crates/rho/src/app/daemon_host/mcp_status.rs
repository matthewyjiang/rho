//! `rho/mcp/get`: what this machine's `rho mcp serve` records, the tokens
//! and webhooks it serves with, and their last uses and deliveries
//! (`mcp_server::status`), read again on every request from the store the
//! daemon's config selects then.
//!
//! Who may call it is the dispatcher's rule: a client of the daemon's own
//! socket, or a paired device through the bridge, as rho-ui reaches a
//! daemon, but never a linked machine: what outside agents reach this
//! machine is for this machine's person (`rho_protocol::Declared::permit`).

use rho_protocol::{ErrorCode, McpGetParams, McpGetResponse, McpStatusService, RpcError};

use super::{
    auth::off_workers,
    mcp_secrets::{open_store, store_error},
};
use crate::{
    app::mcp_server::{read_status, watch},
    credential_store::UntrackedCredentialStore,
};

/// What answers `rho/mcp/get` in the daemon.
pub(super) struct McpStatus;

impl McpStatusService for McpStatus {
    async fn get(&self, _params: McpGetParams) -> Result<McpGetResponse, RpcError> {
        off_workers(|| {
            open_store()?;
            let dir = crate::paths::rho_dir()
                .map_err(|error| RpcError::new(ErrorCode::InternalError, format!("{error:#}")))?
                .join(watch::DIR);
            read_status(&dir, &UntrackedCredentialStore).map_err(store_error)
        })
        .await?
    }
}
