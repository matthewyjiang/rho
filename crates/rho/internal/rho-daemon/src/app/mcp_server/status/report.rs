//! What `rho/mcp/get` answers: what this machine's `rho mcp serve`
//! records (`record.rs`, `uses.rs`), the tokens and webhooks in the
//! credential store, and each webhook's last delivery from the watch
//! store. It writes nothing, and returns no secret: no token's hash, and
//! of each webhook's URL only its host. The daemon's handler
//! (`daemon_host::mcp_status`) calls [`read`] on every request.

use std::{collections::BTreeMap, path::Path};

use rho_protocol::{
    GrantAccess, McpGetResponse, McpServeClient, McpServeDelivery, McpServeDeliveryResult,
    McpServeServer, McpServeToken, McpServeTokenMachine, McpServeTokenUse, McpServeTransport,
    McpServeWebhook,
};
use rho_providers::credentials::CredentialStore;

use super::{
    record::{self, RecordedTransport, ServerRecord},
    uses::{self, TokenUses},
};
use crate::app::mcp_server::{
    tokens::TokenSet,
    watch::{DeliveryRecord, DeliveryResult, WatchStore},
    webhooks::WebhookSet,
};
use rho_sessions::caller_context::Access;

/// What `dir`, `<rho home>/mcp-serve`, and `store` say about the MCP
/// server. Only a store or a records directory that cannot be read fails
/// it: unreadable last uses or deliveries show none, said in a warning.
pub(crate) fn read(dir: &Path, store: &dyn CredentialStore) -> anyhow::Result<McpGetResponse> {
    let tokens = TokenSet::load(store)?;
    let webhooks = WebhookSet::load(store)?;
    let deliveries = WatchStore::new(dir.to_owned())
        .load()
        .map(|watches| watches.deliveries)
        .unwrap_or_else(|error| {
            tracing::warn!(target: "rho_coding_agent::app::mcp_server::status::report", error = %format!("{error:#}"), "reading no MCP webhook deliveries");
            BTreeMap::new()
        });
    let uses = uses::load(dir);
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
            let last_use = uses.0.get(&token.name).map(|used| {
                let client = used
                    .client
                    .as_ref()
                    .map(|client| McpServeClient::new(&client.name, &client.version));
                McpServeTokenUse::new(used.last_used, client)
            });
            McpServeToken::new(&token.name, access, token.workspaces.clone(), machines)
                .with_last_use(last_use)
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
