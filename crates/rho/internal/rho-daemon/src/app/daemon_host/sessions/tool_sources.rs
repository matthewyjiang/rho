//! Attaches a session's deferred tool sources once they load, so its MCP
//! inventory and options stop reading `connecting` without waiting for a
//! prompt. A prompt that starts first attaches them itself (see
//! `SessionRuntime::begin_prompt`, and `AcpTurns::run` for an agent of
//! another runtime) and tells the session the same way.

use std::{
    future::Future,
    sync::{Arc, PoisonError},
};

use super::{engine::Engine, options::available_auths, LoadedSession};
use rho_sessions::app::{served_tools::ServedTools, session_runtime::SessionRuntime};

impl LoadedSession {
    /// After `runtime`'s tool list changed as its tool sources attached:
    /// events map MCP calls with their servers' tools from now on, and
    /// clients see the inventory and options the tools brought.
    pub(super) async fn tool_sources_attached(&self, runtime: &SessionRuntime) {
        self.live()
            .rebind_tools(runtime.tools(), runtime.configured_context_window());
        self.refresh_options(runtime, &available_auths(runtime.credentials()).await);
    }

    /// After the tools the session serves an agent of another runtime took
    /// in their sources: clients see where its MCP servers ended up.
    pub(super) fn served_sources_attached(&self, tools: &ServedTools) {
        *self.mcp.lock().unwrap_or_else(PoisonError::into_inner) = tools.mcp();
    }

    /// After a turn: what an `mcp_reload` the turn ran changed joins the
    /// session now, between turns, so clients see the servers where they
    /// ended up. A rebuild that fails waits for the next prompt to try again.
    pub(super) async fn attach_reloaded_mcp(&self, runtime: &mut SessionRuntime) {
        match runtime.attach_loaded_tool_sources(&self.config()).await {
            Ok(true) => self.tool_sources_attached(runtime).await,
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::tool_sources",
                    error = %format!("{error:#}"),
                    "could not rebuild the session on its reloaded MCP tools; its next prompt tries again"
                )
            }
        }
    }
}

/// Waits for `loaded`, then attaches `session`'s tool sources and tells
/// its clients, unless the session was unloaded or a prompt got there first.
pub(super) fn attach_when_loaded(
    session: &Arc<LoadedSession>,
    loaded: impl Future<Output = ()> + Send + 'static,
) {
    let session = Arc::downgrade(session);
    tokio::spawn(async move {
        loaded.await;
        let Some(session) = session.upgrade() else {
            return;
        };
        let mut engine = session.engine.lock().await;
        let runtime = match engine.as_mut() {
            Some(Engine::Rho(runtime)) => runtime,
            Some(Engine::Acp(turns)) => {
                if let Some(tools) = turns.served_mut() {
                    if tools.attach_loaded_sources().await {
                        session.served_sources_attached(tools);
                    }
                }
                return;
            }
            None => return,
        };
        match runtime.attach_loaded_tool_sources(&session.config()).await {
            Ok(true) => session.tool_sources_attached(runtime).await,
            Ok(false) => {}
            // The tools attached, but the runtime kept its list: clients
            // still see where the servers ended up.
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::tool_sources", session = %session.id, "could not attach tool sources: {error:#}");
                session.tool_sources_attached(runtime).await;
            }
        }
    });
}
