//! Reloads a loaded session's hooks from their files between its turns
//! (`rho/session/hooks/reload`), as the TUI's `/hooks` asks. Reading the
//! session's hooks report never does.

use rho_protocol::{
    HooksReloadOutcome, RpcError, SessionCapability, SessionHooksReloadParams,
    SessionHooksReloadResponse,
};

use super::{inspect::not_loaded, Sessions};

impl Sessions {
    /// Reloads the session's hooks. Files that do not load leave its hooks
    /// as they were, which the answer says, rather than failing the request.
    pub(in crate::app::daemon_host) async fn reload_hooks(
        &self,
        params: SessionHooksReloadParams,
    ) -> Result<SessionHooksReloadResponse, RpcError> {
        let session = self
            .between_turns(&params.session, SessionCapability::Hooks)
            .await?;
        let engine = session.engine.lock().await;
        let runtime = engine
            .as_ref()
            .ok_or_else(not_loaded)?
            .rho_for(SessionCapability::Hooks)?;
        let held = session.chat_misses().is_some();
        let outcome = match runtime.reload_hooks() {
            Ok(()) => HooksReloadOutcome::Reloaded,
            Err(error) => HooksReloadOutcome::Refused {
                reason: error.to_string(),
            },
        };
        drop(engine);
        // What the bot's chat held back goes on.
        if held && session.chat_misses().is_none() {
            // With no client there it waits for one, as after any restart.
            if session.feed.followed() {
                self.go_on_interrupted(&session);
            }
            if let Some(wake) = &session.idle_wake {
                wake.look_again();
            }
        }
        Ok(SessionHooksReloadResponse::new(outcome))
    }
}
