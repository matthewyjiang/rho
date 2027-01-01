//! The session calls of a connection a linked machine opened
//! ([`crate::Caller::bridge_peer`]): [`crate::server_calls`] runs them
//! through the [`LinkedService`] the host hands out
//! ([`crate::HostService::linked`]) rather than the [`crate::Service`], so
//! the daemon holds each to what this machine lets that machine do.
//!
//! Which methods such a connection may call at all is decided before, by
//! what its hello declared (`crate::declared`): session control, and what
//! its bot does in a folder here ([`LinkedService::bot_folder`]). The
//! reads among them run as any connection's do, and any other call that
//! reaches [`ServiceCall::run_linked`] is refused, so a method added to that
//! list later drives no session until it is routed here. The calls that
//! keep the link itself (`rho/mesh/ping`, `rho/mesh/unlinked`,
//! `rho/mesh/grant/report`, `rho/mesh/notices`) run as any connection's do,
//! as each acts on the link to the caller alone, and so do
//! `rho/mesh/device/mint`, `rho/mesh/vouch_link` and `rho/mesh/link/mint`,
//! which the mesh service holds to this machine's rules for vouches, and
//! `rho/mesh/unlink_peer` and `rho/mesh/device/revoke`, which only take
//! access away, and `rho/mesh/shared/exchange`, which the daemon holds to
//! this machine's rules for shared settings.

use std::{
    future::{ready, Future},
    ops::ControlFlow,
    path::Path,
};

use crate::methods::*;
use crate::{
    server::Service,
    server_bot::BotCall,
    server_calls::{answer, refuse, Answer, ServiceCall},
    server_host::{Caller, HostService as _},
    server_mesh::MeshCall,
    DaemonIdentity, ErrorCode, RpcError,
};

/// Runs the session calls a linked machine makes, holding each to what this
/// machine lets it do: whether it may start and drive sessions at all, the
/// most permissive mode a session it opens or prompts runs in, and the
/// folders it may work in.
///
/// `peer` is the linked machine, by its daemon's id and the name this
/// machine calls it. An implementor reads what it may do when each call
/// comes, so a change applies to its next call, then refuses the call or
/// runs it as [`crate::Service`]'s matching method would, within those
/// limits. Each call this trait has is refused by default with
/// [`ErrorCode::NotForLinkedMachines`], so a daemon that implements none
/// lets a linked machine control no session.
pub trait LinkedService: Send + Sync {
    /// Whether a session that works in `folder` is there for a linked
    /// machine. One that isn't is missing from the lists that machine reads,
    /// including the jobs of its own sessions it follows.
    fn shows_in(&self, folder: &Path) -> bool {
        let _ = folder;
        true
    }

    /// [`Self::shows_in`] of the folder `session` works in, if it is one
    /// here. Each call that names one that isn't there finds no such session.
    fn shows(&self, session: &SessionId) -> impl Future<Output = bool> + Send {
        let _ = session;
        ready(true)
    }

    /// [`crate::Service::new_session_query`], for `peer`.
    fn new_session(
        &self,
        peer: &DaemonIdentity,
        query: SessionNewQuery,
    ) -> impl Future<Output = Result<SessionNewResponse, RpcError>> + Send {
        let _ = query;
        refused(peer, SESSION_NEW)
    }

    /// [`crate::Service::answer_prompt_query`], for `peer`.
    fn prompt(
        &self,
        peer: &DaemonIdentity,
        query: SessionPromptQuery,
    ) -> impl Future<Output = Result<SessionPromptAnswer, RpcError>> + Send {
        let _ = query;
        refused(peer, SESSION_PROMPT)
    }

    /// [`crate::Service::steer_session_query`], for `peer`.
    fn steer(
        &self,
        peer: &DaemonIdentity,
        query: SessionSteerQuery,
    ) -> impl Future<Output = Result<SessionSteerResponse, RpcError>> + Send {
        let _ = query;
        refused(peer, SESSION_STEER)
    }

    /// Marks an inactive descendant of `peer`'s session `by` done.
    fn done(
        &self,
        peer: &DaemonIdentity,
        session: SessionId,
        by: SessionId,
    ) -> impl Future<Output = Result<SessionMarkResponse, RpcError>> + Send {
        let _ = (session, by);
        refused(peer, SESSION_MARK)
    }

