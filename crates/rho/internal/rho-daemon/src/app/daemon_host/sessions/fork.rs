//! Forks (`rho/session/fork`): a side conversation a client opens beside a
//! saved session, such as to ask about the work while that session goes on
//! with it.
//!
//! A fork is a new session that starts from the session's conversation as
//! last saved, which a turn under way saves at every step, and never writes
//! back to it. It runs in the session's workspace as the agent the session
//! was saved as, with the parts it leaves out, the directories it adds, its
//! model, and its prompt cache key, so its requests start with the same
//! tools, system prompt, and conversation, which a provider's prompt cache
//! can serve. A fork's own setup, such as its client's MCP servers, is its
//! request's, as for any new session.
//!
//! The session may still be working in the same workspace, so the fork
//! opens in supervised mode: reads are free, and an edit or a command waits
//! for the person's approval. A session saved in plan mode forks in plan
//! mode, which edits nothing either and keeps the session's tools. The
//! fork's first model turn also tells the model that it is a fork and must
//! leave the workspace alone. Neither changes the tools or system prompt
//! the cache serves: supervised mode adds no tool, and the word to the
//! model goes ahead of the person's first message. That word is held in
//! memory (see `held_context.rs`), so a fork unloaded before its first
//! model turn runs, as after a lone `/compact`, reopens without it, still
//! supervised.
//!
//! A fork's file records its origin as a fork, which person-facing
//! listings leave out, and the session as the one that started it, so
//! deleting the session deletes it (see `catalog.rs`). A fork is not forked
//! again, and neither are subagents', workflow nodes', or sessions rebound
//! to another agent with `/agent:`, whose files do not keep everything a
//! fork would need to run as they do. A session whose worktree the daemon
//! removed (see `worktree.rs`) forks once a reopen has restored it, and an
//! unloaded fork of it reopens only then too: the worktree is the session's
//! job's, not the fork's.

use rho_protocol::{
    ErrorCode, RpcError, SessionCapability, SessionForkParams, SessionForkResponse,
};

use super::{
    capabilities,
    grant::{self, OpenWith},
    open::{config_for_new, open_session, OpenedSession, Opening, OpensUnder},
    reopen::FirstTurn,
    reopen::{parse_session, saved_session, SavedFor},
    Admission, JobId, JobRecord, Keeping, Opener, SessionJobRecord, Sessions,
};
use crate::app::daemon_host::wire::session_to_wire;
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_sessions::{
    app::prompt_content::PromptContext,
    session::{Session as StoredSession, SessionOrigin},
};

/// What a fork's first model turn tells the model, ahead of the person's
/// message. Its model copy stays in the fork's conversation, so later turns
/// and a reopened fork keep it.
const MODEL_CONTEXT: &str = "\
You are in a side chat: a fork of the conversation above, which the user \
opened to ask about it. The original session may still be running in the same \
workspace, and nothing you do here reaches it. Answer the user's questions. Do \
not continue or redo the original session's task, and do not modify the \
workspace: no file edits and no commands that change files or state. Reading \
the workspace is fine.";

