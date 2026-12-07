//! What a user does on the A2UI surfaces a session's `ui` tool shows.

use rho_protocol::{ErrorCode, RpcError, SessionSurfaceActionParams, SessionSurfaceActionResponse};

use super::Sessions;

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
        let surfaces = self
            .loaded_session(&params.session)
            .await?
            .and_then(|session| session.background.surfaces())
            .ok_or_else(|| invalid(format!("the session has no surface `{}`", params.surface)))?;
        surfaces
            .act(&params.surface, &params.action, params.data_model)
            .map_err(invalid)?;
        Ok(SessionSurfaceActionResponse {})
    }
}