    /// [`crate::Service::cancel_session`], for `peer`.
    fn cancel(
        &self,
        peer: &DaemonIdentity,
        params: SessionCancelParams,
    ) -> impl Future<Output = Result<SessionCancelResponse, RpcError>> + Send {
        let _ = params;
        refused(peer, SESSION_CANCEL)
    }

    /// [`crate::QueueService::read`], for `peer`, which reaches only the
    /// messages its own sessions sent.
    fn read_queued(
        &self,
        peer: &DaemonIdentity,
        params: SessionQueueMessageParams,
    ) -> impl Future<Output = Result<SessionQueueReadResponse, RpcError>> + Send {
        let _ = params;
        refused(peer, SESSION_QUEUE_READ)
    }

    /// [`crate::QueueService::remove`], for `peer`, which reaches only the
    /// messages its own sessions sent.
    fn remove_queued(
        &self,
        peer: &DaemonIdentity,
        params: SessionQueueMessageParams,
    ) -> impl Future<Output = Result<SessionQueueRemoveResponse, RpcError>> + Send {
        let _ = params;
        refused(peer, SESSION_QUEUE_REMOVE)
    }

    /// [`crate::Service::answer_question`], for `peer`.
    fn answer_question(
        &self,
        peer: &DaemonIdentity,
        params: SessionAnswerQuestionParams,
    ) -> impl Future<Output = Result<SessionAnswerQuestionResponse, RpcError>> + Send {
        let _ = params;
        refused(peer, SESSION_ANSWER_QUESTION)
    }

    /// [`crate::Service::answer_question_by_agent`], for `peer`.
    fn answer_question_by_agent(
        &self,
        peer: &DaemonIdentity,
        params: SessionAnswerQuestionByAgentParams,
    ) -> impl Future<Output = Result<SessionAnswerQuestionByAgentResponse, RpcError>> + Send {
        let _ = params;
        refused(peer, SESSION_ANSWER_QUESTION_BY_AGENT)
    }

    /// Answers `rho/session/evidence`, which only a linked machine may ask:
    /// `peer`'s `sessions` tool's search of this machine's conversations, or
    /// its read of a passage a search found.
    fn session_evidence(
        &self,
        peer: &DaemonIdentity,
        params: SessionEvidenceParams,
    ) -> impl Future<Output = Result<SessionEvidenceResponse, RpcError>> + Send {
        let _ = params;
        refused(peer, SESSION_EVIDENCE)
    }

    /// Handles `rho/bot/linked/folder`: what `peer`'s bot may do in a folder
    /// here. A daemon that serves this and [`Self::bot_read`] names
    /// [`crate::DaemonFeature::LinkedBot`].
    fn bot_folder(
        &self,
        peer: &DaemonIdentity,
        params: BotLinkedFolderParams,
    ) -> impl Future<Output = Result<BotLinkedFolderResponse, RpcError>> + Send {
        let _ = params;
        refused(peer, BOT_LINKED_FOLDER)
    }

    /// Handles `rho/bot/linked/read`: reads in a folder here for a channel of
    /// `peer`'s bot, only while `peer` may start sessions in that folder.
    fn bot_read(
        &self,
        peer: &DaemonIdentity,
        params: BotLinkedReadParams,
    ) -> impl Future<Output = Result<BotLinkedReadResponse, RpcError>> + Send {
        let _ = params;
        refused(peer, BOT_LINKED_READ)
    }
}