impl Sessions {
    /// Opens a fork of the saved session `params` names, with the client's
    /// `setup`, and registers the job of its turns, which start at once, as
    /// a new session's with no parent do.
    pub(in crate::app::daemon_host) async fn fork(
        &self,
        params: SessionForkParams,
    ) -> Result<SessionForkResponse, RpcError> {
        let SessionForkParams {
            session: source,
            environment,
            setup,
        } = params;
        let _open = self.begin_open();
        self.refuse_when_stopping()?;
        let source = parse_session(&source)?;
        // Held until the fork is loaded, so a delete of the session, which
        // takes this lock, finds the fork and deletes it too.
        let _source = self.reopening.lock(&source).await;
        let stored = saved_session(&source, SavedFor::Fork).await?;
        self.refuse_half_back(stored.cwd())?;
        self.check_bot_folder(stored.cwd(), &Opener::Client)?;
        // A session an agent of another runtime runs keeps its conversation
        // there, so no fork can start from it. A file that does not say what
        // runs it, or names a runtime this rho does not know, is left to the
        // open, which reads it too.
        let runtime = stored
            .runtime()
            .ok()
            .and_then(|runtime| AgentRuntime::try_from(runtime).ok())
            .unwrap_or(AgentRuntime::Rho);
        capabilities::require(runtime.into(), SessionCapability::SideChat)?;
        let opening = grant::opening(grant::asked(None, &environment)?, None);
        let mut with = OpenWith::under(opening, &environment, setup)?;
        if let Some(source) = self.loaded().get(&source) {
            with = with.told_in(source);
        }
        let global = config_for_new(&self.settings).await?;
        let job = JobId::generate();
        // Until its job names the folder.
        let _opening = rho_sessions::worktree::opening(stored.cwd());
        let choice = self.fork_choice(source.clone()).await?;
        let mut opened = open_session(
            Opening::Fork(stored),
            &with,
            &self.subagents,
            self.run_services(),
            &self.settings,
            global,
            OpensUnder {
                job: &job,
                remote_starter: None,
            },
        )
        .await?;
        // Held before the fork is added, so even a prompt from a client that
        // found it in the job list first sends it.
        if let super::engine::Engine::Rho(runtime) = &mut opened.engine {
            runtime.restore_child_choice(choice);
        }
        let opened = OpenedSession {
            held_context: PromptContext::of(MODEL_CONTEXT).into(),
            ..opened
        };
        let session = opened.engine.session_id().clone();
        let record = JobRecord {
            admission: Admission::Immediate,
            keeping: match opened.engine.persistence() {
                rho_sessions::session::SessionPersistence::Saved => Keeping::Stored,
                rho_sessions::session::SessionPersistence::Ephemeral => Keeping::MemoryOnly,
            },
            grant_limit: (!with.grant.is_root()).then(|| with.grant.clone()),
            grant: with.grant,
            ..JobRecord::new_session(
                job.clone(),
                opened.engine.workspace_root().to_path_buf(),
                session.clone(),
            )
        };
        let added = self
            .add(
                SessionJobRecord::Register(record),
                opened,
                FirstTurn::Daemon,
            )
            .await?;
        tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::fork", %session, %job, %source, "forked session");
        Ok(SessionForkResponse {
            session: session_to_wire(session),
            options: added.feed.options(),
        })
    }
}

/// Why a subagent's session is not forked.
pub(super) const SUBAGENTS: &str = "it is a subagent's session; prompt it instead";

/// The refusal to fork session `id`, for `why`.
pub(super) fn unforkable(id: &str, why: &str) -> RpcError {
    RpcError::new(
        ErrorCode::SessionOpenFailed,
        format!("could not fork session {id}: {why}"),
    )
}

/// Refuses to fork `stored`, whose origin is `origin`, when it is a fork
/// itself, a subagent's, or was rebound to another agent (see the module
/// docs). Blocking.
pub(super) fn refuse_unforkable(
    stored: &StoredSession,
    origin: Option<SessionOrigin>,
) -> Result<(), RpcError> {
    let refused = |why: String| Err(unforkable(stored.id(), &why));
    match origin {
        Some(SessionOrigin::Fork) => {
            return refused("it is a fork itself; fork the session it forks".to_owned());
        }
        Some(SessionOrigin::Subagent) => return refused(SUBAGENTS.to_owned()),
        Some(
            SessionOrigin::Interactive
            | SessionOrigin::Acp
            | SessionOrigin::Daemon
            | SessionOrigin::Run
            | SessionOrigin::WorkflowNode
            | SessionOrigin::Unknown,
        )
        | None => {}
    }
    match stored.delegated_agent_id() {
        Ok(None) => Ok(()),
        Ok(Some(agent)) => refused(format!(
            "it was switched to agent {agent:?} with /agent:, which a fork cannot run as yet"
        )),
        Err(error) => refused(format!("{error:#}")),
    }
}
