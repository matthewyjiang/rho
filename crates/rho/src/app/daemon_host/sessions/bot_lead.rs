//! A channel handoff goes to an existing local lead only.

use rho_protocol::{AgentRuntime, DiscordMessage, ErrorCode, MessageOrigin, RpcError, SessionId};

use super::{
    super::jobs::SessionJob, engine::Engine, reopen::parse_session, unattended::OpenedFor,
    LoadedSession, Sessions,
};
use crate::{
    agent::LEAD_AGENT_ID,
    app::bot::{AskedTurn, Asker},
};

fn not_lead() -> RpcError {
    RpcError::new(
        ErrorCode::InvalidParams,
        "Choose an existing local session running the built-in lead.",
    )
}

fn busy() -> RpcError {
    RpcError::new(
        ErrorCode::SessionBusy,
        "The lead is busy. Try again when it is idle.",
    )
}

impl LoadedSession {
    pub(super) async fn available_for_lead(&self) {
        if self.feed.until_settled().await {
            drop(self.engine.lock().await);
        }
    }

    /// Whether it can reply to what a bot sends it.
    // A project can define its own agent named `lead`. Only the binding
    // knows its origin; the job saves just the agent id and runtime.
    fn check_builtin_lead(&self, engine: &Option<Engine>) -> Result<bool, RpcError> {
        if self.feed.is_closed() {
            return Err(not_lead());
        }
        let runtime = engine.as_ref().and_then(|engine| engine.as_rho());
        if self.bot.is_some() || !runtime.is_some_and(|runtime| runtime.builtin_lead()) {
            return Err(not_lead());
        }
        Ok(runtime.is_some_and(|runtime| {
            let replies = runtime.peer_sessions().and_then(|it| it.bots.as_ref());
            replies.is_some() && runtime.tools().contains(crate::session::search::TOOL_NAME)
        }))
    }
}

impl Sessions {
    pub(in crate::app::daemon_host) async fn check_lead(
        &self,
        lead: &SessionId,
    ) -> Result<(), RpcError> {
        let session = self.lead_recipient(lead).await?;
        // A turn may have started as the lead loaded. What else may have the
        // engine, such as the look for a quiet compaction, is waited for.
        if matches!(self.jobs.session_job(&session.id), SessionJob::Busy(_)) {
            return Err(busy());
        }
        let engine = session.engine.lock().await;
        session.check_builtin_lead(&engine).map(drop)
    }

    pub(super) async fn lead_recipient(
        &self,
        lead: &SessionId,
    ) -> Result<std::sync::Arc<LoadedSession>, RpcError> {
        let id = parse_session(lead)?;
        let job = match self.jobs.session_job(&id) {
            SessionJob::Last(job) => job,
            SessionJob::Busy(_) => return Err(busy()),
            SessionJob::New => return Err(not_lead()),
        };
        if !job
            .agent
            .as_ref()
            .is_some_and(|agent| agent.id == LEAD_AGENT_ID && agent.engine == AgentRuntime::Rho)
        {
            return Err(not_lead());
        }
        if self.takes_no_daemon_turns(&id) {
            return Err(not_lead());
        }
        self.session_unattended(&id, OpenedFor::DaemonTurn).await
    }

    /// No await between the final authority check and starting the turn.
    pub(super) fn deliver_to_lead(
        &self,
        session: &std::sync::Arc<LoadedSession>,
        claim: impl FnOnce(/*has_reply*/ bool) -> Result<String, RpcError>,
    ) -> Result<(), RpcError> {
        let started = self.start_bot_turn(session, Asker::Other, /*key*/ None, || {
            // Under the turn lock, after any reopen or agent change.
            if self.takes_no_daemon_turns(&session.id) {
                return Err(not_lead());
            }
            let has_reply =
                session.check_builtin_lead(&*session.engine.try_lock().map_err(|_| busy())?)?;
            let request = claim(has_reply)?;
            // Discord origin keeps the prompt out of slash command resolution.
            // The framed request itself carries the attribution.
            let message = DiscordMessage::new("Discord", &request, /*bot*/ false);
            let origin = MessageOrigin::discord(
                "",
                "Discord",
                "",
                vec![message],
                /*older_left_out*/ false,
            );
            Ok(Some(AskedTurn {
                prompt: request,
                images: Vec::new(),
                origin,
            }))
        })?;
        started.map(drop).ok_or_else(busy)
    }
}

#[cfg(test)]
#[path = "bot_lead_tests.rs"]
mod tests;
