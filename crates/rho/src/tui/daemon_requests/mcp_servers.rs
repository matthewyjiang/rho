//! Reading the session's MCP servers for `/mcp`, and changing which of their
//! tools the user says only read.

use std::{collections::BTreeSet, sync::Arc};

use rho_protocol::{
    methods::{McpConfigGet, McpConfigSet, SessionMcpAnswered, SessionMcpReload},
    ErrorCode, McpConfigGetParams, McpConfigSetParams, McpSecret, McpServerChange, SecretSource,
    SessionMcpInventoryAnswer, SessionMcpParams, SessionMcpReloadParams,
};
use tokio::sync::watch;

use super::{on_attachment, Target, Unanswered, LOST};
use crate::{
    app::daemon_client::Link,
    tui::{
        daemon_events::DaemonView,
        daemon_failure::DaemonFailure,
        mcp_marks::{all_marked, marks_whole_server, McpMark, McpReloaded, McpServers},
    },
};

/// `inventory` with the servers the daemon's config marks whole, which it is
/// asked for only where one may be. While its config can't be read, each of
/// those counts as marked whole; no mark can be saved then either. A daemon
/// that is stopping is an error, so the read goes again.
async fn with_marks(
    link: &Link,
    inventory: SessionMcpInventoryAnswer,
) -> Result<Box<McpServers>, DaemonFailure> {
    let mut marked_whole = BTreeSet::new();
    let may_be: Vec<_> = inventory
        .servers
        .iter()
        .filter(|server| all_marked(server))
        .map(|server| server.server.identity.clone())
        .collect();
    if !may_be.is_empty() {
        let config = link
            .ask::<McpConfigGet>(&McpConfigGetParams::default())
            .await;
        match config {
            Ok(config) => {
                let whole = config
                    .servers
                    .into_iter()
                    .filter(|server| marks_whole_server(&server.value));
                marked_whole.extend(whole.map(|server| server.identity));
            }
            Err(error) if error.error_code() == Some(ErrorCode::DaemonStopping) => {
                return Err(error);
            }
            Err(_) => marked_whole.extend(may_be),
        }
    }
    Ok(Box::new(McpServers {
        inventory,
        marked_whole,
    }))
}

/// Reads the session's servers, as `/mcp` shows them.
pub(super) async fn read(target: &mut watch::Receiver<Target>) -> Result<Box<McpServers>, String> {
    let answer = on_attachment(target, |link, session| async move {
        let inventory = link
            .ask::<SessionMcpAnswered>(&SessionMcpParams { session })
            .await?;
        with_marks(&link, inventory).await
    })
    .await;
    match answer {
        Some((_, answer)) => {
            answer.map_err(|error| format!("could not read session MCP inventory: {error}"))
        }
        None => Err(LOST.to_owned()),
    }
}

/// Reloads the session's servers, for `/mcp reload`.
pub(super) async fn reload(target: &mut watch::Receiver<Target>) -> Result<McpReloaded, String> {
    let answer = on_attachment(target, |link, session| async move {
        link.ask::<SessionMcpReload>(&SessionMcpReloadParams::new(session))
            .await
    })
    .await;
    let outcome = match answer {
        Some((_, answer)) => answer.map_err(|error| error.to_string())?.outcome,
        None => return Err(LOST.to_owned()),
    };
    Ok(McpReloaded {
        outcome,
        servers: read(target).await,
    })
}

/// How saving a mark ended, once the daemon could be asked.
enum Saved {
    Done,
    /// The config holds no server of that name.
    NoServer,
    /// The server's entry isn't one Rho could have started.
    BadEntry,
}

/// Saves `mark` of the server `identity`, then reads the servers again.
pub(super) async fn mark(
    target: &mut watch::Receiver<Target>,
    identity: &str,
    mark: &McpMark,
    unsaved: Unanswered,
) -> DaemonView {
    let refused = save_mark(target, identity, mark).await;
    DaemonView::McpMarked {
        unsaved,
        refused,
        servers: read(target).await,
    }
}

/// Saves `mark` of the server `identity` in the daemon's `config.toml`.
/// Returns why it was not saved, if it was not. The change is made to the
/// entry as it is now, so marks saved one after another add up.
async fn save_mark(
    target: &mut watch::Receiver<Target>,
    identity: &str,
    mark: &McpMark,
) -> Option<String> {
    let mut answer = on_attachment(target, |link, _| put_mark(link, identity, mark)).await;
    // The connection may have gone after the daemon saved the mark. Saving it
    // again changes nothing then.
    if matches!(&answer, Some((link, Err(_))) if !link.is_alive()) {
        answer = on_attachment(target, |link, _| put_mark(link, identity, mark)).await;
    }
    match answer.map(|(_, answer)| answer) {
        Some(Ok(Saved::Done)) => None,
        Some(Ok(Saved::NoServer)) => Some(format!("config.toml has no server `{identity}`")),
        Some(Ok(Saved::BadEntry)) => Some(format!(
            "config.toml has a wrong `tools` table for `{identity}`"
        )),
        Some(Err(error)) if error.error_code() == Some(ErrorCode::ConfigInvalid) => {
            Some(format!("config.toml: {error}"))
        }
        Some(Err(error)) => Some(error.to_string()),
        None => Some(LOST.to_owned()),
    }
}

async fn put_mark(link: Arc<Link>, identity: &str, mark: &McpMark) -> Result<Saved, DaemonFailure> {
    let config = link
        .ask::<McpConfigGet>(&McpConfigGetParams::default())
        .await?;
    let Some(server) = config
        .servers
        .into_iter()
        .find(|server| server.identity == identity)
    else {
        return Ok(Saved::NoServer);
    };
    let Some(value) = mark.apply(server.value) else {
        return Ok(Saved::BadEntry);
    };
    let put = McpServerChange::Put {
        identity: server.identity,
        value,
        secrets: server
            .secrets
            .into_iter()
            .map(|slot| McpSecret::new(slot, SecretSource::Keep))
            .collect(),
    };
    link.ask::<McpConfigSet>(&McpConfigSetParams::new(config.revision, vec![put]))
        .await?;
    Ok(Saved::Done)
}
