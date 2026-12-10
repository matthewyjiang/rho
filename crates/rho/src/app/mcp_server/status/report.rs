//! `rho/mcp/get` in the daemon: what this machine's `rho mcp serve` records
//! (`record.rs`, `uses.rs`), the tokens and webhooks in the credential
//! store, and each webhook's last delivery from the watch store, read
//! fresh on every call. It writes nothing, and returns no secret: no
//! token's hash, and of each webhook's URL only its host.
//!
//! Who may call it is the dispatcher's rule: a client of the daemon's own
//! socket, or a paired device through the bridge, as rho-ui reaches a
//! daemon, but never a linked machine (`rho_protocol::Declared::permit`).

use std::{collections::BTreeMap, path::Path};

use rho_protocol::{
    ErrorCode, GrantAccess, McpGetParams, McpGetResponse, McpServeClient, McpServeDelivery,
    McpServeDeliveryResult, McpServeServer, McpServeToken, McpServeTokenMachine, McpServeTransport,
    McpServeWebhook, McpStatusService, RpcError,
};
use rho_providers::credentials::CredentialStore;

use super::{
    record::{self, RecordedTransport, ServerRecord},
    uses::{self, TokenUses},
};
use crate::{
    app::mcp_server::{
        tokens::TokenSet,
        watch::{self, DeliveryRecord, DeliveryResult, WatchStore},
        webhooks::WebhookSet,
    },
    caller_context::Access,
    credential_store::UntrackedCredentialStore,
};

/// What answers `rho/mcp/get` in the daemon.
pub(crate) struct McpStatus;

impl McpStatusService for McpStatus {
    async fn get(&self, _params: McpGetParams) -> Result<McpGetResponse, RpcError> {
        let read = tokio::task::spawn_blocking(|| {
            let dir = crate::paths::rho_dir()?.join(watch::DIR);
            read(&dir, &UntrackedCredentialStore)
        })
        .await
        .map_err(|error| RpcError::new(ErrorCode::InternalError, error.to_string()))?;
        read.map_err(|error| RpcError::new(ErrorCode::InternalError, format!("{error:#}")))
    }
}

/// What `dir`, `<rho home>/mcp-serve`, and `store` say about the MCP
/// server.
fn read(dir: &Path, store: &dyn CredentialStore) -> anyhow::Result<McpGetResponse> {
    let tokens = TokenSet::load(store)?;
    let webhooks = WebhookSet::load(store)?;
    let deliveries = WatchStore::new(dir.to_owned()).load()?.deliveries;
    let uses = uses::load(dir)?;
    let servers = record::running(dir)?;
    Ok(response(&servers, &tokens, &uses, &webhooks, &deliveries))
}

/// The answer from what was read. A use of a token that no longer exists
/// is left out, as is a delivery to a webhook that no longer does.
fn response(
    servers: &[ServerRecord],
    tokens: &TokenSet,
    uses: &TokenUses,
    webhooks: &WebhookSet,
    deliveries: &BTreeMap<String, DeliveryRecord>,
) -> McpGetResponse {
    let servers = servers
        .iter()
        .map(|server| {
            let transport = match &server.transport {
                RecordedTransport::Stdio => McpServeTransport::Stdio,
                RecordedTransport::Http { url } => McpServeTransport::http(url),
            };
            McpServeServer::new(transport, server.pid, server.started_at)
        })
        .collect();
    let tokens = tokens
        .tokens
        .iter()
        .map(|token| {
            let access = match token.access {
                Access::Read => GrantAccess::Read,
                Access::Write => GrantAccess::Write,
            };
            let machines = token
                .machines
                .iter()
                .map(|(machine, folders)| {
                    McpServeTokenMachine::new(machine, folders.clone().into())
                })
                .collect();
            let used = uses.0.get(&token.name);
            McpServeToken::new(&token.name, access, token.workspaces.clone(), machines).with_use(
                used.map(|used| used.last_used),
                used.and_then(|used| used.client.as_ref())
                    .map(|client| McpServeClient::new(&client.name, &client.version)),
            )
        })
        .collect();
    let webhooks = webhooks
        .targets
        .iter()
        .map(|target| {
            // Validated when it was added; a URL that no longer parses
            // shows no host rather than any of itself.
            let host = url::Url::parse(&target.url)
                .ok()
                .and_then(|url| url.host_str().map(str::to_owned))
                .unwrap_or_default();
            let last_delivery = deliveries.get(&target.name).map(|delivery| {
                let result = match &delivery.result {
                    DeliveryResult::Delivered(status) => McpServeDeliveryResult::delivered(*status),
                    DeliveryResult::Failed(error) => McpServeDeliveryResult::failed(error),
                };
                McpServeDelivery::new(delivery.at, delivery.session.clone(), result)
            });
            McpServeWebhook::new(&target.name, host, target.tokens.clone())
                .with_last_delivery(last_delivery)
        })
        .collect();
    McpGetResponse::new(servers, tokens, webhooks)
}

#[cfg(test)]
#[path = "report_tests.rs"]
mod tests;
