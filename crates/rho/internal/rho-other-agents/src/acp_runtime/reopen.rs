//! Reopening the agent's v1 session in a new process: with `session/resume`
//! where the agent offers it, else with `session/load`, whose replay of the
//! conversation never reaches the run.

use super::{
    handshake::{bounded_by, SetUp},
    policy::{AcpAgentPolicy, NestedAgents},
};
use agent_client_protocol::{
    v1::schema::{AgentCapabilities, LoadSessionRequest, McpServer, ResumeSessionRequest},
    v1::{ActiveSession, ConnectionTo, Dispatch},
    Agent, Error,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

/// The request that reopens a session of this agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reopen {
    /// `session/resume`: nothing replays.
    Resume,
    /// `session/load`: the agent replays the conversation, then answers.
    Load,
}

impl Reopen {
    /// How an agent of `capabilities` reopens a session: rho keeps its own
    /// transcript, so without a replay if it can. `None` if it cannot.
    pub(super) fn offered(capabilities: &AgentCapabilities) -> Option<Self> {
        if capabilities.session_capabilities.resume.is_some() {
            Some(Self::Resume)
        } else if capabilities.load_session {
            Some(Self::Load)
        } else {
            None
        }
    }

    pub(super) fn method(self) -> &'static str {
        match self {
            Self::Resume => "session/resume",
            Self::Load => "session/load",
        }
    }
}

/// Whether a `session/load` is replaying the conversation. The SDK queues
/// replayed updates on the session with those that follow the answer, and
/// nothing there tells them apart, so they are dropped as the dispatch loop
/// reads them, in the order the agent sent them.
#[derive(Clone, Default)]
pub(super) struct Replay(Arc<AtomicBool>);

impl Replay {
    /// Called for every message the connection reads, in order. `true` for
    /// a replayed update, which the caller drops. The answer to
    /// `session/load` ends the replay.
    pub(super) fn drops(&self, message: &Dispatch) -> bool {
        match message {
            Dispatch::Notification(update) => {
                update.method() == "session/update" && self.0.load(Ordering::SeqCst)
            }
            Dispatch::Response(_, answered) => {
                if answered.method() == Reopen::Load.method() {
                    self.0.store(false, Ordering::SeqCst);
                }
                false
            }
            Dispatch::Request(..) => false,
        }
    }
}

/// Reopens the agent's session `id` as `how` says, in `cwd` with
/// `added_dirs` beside it, within the policy's step budget. The inner error
/// is the agent's own refusal.
pub(super) async fn reopen<P: AcpAgentPolicy>(
    cx: &ConnectionTo<Agent>,
    how: Reopen,
    id: &str,
    (cwd, added_dirs): (&Path, Vec<PathBuf>),
    mcp_servers: Vec<McpServer>,
    policy: &Mutex<P>,
    replay: &Replay,
) -> Result<Result<(ActiveSession<'static, Agent>, SetUp), Error>, Error> {
    // A v1 agent reports no children it starts.
    let nested = NestedAgents::Off;
    bounded_by(policy, how.method(), async {
        Ok(match how {
            Reopen::Resume => {
                let meta = policy.lock().expect("ACP policy").session_meta(nested);
                let request = ResumeSessionRequest::new(id.to_owned(), cwd)
                    .meta(meta)
                    .additional_directories(added_dirs)
                    .mcp_servers(mcp_servers);
                let resumed = cx.resume_session_from(request).block_task();
                let setup = resumed.start_session().await;
                setup.map(|setup| (setup.session, setup.response.into()))
            }
            Reopen::Load => {
                let meta = policy.lock().expect("ACP policy").load_meta(nested);
                let request = LoadSessionRequest::new(id.to_owned(), cwd)
                    .meta(meta)
                    .additional_directories(added_dirs)
                    .mcp_servers(mcp_servers);
                replay.0.store(true, Ordering::SeqCst);
                let loaded = cx.load_session_from(request).block_task();
                let setup = loaded.start_session().await;
                setup.map(|setup| (setup.session, setup.response.into()))
            }
        })
    })
    .await
}

#[cfg(test)]
#[path = "reopen_tests.rs"]
mod tests;
