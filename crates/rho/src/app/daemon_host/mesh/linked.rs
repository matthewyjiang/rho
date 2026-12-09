//! A linked machine's session calls (`docs/mesh.md`), each held to what
//! this machine lets it do here, read from its link when the call comes, so
//! a changed grant applies to the next call and an unlinked machine's calls
//! are refused:
//!
//! - With sessions off it may only list, read and wait for sessions.
//! - A session it starts works in one of its folders, in no worktree while
//!   its folders are limited, with no parent here, and opens in no more
//!   permissive a mode than its grant allows: one opening in more is put in
//!   the most permissive mode it offers within that, or deleted when it
//!   cannot be put in one.
//! - It prompts, steers and answers only a session in its folders running
//!   within that mode, so a session a person here raised above it is out of
//!   its reach; a prompt reopens no session outside its folders. It
//!   cancels any session in its folders, which only stops work.
//! - What it starts or prompts may itself start sessions only one level
//!   deeper, in its folders, in no more permissive a mode, and on this
//!   machine alone ([`SessionLimit::grant`]): the line carries the linked
//!   machine as its origin, so a link is never chained through a second.
//! - It answers only the questions of sessions it started, by a session of
//!   its own or as itself.
//!
//! It names only its own sessions: as the session that starts a session
//! here ([`SessionNewQuery::started_by`]), which the session's job records,
//! and as the sender of a prompt or steer
//! ([`SessionPromptQuery::from_address`]), whose turn then owes it the
//! notice of its end. One naming another machine's session is refused, and
//! a session of this machine it names, as a bare `from`, is ignored.
//!
//! It starts a session with no session of its own in the call, as an
//! outside agent's call there does, by naming itself
//! ([`SessionNewQuery::started_by_machine`]), which the session's job
//! records. The session is held as one its sessions start is, and no turn
//! of it owes a notice: the outside agent learns how its turns end by
//! waiting on it.

use std::sync::Arc;

use rho_protocol::{
    methods::{
        SESSION_ANSWER_QUESTION, SESSION_ANSWER_QUESTION_BY_AGENT, SESSION_CANCEL, SESSION_NEW,
        SESSION_PROMPT, SESSION_STEER,
    },
    DaemonIdentity, ErrorCode, LinkGrant, LinkedService, MachineStarter, RpcError, SessionAddress,
    SessionAnswerQuestionByAgentParams, SessionAnswerQuestionByAgentResponse,
    SessionAnswerQuestionParams, SessionAnswerQuestionResponse, SessionCancelParams,
    SessionCancelResponse, SessionGrant, SessionNewQuery, SessionNewResponse, SessionPromptAnswer,
    SessionPromptQuery, SessionSteerQuery, SessionSteerResponse,
};

use super::{load_links, Mesh};
use crate::{
    app::{
        daemon_host::{
            auth::off_workers,
            sessions::{RemoteStarter, SessionLimit, Sessions, Workspace},
        },
        mesh::addressed::Addressed,
    },
    caller_context::{CallerContext, ModeCap, Workspaces},
    permission::PermissionMode,
};

impl Mesh {
    /// The sessions `peer` may drive with `method`, and the limit it drives
    /// them within, read from its link now. Refused when this daemon runs
    /// no sessions, when `peer` is no longer linked, or when its grant
    /// turned sessions off.
    async fn driving(
        &self,
        peer: &DaemonIdentity,
        method: &'static str,
    ) -> Result<(&Arc<Sessions>, SessionLimit), RpcError> {
        let refused = |machine: &str, why: &str| {
            RpcError::new(
                ErrorCode::NotForLinkedMachines,
                format!("{machine} may not call {method} here: {why}"),
            )
        };
        let Some(this) = &self.this else {
            return Err(refused(&peer.name, "this daemon runs no sessions"));
        };
        let links = off_workers(load_links).await??;
        let Ok(link) = links.find(peer.id.as_str()) else {
            return Err(refused(
                &peer.name,
                "it is no longer linked with this machine",
            ));
        };
        let refused = |why| refused(&link.name, why);
        let LinkGrant {
            sessions: allowed,
            max_permission_mode,
            folders,
            ..
        } = link.may_here.clone();
        if !allowed {
            return Err(refused(
                "this machine lets it list and read sessions, not start or drive them",
            ));
        }
        let max_mode = PermissionMode::try_from(max_permission_mode)
            .map_err(|_| refused("its grant names a permission mode this rho does not know"))?;
        let limit = SessionLimit {
            peer: peer.id.clone(),
            machine: link.name.clone(),
            call: method,
            max_mode,
            workspaces: folders.map_or(Workspaces::Any, Workspaces::Only),
            sender: None,
        };
        Ok((&this.sessions, limit))
    }

