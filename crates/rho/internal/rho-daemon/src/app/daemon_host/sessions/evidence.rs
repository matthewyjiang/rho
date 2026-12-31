//! `rho/session/evidence`: this machine's saved conversations, for a linked
//! machine's `sessions` tool (`session_control::evidence` asks). It finds
//! every session of a person's, whatever the call names: no subagent's, and
//! no channel or private chat of this machine's bot, on or off.

use rho_protocol::{ErrorCode, RpcError, SessionEvidenceParams, SessionEvidenceResponse};
use serde_json::Value;

use super::Sessions;
use rho_sessions::{
    app::row_locations,
    session::{
        search::{for_linked, Request, LINKED_BUDGET},
        search_refresh,
    },
};

impl Sessions {
    /// Answers `params`. The read runs on its own thread to its end, also
    /// when the caller stopped waiting, so a slow index is ready for the
    /// next call.
    pub(in crate::app::daemon_host) async fn evidence(
        &self,
        params: SessionEvidenceParams,
    ) -> Result<SessionEvidenceResponse, RpcError> {
        let refused = |error: String| RpcError::new(ErrorCode::InvalidParams, error);
        let request: Request = serde_json::from_value(Value::Object(params.arguments))
            .map_err(|error| refused(error.to_string()))?;
        request
            .validate(LINKED_BUDGET)
            .map_err(|error| refused(error.to_string()))?;
        if request.machine().is_some() {
            return Err(refused(
                "a linked machine searches this machine alone, none it is linked with".to_owned(),
            ));
        }
        let root = rho_sessions::session::session_root_in(&self.rho_home);
        let stopping = self.stopping.clone();
        let result = tokio::task::spawn_blocking(move || {
            // Also for a reconcile: the machine that asks gives up after 10 s
            // (`session_control::router::PEER_TIMEOUT`).
            let (mut connection, refresh) = search_refresh::up_to_date_within(
                search_refresh::PATIENCE,
                &root,
                request.reconciles(),
                row_locations,
                &stopping,
            )?;
            for_linked(&mut connection, &root, request, refresh, &stopping)
                .map_err(search_refresh::why_ended)
        })
        .await
        .map_err(anyhow::Error::from)
        .and_then(std::convert::identity)
        .map_err(|error| RpcError::new(ErrorCode::InternalError, format!("{error:#}")))?;
        Ok(SessionEvidenceResponse::new(result))
    }
}

#[cfg(test)]
#[path = "evidence_tests.rs"]
mod tests;
