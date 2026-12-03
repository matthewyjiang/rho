//! Paging back through a session's saved conversation
//! (`rho/session/history`), for a client whose attach a window bounded
//! ([`rho_protocol::ReplayWindow`]). A loaded session's page comes from its
//! feed's transcript; one the daemon has not loaded is read from its file as
//! an observe reads it, without loading it, once per page: about 75 ms for
//! an 18 MB session file, against 11 ms for the same page loaded. A session
//! an agent runtime ran has no saved entries to page through.

use rho_protocol::{ErrorCode, RpcError, SessionHistoryParams, SessionHistoryResponse};

use super::{reopen::parse_session, unloaded::Unloaded, Sessions};

impl Sessions {
    /// A page of the session's saved conversation through `params.through`
    /// ([`super::Feed::history`]), rendered off the async workers.
    pub(in crate::app::daemon_host) async fn history(
        &self,
        params: SessionHistoryParams,
    ) -> Result<SessionHistoryResponse, RpcError> {
        self.refuse_when_stopping()?;
        let id = parse_session(&params.session)?;
        let page = loop {
            let loaded = self.loaded().get(&id).cloned();
            if let Some(session) = loaded {
                break session.feed.history(
                    &params.through,
                    params.max_bytes,
                    params.defer_tool_output,
                )?;
            }
            // Held while reading, so no request loads the session meanwhile
            // and the read does not find its file held.
            let _reopening = self.reopening.lock(&id).await;
            // A request that held the lock first may have loaded it.
            if self.loaded().contains_key(&id) {
                continue;
            }
            break match self.read_unloaded(&id).await? {
                Unloaded::Engine { .. } => {
                    return Err(RpcError::new(
                        ErrorCode::ConversationMoved,
                        format!(
                            "session {id} is run by an agent, whose journal names no saved entries"
                        ),
                    ));
                }
                Unloaded::Saved { feed, .. } => {
                    feed.history(&params.through, params.max_bytes, params.defer_tool_output)?
                }
            };
        };
        tokio::task::spawn_blocking(move || page.render())
            .await
            .map_err(|error| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("could not render the history page: {error}"),
                )
            })
    }
}
