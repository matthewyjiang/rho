//! A linked machine's session calls (`docs/mesh.md`), each held to what
//! this machine lets it do here, read from its link when the call comes, so
//! a changed grant applies to the next call and an unlinked machine's calls
//! are refused:
//!
//! - With sessions off it may only list, read, search and wait for
//!   sessions.
//! - A session it starts works in one of its folders, and in one its call
//!   names for its caller, in no worktree while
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
//! A prompt that starts work of its bot ([`SessionPromptQuery::for_bot`])
//! names no sender, and only a session it started here takes one.
//!
//! It starts a session with no session of its own in the call, as an
//! outside agent's call there does, by naming itself
//! ([`SessionNewQuery::started_by_machine`]), which the session's job
//! records. The session is held as one its sessions start is, and no turn
//! of it owes a notice: the outside agent learns how its turns end by
//! waiting on it.

use std::{path::Path, sync::Arc};

use rho_protocol::{
    methods::{
        SESSION_ANSWER_QUESTION, SESSION_ANSWER_QUESTION_BY_AGENT, SESSION_CANCEL, SESSION_NEW,
        SESSION_PROMPT, SESSION_QUEUE_READ, SESSION_QUEUE_REMOVE, SESSION_STEER,
    },
    BotLinkedFolderParams, BotLinkedFolderResponse, BotLinkedReadParams, BotLinkedReadResponse,
    ContentBlock, DaemonId, DaemonIdentity, ErrorCode, LinkGrant, LinkedService, MachineStarter,
    RpcError, SessionAddress, SessionAnswerQuestionByAgentParams,
    SessionAnswerQuestionByAgentResponse, SessionAnswerQuestionParams,
    SessionAnswerQuestionResponse, SessionCancelParams, SessionCancelResponse,
    SessionEvidenceParams, SessionEvidenceResponse, SessionGrant, SessionId, SessionNewQuery,
    SessionNewResponse, SessionPromptAnswer, SessionPromptQuery, SessionQueueMessageParams,
    SessionQueueReadResponse, SessionQueueRemoveResponse, SessionSteerQuery, SessionSteerResponse,
};

use super::{load_links, Mesh};
use crate::app::daemon_host::{
    auth::off_workers,
    sessions::{Asker, Opener, RemoteStarter, SessionLimit, Sessions, Workspace},
};
use rho_bot::FirstMessage;
use rho_other_agents::{
    grant_limits::{ModeCap, Workspaces},
    permission::PermissionMode,
};
use rho_sessions::{app::session_address::Addressed, caller_context::CallerContext};

