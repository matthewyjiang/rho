//! The fake agent's `session/load`: it replays, answers, and plays on
//! ([`super::Script::load`]).

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_client_protocol::{
    v1::schema::{
        LoadSessionRequest, LoadSessionResponse, SessionConfigOption, SessionNotification,
        SessionUpdate,
    },
    v1::{ConnectionTo, Responder},
    Client, Error,
};
use serde::{Deserialize, Serialize};

use super::{
    record_request, session_modes, stdio_mcp, stdio_mcp::SharedStdio, Record, StdioMcpScript, Step,
};

/// How the agent answers `session/load`.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct LoadScript {
    /// Refuse it with this error, and replay nothing.
    #[serde(default)]
    pub(crate) refuse: Option<Error>,
    /// How long it takes before it does anything.
    #[serde(default)]
    pub(crate) takes: Duration,
    /// The conversation so far, sent before the answer.
    #[serde(default)]
    pub(crate) replay: Vec<SessionUpdate>,
    /// Sent right after the answer, before any prompt.
    #[serde(default)]
    pub(crate) after_answer: Vec<SessionUpdate>,
    /// Played, instead of [`super::Script::turns`], in the process that
    /// loaded its session.
    pub(crate) turns: Vec<Vec<Step>>,
}

/// What answering a `session/load` takes of the agent.
pub(super) struct Loader {
    pub(super) script: Option<LoadScript>,
    pub(super) record: Arc<Mutex<Record>>,
    /// The turns the agent's prompts play.
    pub(super) turns: Arc<Mutex<VecDeque<Vec<Step>>>>,
    pub(super) modes: Vec<String>,
    pub(super) config_options: Vec<SessionConfigOption>,
    pub(super) stdio: SharedStdio,
    pub(super) stdio_script: Option<StdioMcpScript>,
}

impl Loader {
    pub(super) fn answer(
        &self,
        request: LoadSessionRequest,
        responder: Responder<LoadSessionResponse>,
        cx: &ConnectionTo<Client>,
    ) -> Result<(), Error> {
        record_request(&self.record, "session/load", &request);
        let Some(script) = self.script.clone() else {
            return responder.respond_with_error(Error::method_not_found());
        };
        if let Some(refusal) = script.refuse {
            return responder.respond_with_error(refusal);
        }
        *self.turns.lock().expect("script turns") = script.turns.into();
        let response = LoadSessionResponse::new()
            .modes(session_modes(&self.modes))
            .config_options((!self.config_options.is_empty()).then(|| self.config_options.clone()));
        let (stdio, record) = (Arc::clone(&self.stdio), Arc::clone(&self.record));
        let stdio_script = self.stdio_script.clone();
        let connection = cx.clone();
        // Off the dispatch loop, as the stdio server's start waits on Rho.
        cx.spawn(async move {
            tokio::time::sleep(script.takes).await; // timing-ok: only a paused-clock test sets it
            if let Some(script) = stdio_script {
                stdio_mcp::start(&stdio, &record, &request.mcp_servers, script).await?;
            }
            let send = |updates: Vec<SessionUpdate>| {
                updates.into_iter().try_for_each(|update| {
                    connection.send_notification(SessionNotification::new(
                        request.session_id.clone(),
                        update,
                    ))
                })
            };
            send(script.replay)?;
            responder.respond(response)?;
            send(script.after_answer)
        })
    }
}
