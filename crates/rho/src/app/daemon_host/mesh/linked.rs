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
//!   deeper and in its folders ([`SessionLimit::grant`]).
//!
//! It names no session of this machine as the sender of a prompt or steer:
//! its sessions are its machine's.

use std::sync::Arc;

use rho_protocol::{
    methods::{
        SESSION_ANSWER_QUESTION, SESSION_ANSWER_QUESTION_BY_AGENT, SESSION_CANCEL, SESSION_NEW,
        SESSION_PROMPT, SESSION_STEER,
    },
    DaemonIdentity, DeleteWork, ErrorCode, LinkGrant, LinkedService, RpcError,
    SessionAnswerQuestionByAgentParams, SessionAnswerQuestionByAgentResponse,
    SessionAnswerQuestionParams, SessionAnswerQuestionResponse, SessionCancelParams,
    SessionCancelResponse, SessionChange, SessionConfigureParams, SessionDeleteParams,
    SessionGrant, SessionNewQuery, SessionNewResponse, SessionPromptAnswer, SessionPromptQuery,
    SessionSteerQuery, SessionSteerResponse,
};

use super::{load_links, Mesh};
use crate::{
    app::daemon_host::{
        auth::off_workers,
        sessions::{SessionLimit, Sessions, Workspace},
    },
    caller_context::{CallerContext, Workspaces},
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
            machine: link.name.clone(),
            call: method,
            max_mode,
            workspaces: folders.map_or(Workspaces::Any, Workspaces::Only),
        };
        Ok((&this.sessions, limit))
    }
}

impl LinkedService for Mesh {
    async fn new_session(
        &self,
        peer: &DaemonIdentity,
        mut query: SessionNewQuery,
    ) -> Result<SessionNewResponse, RpcError> {
        let (sessions, limit) = self.driving(peer, SESSION_NEW).await?;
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
        if !params.setup.mcp_servers.is_empty() && !limit.allows_mode(PermissionMode::Bypass) {
            return Err(limit.refused(format!(
                "its MCP servers would run commands here, which its sessions' {} mode does not let them",
                limit.max_mode.as_str()
            )));
        }
        params.grant = Some(bounded(params.grant.take(), &limit));
        let mut opened = sessions.open_new(query).await?;
        if let Err(error) = cap_mode(sessions, &mut opened, &limit).await {
            // Left loaded, it would run above the cap for a person here.
            // Nothing has prompted it, but whatever it runs stops with it.
            let deleted = sessions
                .delete(SessionDeleteParams {
                    session: opened.session.clone(),
                    unless_attached: false,
                    work: DeleteWork::Stop,
                })
                .await;
            if let Err(failed) = deleted {
                tracing::warn!(
                    session = %opened.session,
                    "could not delete the session a linked machine opened above its mode: {}",
                    failed.message
                );
            }
            return Err(error);
        }
        tracing::info!(
            machine = %limit.machine,
            daemon = %peer.id,
            session = %opened.session,
            mode = ?opened.options.permission_mode.current,
            "a linked machine started a session"
        );
        Ok(opened)
    }

    async fn prompt(
        &self,
        peer: &DaemonIdentity,
        mut query: SessionPromptQuery,
    ) -> Result<SessionPromptAnswer, RpcError> {
        let (sessions, limit) = self.driving(peer, SESSION_PROMPT).await?;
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
        let (sessions, limit) = self.driving(peer, SESSION_STEER).await?;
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
        let (sessions, limit) = self.driving(peer, SESSION_ANSWER_QUESTION).await?;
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

/// Puts `opened`, a session a linked machine started, in a mode within
/// `limit`'s, when it opened in a more permissive one.
async fn cap_mode(
    sessions: &Sessions,
    opened: &mut SessionNewResponse,
    limit: &SessionLimit,
) -> Result<(), RpcError> {
    let mode = &opened.options.permission_mode;
    let Some(lowered) = within_cap(mode.current, &mode.available, limit)? else {
        return Ok(());
    };
    let configured = sessions
        .configure(SessionConfigureParams {
            session: opened.session.clone(),
            change: SessionChange::PermissionMode { mode: lowered },
        })
        .await?;
    opened.options = configured.options;
    Ok(())
}

/// The grant a linked machine's call names, or none, held to `limit`'s.
fn bounded(asked: Option<SessionGrant>, limit: &SessionLimit) -> SessionGrant {
    let asked = asked.map_or(CallerContext::ROOT, CallerContext::from);
    asked.within(&limit.grant()).into()
}

/// The mode a session opened in `current`, offering `available`, is put in
/// to run within `limit`: none when `current` already is, else the most
/// permissive of `available` within it. Refused when it offers none, or
/// runs in a mode this rho does not know.
fn within_cap(
    current: rho_protocol::PermissionMode,
    available: &[rho_protocol::PermissionMode],
    limit: &SessionLimit,
) -> Result<Option<rho_protocol::PermissionMode>, RpcError> {
    let allowed = |mode| {
        PermissionMode::try_from(mode)
            .ok()
            .filter(|&mode| limit.allows_mode(mode))
    };
    if allowed(current).is_some() {
        return Ok(None);
    }
    available
        .iter()
        .filter_map(|&mode| Some((allowed(mode)?.restrictiveness_rank(), mode)))
        .max_by_key(|&(rank, _)| rank)
        .map(|(_, mode)| Some(mode))
        .ok_or_else(|| {
            limit.refused(format!(
                "its session would open in a mode more permissive than {}, and offers none within it",
                limit.max_mode.as_str()
            ))
        })
}

#[cfg(test)]
#[path = "linked_tests.rs"]
mod tests;
