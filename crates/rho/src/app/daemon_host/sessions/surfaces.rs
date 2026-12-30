//! What a user does on the A2UI surfaces a session's `ui` tool shows.

use rho_protocol::{ErrorCode, RpcError, SessionSurfaceActionParams, SessionSurfaceActionResponse};

use super::{super::jobs::PersonWaits, Sessions};
use crate::app::bot::BotSession;

impl Sessions {
    /// Hands a session what the user did on an A2UI surface its `ui` tool
    /// showed. The `ui` call waiting on the surface returns it; with none,
    /// the session's next turn delivers it, which the idle watcher starts
    /// where the session's client asked for that (see `idle_wake`).
    pub(in crate::app::daemon_host) async fn surface_action(
        &self,
        params: SessionSurfaceActionParams,
    ) -> Result<SessionSurfaceActionResponse, RpcError> {
        let invalid = |message: String| RpcError::new(ErrorCode::InvalidParams, message);
        let (session, surfaces) = self
            .loaded_session(&params.session)
            .await?
            .and_then(|session| {
                let surfaces = session.background.surfaces()?;
                Some((session, surfaces))
            })
            .ok_or_else(|| invalid(format!("the session has no surface `{}`", params.surface)))?;
        // Under the turn lock, as a delivery turn starts, so the action and
        // whose it is reach the same turn: the one under way or the next.
        let turn = session.turn();
        surfaces
            .act(&params.surface, &params.action, params.data_model)
            .map_err(invalid)?;
        // A person's, as an answer is.
        session
            .jobs
            .person_joined(&session.job, PersonWaits::NextTurn);
        // After the job knows, which a turn that begins just now asks.
        if let Some(BotSession::Chat(chat)) = &session.bot {
            chat.owner_joined();
        }
        drop(turn);
        self.jobs.wait_saved(&session.job);
        Ok(SessionSurfaceActionResponse {})
    }
}