/// What a linked machine may do with the sessions here.
pub(super) enum Allowed {
    /// Start and drive them, within this limit.
    Within(SessionLimit),
    /// Only list and read them.
    SessionsOff {
        /// What this machine calls it.
        machine: String,
    },
}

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
        let sessions = self.driven(peer, method)?;
        let limit = limit_now(&peer.id, &peer.name, method).await?;
        Ok((sessions, limit))
    }

    /// [`Self::driving`], where a grant that turned sessions off is an answer.
    pub(super) async fn may_drive(
        &self,
        peer: &DaemonIdentity,
        method: &'static str,
    ) -> Result<(&Arc<Sessions>, Allowed), RpcError> {
        let sessions = self.driven(peer, method)?;
        let allowed = allowed_now(&peer.id, &peer.name, method).await?;
        Ok((sessions, allowed))
    }

    /// The sessions this daemon runs, if it runs any.
    fn driven(&self, peer: &DaemonIdentity, method: &str) -> Result<&Arc<Sessions>, RpcError> {
        match &self.this {
            Some(this) => Ok(&this.sessions),
            None => Err(refused(&peer.name, method, "this daemon runs no sessions")),
        }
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

/// The limit within which `peer`, called `name` until its link is found, may
/// drive this machine's sessions with `method`, read from its link now.
/// Refused when it is no longer linked, or its grant turned sessions off.
pub(in crate::app::daemon_host) async fn limit_now(
    peer: &DaemonId,
    name: &str,
    method: &'static str,
) -> Result<SessionLimit, RpcError> {
    match allowed_now(peer, name, method).await? {
        Allowed::Within(limit) => Ok(limit),
        Allowed::SessionsOff { machine } => Err(sessions_off(&machine, method)),
    }
}

/// [`limit_now`], where a grant that turned sessions off is an answer.
async fn allowed_now(
    peer: &DaemonId,
    name: &str,
    method: &'static str,
) -> Result<Allowed, RpcError> {
    let refused = |machine: &str, why: &str| refused(machine, method, why);
    let links = off_workers(load_links).await??;
    let Ok(link) = links.find(peer.as_str()) else {
        return Err(refused(name, "it is no longer linked with this machine"));
    };
    let refused = |why| refused(&link.name, why);
    let LinkGrant {
        sessions: allowed,
        max_permission_mode,
        folders,
        ..
    } = link.may_here.clone();
    if !allowed {
        let machine = link.name.clone();
        return Ok(Allowed::SessionsOff { machine });
    }
    let max_mode = PermissionMode::try_from(max_permission_mode)
        .map_err(|_| refused("its grant names a permission mode this rho does not know"))?;
    Ok(Allowed::Within(SessionLimit {
        peer: peer.clone(),
        machine: link.name.clone(),
        call: method,
        max_mode,
        workspaces: folders.map_or(Workspaces::Any, Workspaces::Only),
        sender: None,
    }))
}

fn sessions_off(machine: &str, method: &str) -> RpcError {
    refused(
        machine,
        method,
        "this machine lets it list and read sessions, not start or drive them",
    )
}

fn refused(machine: &str, method: &str, why: &str) -> RpcError {
    RpcError::new(
        ErrorCode::NotForLinkedMachines,
        format!("{machine} may not call {method} here: {why}"),
    )
}

impl LinkedService for Mesh {
    /// All but the private chat of this machine's bot. What the chat starts
    /// there still tells it how it ended: that comes as a notice.
    /// The folder tells, so an earlier chat stays private too, and one whose
    /// bot's record can't be read.
    fn shows_in(&self, folder: &Path) -> bool {
        let this = self.this.as_ref();
        this.is_none_or(|this| !this.sessions.is_chat_folder(folder))
    }

    async fn shows(&self, session: &SessionId) -> bool {
        let Some(this) = &self.this else {
            return true;
        };
        let folder = this.sessions.folder_of(session).await;
        folder.is_ok_and(|folder| self.shows_in(&folder))
    }

    async fn new_session(
        &self,
        peer: &DaemonIdentity,
        mut query: SessionNewQuery,
    ) -> Result<SessionNewResponse, RpcError> {
        let (sessions, limit) = self.driving(peer, SESSION_NEW).await?;
        // A session has one starter: a session of the linked machine, that
        // machine itself, or, as no rho sends, none named.
        let starter = match (query.started_by.take(), query.started_by_machine.take()) {
            (Some(session), None) => RemoteStarter::Session(self.peers_session(peer, session)?),
            (None, Some(machine)) => RemoteStarter::Machine(peers_machine(peer, machine)?),
            (None, None) => RemoteStarter::Unnamed,
            (Some(_), Some(_)) => {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "started_by and started_by_machine each name a session's starter; send one",
                ));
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
        // And in the folders its caller may reach here, which that machine
        // names as this one's paths without resolving them: an MCP server
        // token's `--machine NAME:PATH`. Held as named, not resolved, since
        // that machine holds every later call on the session to them so,
        // against the workspace this one resolved.
        if let Some(asked) = &params.grant {
            let folders = Workspaces::from(asked.workspaces.clone());
            if let Workspaces::Only(roots) = &folders {
                if !folders.allows(&params.cwd) {
                    return Err(limit.refused(format!(
                        "{} is outside the folders its caller may reach here ({}), as this machine resolves its paths; name them as it resolves them",
                        params.cwd.display(),
                        roots
                            .iter()
                            .map(|root| root.display().to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )));
                }
            }
        }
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
        // A machine that starts a session itself is owed no notice of its
        // turns, as no session there would take one: this log, naming the
        // starter, is the one place that says so.
        let starter_logged = format!("{starter:?}");
        let opened = sessions
            .open_new_for(query, Opener::LinkedMachine(starter))
            .await?;
        tracing::info!(target: "rho_coding_agent::app::daemon_host::mesh::linked",
            machine = %limit.machine,
            daemon = %peer.id,
            session = %opened.session,
            mode = ?opened.options.permission_mode.current,
            starter = %starter_logged,
            "a linked machine started a session"
        );
        Ok(opened)
    }

    async fn prompt(
        &self,
        peer: &DaemonIdentity,
        mut query: SessionPromptQuery,
    ) -> Result<SessionPromptAnswer, RpcError> {
        let (sessions, mut limit) = self.driving(peer, SESSION_PROMPT).await?;
        if query.for_bot.is_some() && query.from_address.is_some() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "from_address and for_bot each say whose prompt it is; send one",
            ));
        }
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
        // Written here, so that the model gets what the person reads.
        if let Some(work) = query.for_bot.take() {
            let first = FirstMessage::from_linked(*work, &limit.machine);
            query.params.content = vec![ContentBlock::Text { text: first.prompt }];
            query.for_bot = Some(Box::new(first.work));
        }
        sessions.prompt_within(query, Some(&limit)).await
    }

    async fn read_queued(
        &self,
        peer: &DaemonIdentity,
        params: SessionQueueMessageParams,
    ) -> Result<SessionQueueReadResponse, RpcError> {
        let (sessions, limit) = self.driving(peer, SESSION_QUEUE_READ).await?;
        sessions.reached_by(&params.session, &limit).await?;
        let asker = Asker::Machine(peer.id.clone());
        sessions.read_queued(&params.session, &params.turn, &asker)
    }

    async fn remove_queued(
        &self,
        peer: &DaemonIdentity,
        params: SessionQueueMessageParams,
    ) -> Result<SessionQueueRemoveResponse, RpcError> {
        let (sessions, limit) = self.driving(peer, SESSION_QUEUE_REMOVE).await?;
        sessions.reached_by(&params.session, &limit).await?;
        let asker = Asker::Machine(peer.id.clone());
        sessions
            .remove_queued(&params.session, &params.turn, &asker)
            .await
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

    async fn done(
        &self,
        peer: &DaemonIdentity,
        session: SessionId,
        by: SessionId,
    ) -> Result<rho_protocol::SessionMarkResponse, RpcError> {
        let (sessions, limit) = self.driving(peer, rho_protocol::SESSION_MARK).await?;
        sessions.reached_by(&session, &limit).await?;
        let by = self.peers_session(peer, SessionAddress::new(peer.id.clone(), by))?;
        sessions.done_by(&session, by).await
    }

    async fn cancel(
        &self,
        peer: &DaemonIdentity,
        params: SessionCancelParams,
    ) -> Result<SessionCancelResponse, RpcError> {
        let (sessions, limit) = self.driving(peer, SESSION_CANCEL).await?;
        sessions.reached_by(&params.session, &limit).await?;
        sessions.cancel(params.into()).await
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

    /// A read, which no grant withholds, as it lists and reads every session
    /// here.
    async fn session_evidence(
        &self,
        peer: &DaemonIdentity,
        params: SessionEvidenceParams,
    ) -> Result<SessionEvidenceResponse, RpcError> {
        let Some(this) = &self.this else {
            return Err(RpcError::new(
                ErrorCode::NotForLinkedMachines,
                format!(
                    "{} finds no sessions here: this daemon runs none",
                    peer.name
                ),
            ));
        };
        this.sessions.evidence(params).await
    }

    async fn bot_folder(
        &self,
        peer: &DaemonIdentity,
        params: BotLinkedFolderParams,
    ) -> Result<BotLinkedFolderResponse, RpcError> {
        self.folder_for_bot(peer, params).await
    }

    async fn bot_read(
        &self,
        peer: &DaemonIdentity,
        params: BotLinkedReadParams,
    ) -> Result<BotLinkedReadResponse, RpcError> {
        self.read_for_bot(peer, params).await
    }
}

/// `starter`, which `peer` names as itself starting a session: refused when
/// it names another machine, or a label no rho sends. The label is an MCP
/// server token's name there, held to the same rule as here
/// (`http_guard::validate_name`), so a session list shows it plainly: no
/// characters that would make it read as another label.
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
        crate::app::http_guard::validate_name("the starting token's", via).map_err(|error| {
            RpcError::new(
                ErrorCode::InvalidParams,
                format!("{} started a session: {error}", peer.name),
            )
        })?;
    }
    Ok(starter)
}

/// The grant a linked machine's call names, or none, held to `limit`'s.
fn bounded(asked: Option<SessionGrant>, limit: &SessionLimit) -> SessionGrant {
    let asked = asked.map_or(CallerContext::ROOT, CallerContext::from);
    asked.within(&limit.grant()).into()
}
