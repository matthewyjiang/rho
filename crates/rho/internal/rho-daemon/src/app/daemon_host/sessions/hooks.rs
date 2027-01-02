//! Changes loaded sessions' hooks between their turns: one session's, from
//! its files (`rho/session/hooks/reload`), as the TUI's `/hooks` asks; and
//! every session's, to those just saved (`rho/hooks/config/set` and
//! `rho/hooks/file/set`). Reading a session's hooks report
//! never does.

use std::sync::Arc;

use rho_protocol::{
    HooksReloadOutcome, RpcError, SessionCapability, SessionHooksReloadParams,
    SessionHooksReloadResponse, SessionId as WireId,
};

use super::{inspect::not_loaded, queued::Queued, LoadedSession, Sessions};
use crate::app::daemon_host::{hooks_store::Saved, wire::session_to_wire};
use rho_sessions::hooks::SavedFor;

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
        if held {
            self.chat_goes_on(&session);
        }
        Ok(SessionHooksReloadResponse::new(outcome))
    }

    /// Has each loaded session that loads the file `saved` run what was
    /// saved, once its turn has ended, and says which can't until they are
    /// opened again.
    pub(in crate::app::daemon_host) fn run_saved_hooks(
        self: &Arc<Self>,
        saved: &Saved,
    ) -> Vec<WireId> {
        let Some(saved) = &saved.hooks else {
            return Vec::new();
        };
        let sessions: Vec<_> = self.loaded().values().cloned().collect();
        let mut reopen = Vec::new();
        for session in sessions {
            let Some(hooks) = &session.hooks else {
                continue;
            };
            // Joined first, so the turn after the one under way, if any, runs
            // with them.
            let turn_end = Queued::join(&session.engine);
            match hooks.save(saved) {
                SavedFor::Others => {}
                SavedFor::Reopen => reopen.push(session_to_wire(session.id.clone())),
                SavedFor::TurnEnd => {
                    let sessions = Arc::clone(self);
                    tokio::spawn(async move {
                        let engine = turn_end.acquire().await;
                        let held = session.chat_misses().is_some();
                        if let Some(hooks) = &session.hooks {
                            hooks.settle();
                        }
                        drop(engine);
                        if held {
                            sessions.chat_goes_on(&session);
                        }
                    });
                }
            }
        }
        reopen.sort();
        reopen
    }

    /// What the bot's chat held back while it missed a hook goes on, if it
    /// misses none any more.
    fn chat_goes_on(&self, session: &Arc<LoadedSession>) {
        if session.chat_misses().is_some() {
            return;
        }
        // With no client there it waits for one, as after any restart.
        if session.feed.followed() {
            self.go_on_interrupted(session);
        }
        if let Some(wake) = &session.idle_wake {
            wake.look_again();
        }
    }
}