    /// How this machine names `session`, which `peer` names as one of its
    /// own: refused when it names another machine.
    fn peers_session(
        &self,
        peer: &DaemonIdentity,
        session: SessionAddress,
    ) -> Result<Addressed, RpcError> {
        let this = self.this.as_ref().map(|this| &this.machine);
        match this {
            Some(this) if session.machine == peer.id => this
                .addressed(session)
                .ok_or_else(|| RpcError::new(ErrorCode::InvalidParams, "the session id is empty")),
            _ => Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "{} named session {} of another machine as its own",
                    peer.name, session.session
                ),
            )),
        }
    }
}

impl LinkedService for Mesh {
    async fn new_session(
        &self,
        peer: &DaemonIdentity,
        mut query: SessionNewQuery,
    ) -> Result<SessionNewResponse, RpcError> {
        let (sessions, limit) = self.driving(peer, SESSION_NEW).await?;
        let starter = match (query.started_by.take(), query.started_by_machine.take()) {
            (Some(session), None) => {
                Some(RemoteStarter::Session(self.peers_session(peer, session)?))
            }
            (None, Some(machine)) => Some(RemoteStarter::Machine(peers_machine(peer, machine)?)),
            (None, None) => None,
            (Some(_), Some(_)) => {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "a session has one starter: a session of the linked machine, or that machine",
                ))
            }
        };
        let params = &mut query.params;
        if params.parent.is_some() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "a linked machine's session has no parent on this machine",
            ));
        }
        if params.worktree && matches!(limit.workspaces, Workspaces::Only(_)) {
            return Err(
                limit.refused("a worktree lies outside the folders this machine lets it work in")
            );
        }
        // Opened where it was checked.
        params.cwd = Workspace::parse("cwd", &params.cwd)?.path().to_path_buf();
        limit.reach(&params.cwd)?;
        for folder in &params.setup.additional_directories {
            limit.reach(folder)?;
        }
        if !params.setup.mcp_servers.is_empty()
            && !ModeCap(limit.max_mode).allows(PermissionMode::Bypass)
        {
            return Err(limit.refused(format!(
                "its MCP servers would run commands here, which its sessions' {} mode does not let them",
                limit.max_mode.as_str()
            )));
        }
        // Its grant carries the mode cap, so it opens within it.
        params.grant = Some(bounded(params.grant.take(), &limit));
        let by_machine = match &starter {
            Some(RemoteStarter::Machine(machine)) => Some(machine.via.clone()),
            Some(RemoteStarter::Session(_)) | None => None,
        };
        let opened = sessions.open_new_for(query, starter).await?;
        let (machine, daemon, session, mode) = (
            &limit.machine,
            &peer.id,
            &opened.session,
            opened.options.permission_mode.current,
        );
        match by_machine {
            // Its turns owe that machine no notice: no session there would
            // take it. This is the one place that says so.
            Some(via) => tracing::info!(
                %machine, %daemon, %session, ?mode, ?via,
                "a linked machine started a session with no session of its own; no notice of its turns goes there, as its starter waits on them"
            ),
            None => tracing::info!(
                %machine, %daemon, %session, ?mode,
                "a linked machine started a session"
            ),
        }
        Ok(opened)
    }

    async fn prompt(
        &self,
        peer: &DaemonIdentity,
        mut query: SessionPromptQuery,
    ) -> Result<SessionPromptAnswer, RpcError> {
        let (sessions, mut limit) = self.driving(peer, SESSION_PROMPT).await?;
        limit.sender = query
            .from_address
            .take()
            .map(|session| self.peers_session(peer, session))
            .transpose()?;
        // Before the prompt reopens the session, which starts its tools: a
        // session outside the folders is refused unopened. Its mode is known
        // only once it is open.
        sessions.reached_by(&query.params.session, &limit).await?;
        query.from = None;
        query.params.grant = Some(bounded(query.params.grant.take(), &limit));
        sessions.prompt_within(query, Some(&limit)).await
    }

    async fn steer(
        &self,
        peer: &DaemonIdentity,
        mut query: SessionSteerQuery,
    ) -> Result<SessionSteerResponse, RpcError> {
        let (sessions, mut limit) = self.driving(peer, SESSION_STEER).await?;
        limit.sender = query
            .from_address
            .take()
            .map(|session| self.peers_session(peer, session))
            .transpose()?;
        query.from = None;
        sessions.steer_within(query, Some(&limit)).await
    }

    async fn cancel(
        &self,
        peer: &DaemonIdentity,
        params: SessionCancelParams,
    ) -> Result<SessionCancelResponse, RpcError> {
        let (sessions, limit) = self.driving(peer, SESSION_CANCEL).await?;
        sessions.reached_by(&params.session, &limit).await?;
        sessions.cancel(params).await
    }

    async fn answer_question(
        &self,
        peer: &DaemonIdentity,
        params: SessionAnswerQuestionParams,
    ) -> Result<SessionAnswerQuestionResponse, RpcError> {
        let (sessions, mut limit) = self.driving(peer, SESSION_ANSWER_QUESTION).await?;
        // It answers as its own session, which it names by id.
        limit.sender = Some(self.peers_session(
            peer,
            SessionAddress::new(peer.id.clone(), params.by.clone()),
        )?);
        sessions.answer_question_within(params, Some(&limit)).await
    }

    async fn answer_question_by_agent(
        &self,
        peer: &DaemonIdentity,
        params: SessionAnswerQuestionByAgentParams,
    ) -> Result<SessionAnswerQuestionByAgentResponse, RpcError> {
        let (sessions, limit) = self.driving(peer, SESSION_ANSWER_QUESTION_BY_AGENT).await?;
        sessions
            .answer_question_by_agent_within(params, Some(&limit))
            .await
    }
}