impl ServiceCall {
    /// [`Self::run`], for linked machine `peer`: as [`LinkedService`]
    /// decides, or refused, unless it only reads; and nothing of a session
    /// that isn't there for it.
    pub(crate) fn run_for_linked<'a, Svc: Service>(
        self,
        service: &'a Svc,
        caller: &'a Caller,
        peer: &'a DaemonIdentity,
    ) -> Answer<'a> {
        let linked = service.host().linked();
        let named = self.session().cloned();
        let answer = match self.run_linked(linked, peer) {
            ControlFlow::Break(answer) => answer,
            ControlFlow::Continue(Self::ListSessions(params)) => {
                answer::<SessionList, _>(|| async move {
                    let mut page = service.list_sessions(params).await?;
                    page.sessions
                        .retain(|session| linked.shows_in(&session.cwd));
                    Ok(page)
                })
            }
            ControlFlow::Continue(read) => read.run_here(service, caller),
        };
        let Some(session) = named else {
            return answer;
        };
        Box::pin(async move {
            if !linked.shows(&session).await {
                return Err(not_found(&session));
            }
            answer.await
        })
    }

    /// Breaks with the [`Answer`] `linked` gives the call linked machine
    /// `peer` made, when it starts or drives a session or reads this
    /// machine's history. A read any connection may make,
    /// and a call that keeps the link to the caller up, continue, to run as
    /// any connection's does; any other call is refused.
    fn run_linked<'a>(
        self,
        linked: &'a impl LinkedService,
        peer: &'a DaemonIdentity,
    ) -> ControlFlow<Answer<'a>, Self> {
        ControlFlow::Break(match self {
            Self::NewSession(query) => answer::<SessionNew, _>(|| linked.new_session(peer, *query)),
            Self::PromptSession(query) => {
                answer::<SessionPromptAnswered, _>(|| linked.prompt(peer, query))
            }
            Self::SteerSession(query) => answer::<SessionSteer, _>(|| linked.steer(peer, query)),
            Self::MarkSession(SessionMarkParams {
                session,
                mark: Some(NewSessionMark::DoneBy { by }),
                place: None,
            }) => answer::<SessionMarkMethod, _>(|| linked.done(peer, session, by)),
            Self::CancelSession(query) => answer::<SessionCancel, _>(|| async move {
                linked.cancel(peer, query.unguarded()?).await
            }),
            Self::Queue(call) => call.run_linked(linked, peer),
            Self::AnswerQuestion(params) => {
                answer::<SessionAnswerQuestion, _>(|| linked.answer_question(peer, params))
            }
            Self::AnswerQuestionByAgent(params) => {
                answer::<SessionAnswerQuestionByAgent, _>(|| {
                    linked.answer_question_by_agent(peer, params)
                })
            }
            Self::SessionEvidence(params) => {
                answer::<SessionEvidenceRead, _>(|| linked.session_evidence(peer, params))
            }
            Self::Bot(BotCall::LinkedFolder(params)) => {
                answer::<BotLinkedFolderAsked, _>(|| linked.bot_folder(peer, params))
            }
            Self::Bot(BotCall::LinkedRead(params)) => {
                answer::<BotLinkedRead, _>(|| linked.bot_read(peer, params))
            }
            read @ (Self::ListSessions(_) | Self::SessionHistory(_)) => {
                return ControlFlow::Continue(read)
            }
            // What keeps the link itself, each about the link to the
            // caller alone, which the mesh service reads off the caller,
            // and a vouched device's or machine's code, which the mesh
            // service mints only for the caller, as this machine's rules for
            // it allow, the removal of a machine or a device's revoke,
            // which only narrow, and shared settings, which the daemon takes
            // only from machines it lets do all a new link may.
            link @ Self::Mesh(
                MeshCall::Ping(_)
                | MeshCall::Unlinked(_)
                | MeshCall::GrantReport(_)
                | MeshCall::Away(_)
                | MeshCall::Notices(_)
                | MeshCall::DeviceMint(_)
                | MeshCall::VouchLink(_)
                | MeshCall::LinkMint(_)
                | MeshCall::UnlinkPeer(_)
                | MeshCall::DeviceRevoke(_)
                | MeshCall::SharedExchange(_),
            ) => {
                return ControlFlow::Continue(link)
            }
            // Refused whatever a newer allowlist says, until routed above.
            _ => refuse(RpcError::new(
                ErrorCode::NotForLinkedMachines,
                format!(
                    "{} may not make this call: a linked machine's connection may only control sessions",
                    peer.name
                ),
            )),
        })
    }
}

/// What a call says that names `session`, which a linked machine isn't shown.
pub(crate) fn not_found(session: &SessionId) -> RpcError {
    RpcError::new(
        ErrorCode::SessionNotFound,
        format!("no session {session} is saved here"),
    )
}

/// The refusal of `method` from `peer` by a daemon that lets linked
/// machines control no session.
fn refused<T: Send>(
    peer: &DaemonIdentity,
    method: &str,
) -> impl Future<Output = Result<T, RpcError>> + Send {
    let refusal = RpcError::new(
        ErrorCode::NotForLinkedMachines,
        format!(
            "this daemon lets no linked machine call {method}, {} included",
            peer.name
        ),
    );
    std::future::ready(Err(refusal))
}

#[cfg(test)]
#[path = "server_linked_tests.rs"]
mod tests;
