//! `rho/mcp/get`: what this machine's `rho mcp serve` records, the tokens
//! and webhooks it serves with, and their last uses and deliveries
//! (`mcp_server::status`), read again on every request from the store the
//! daemon's own MCP server reads, where it runs one (`app::daemon_listen`),
//! else the one the daemon's config selects then.
//!
//! Who may call it is the dispatcher's rule: a client of the daemon's own
//! socket, or a paired device through the bridge, as rho-ui reaches a
//! daemon, but never a linked machine: what outside agents reach this
//! machine is for this machine's person (`rho_protocol::Declared::permit`).

use rho_protocol::{McpGetParams, McpGetResponse, McpStatusService, RpcError};

use super::{
    auth::off_workers,
    mcp_secrets::{open_store, store_error},
};
use crate::app::{
    daemon_listen::NetworkNow,
    mcp_server::{read_status, watch},
};
use rho_sessions::credential_store::UntrackedCredentialStore;

/// What answers `rho/mcp/get` in the daemon.
#[derive(Default)]
pub(super) struct McpStatus {
    /// Where the daemon listens itself, which knows the store its own MCP
    /// server reads.
    pub(super) network: Option<NetworkNow>,
}

impl McpStatusService for McpStatus {
    async fn get(&self, _params: McpGetParams) -> Result<McpGetResponse, RpcError> {
        let now = self.network.as_ref();
        let network = now.and_then(|now| now.borrow().clone());
        let store = network.and_then(|network| network.mcp_store());
        off_workers(move || {
            let home = rho_other_agents::paths::rho_dir().map_err(store_error)?;
            let dir = rho_other_agents::paths::state_path(&home, watch::DIR);
            match store {
                Some(store) => read_status(&dir, &*store),
                None => {
                    open_store()?;
                    read_status(&dir, &UntrackedCredentialStore)
                }
            }
            .map_err(store_error)
        })
        .await?
    }
}