/// The most characters of [`MachineStarter::via`] this machine keeps.
//
// The label is an MCP server token's name on the starting machine, which
// that machine holds to `http_guard::NAME_MAX` (64) characters; a longer one
// is no rho's, and a session list shows it.
const MAX_VIA_CHARS: usize = crate::app::http_guard::NAME_MAX;

/// `starter`, which `peer` names as itself starting a session: refused when
/// it names another machine, or a label no rho sends.
fn peers_machine(
    peer: &DaemonIdentity,
    starter: MachineStarter,
) -> Result<MachineStarter, RpcError> {
    if starter.machine != peer.id {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!(
                "{} named machine {} as the one starting a session",
                peer.name, starter.machine
            ),
        ));
    }
    if let Some(via) = &starter.via {
        let chars = via.chars().count();
        if chars == 0 || chars > MAX_VIA_CHARS || via.chars().any(char::is_control) {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "{} started a session via {via:?}; that label must be 1 to MAX_VIA_CHARS ({MAX_VIA_CHARS}) characters, none of them control characters, and has {chars}",
                    peer.name
                ),
            ));
        }
    }
    Ok(starter)
}

/// The grant a linked machine's call names, or none, held to `limit`'s.
fn bounded(asked: Option<SessionGrant>, limit: &SessionLimit) -> SessionGrant {
    let asked = asked.map_or(CallerContext::ROOT, CallerContext::from);
    asked.within(&limit.grant()).into()
}
