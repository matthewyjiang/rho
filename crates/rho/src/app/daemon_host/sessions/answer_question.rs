//! Questions answered by an agent rather than a person.
//!
//! `rho/session/answer_question`: the session that started the asking one
//! through session control answers (#1714), or the session that holds the
//! question, passed up to it (see `held_questions`). An agent's connection
//! may call it, so the daemon checks the answering session against its own
//! job records before it answers (`JobRegistry::may_answer`, the one copy
//! of the starter's rule, and `JobRegistry::may_act_on_sessions` for a
//! holder). The answering session is the one the caller declares, as a
//! new session's parent is: the daemon cannot tell who sends a request.
//!
//! `rho/session/answer_question_by_agent`: an agent outside any session
//! answers, as an MCP client of `rho mcp serve` does. Like a prompt or a
//! steer, it is the caller's to hold to who may drive the session: the
//! daemon checks only the request.
//!
//! Either way the request must be a question anyone but the user may
//! answer (see `inputs`): approvals, plan approvals, and MCP servers'
//! elicitations wait for a person whoever asks.

use rho_protocol::{
    RpcError, SessionAnswerQuestionByAgentParams, SessionAnswerQuestionByAgentResponse,
    SessionAnswerQuestionParams, SessionAnswerQuestionResponse,
};

use super::{
    inputs::{self, AgentAnswerer},
    reopen, LoadedSession, SessionLimit, Sessions,
};
use crate::app::{daemon_host::jobs::AnswerRefused, mesh::addressed::Addressed, triggers::By};

impl Sessions {
    /// Hands `by`'s answer to one of a session's open questions, when `by`
    /// started the session or holds the question, and may act on sessions.
    /// The first answer wins, whoever sends it: a later one finds the
    /// request gone.
    pub(in crate::app::daemon_host) async fn answer_question(
        &self,
        params: SessionAnswerQuestionParams,
    ) -> Result<SessionAnswerQuestionResponse, RpcError> {
        self.answer_question_within(params, /*limit*/ None).await
    }

    /// [`Self::answer_question`], refused when the asking session is beyond
    /// `limit`, a linked machine's.
    pub(in crate::app::daemon_host) async fn answer_question_within(
        &self,
        params: SessionAnswerQuestionParams,
        limit: Option<&SessionLimit>,
    ) -> Result<SessionAnswerQuestionResponse, RpcError> {
        let SessionAnswerQuestionParams {
            session,
            request,
            answer,
            by,
        } = params;
        let Some(asking) = self.loaded_session(&session).await? else {
            return Err(inputs::not_open(request));
        };
        if let Some(limit) = limit {
            limit.admits(&asking)?;
        }
        let allowed = match limit {
            // A linked machine answers as its own session, which started
            // the asking one or may not answer; the questions passed up
            // here are this machine's sessions' to answer.
            Some(limit) => match &limit.sender {
                Some(sender) => self.jobs.may_answer_from(&asking.job, sender),
                None => Err(AnswerRefused::NotStarter),
            },
            None => self.may_answer_here(&asking, request, &by),
        };
        allowed
            .map_err(|refused| {
                inputs::invalid(match refused {
                    AnswerRefused::NotStarter => format!(
                        "session {by} did not start session {session}, nor holds its question {request}; only the session that started it, or the one its question was passed up to, may answer"
                    ),
                    AnswerRefused::ReadOnly => format!(
                        "session {by} may not act on sessions; answering a question needs write access"
                    ),
                    AnswerRefused::NoGrant => format!(
                        "session {by} runs under no grant the daemon knows, since the session that ran it is gone; answering a question needs write access"
                    ),
                })
            })?;
        asking.change_inputs(|inputs| {
            inputs.answer_question(request, answer, AgentAnswerer::StartingSession)
        })?;
        if limit.is_none() {
            self.triggers.spoke(By::Agent(&by), &session);
        }
        // Its starter's answer starts its conversations over, as any message
        // of its starter's does (see `peer_hops`).
        let from = match limit {
            Some(limit) => limit.sender.clone(),
            None => reopen::parse_session(&by).ok().map(Addressed::Here),
        };
        if let Some(from) = from {
            self.jobs
                .session_wrote(&asking.job, &asking.address(), &from);
        }
        self.jobs.saved(&asking.job).await;
        Ok(SessionAnswerQuestionResponse {})
    }

    /// Whether this daemon's session `by` may answer question `request` of
    /// `asking`: it holds the question, passed up to it, or started
    /// `asking`, and may act on sessions either way.
    fn may_answer_here(
        &self,
        asking: &LoadedSession,
        request: rho_protocol::InputRequestId,
        by: &rho_protocol::SessionId,
    ) -> Result<(), AnswerRefused> {
        let Ok(answering) = reopen::parse_session(by) else {
            return Err(AnswerRefused::NotStarter);
        };
        match asking.feed.holder_of(request) {
            // A holder is loaded: one that unloads gives its questions to
            // the person.
            Some(holder) if holder == *by => {
                let job = self
                    .loaded()
                    .get(&answering)
                    .map(|loaded| loaded.job.clone());
                job.map_or(Err(AnswerRefused::NoGrant), |job| {
                    self.jobs.may_act_on_sessions(&job)
                })
            }
            Some(_) | None => self
                .jobs
                .may_answer(&asking.job, &Addressed::Here(answering))
                .map(|_| ()),
        }
    }

    /// Hands an outside agent's answer to one of a session's open
    /// questions. The first answer wins, whoever sends it: a later one
    /// finds the request gone.
    pub(in crate::app::daemon_host) async fn answer_question_by_agent(
        &self,
        params: SessionAnswerQuestionByAgentParams,
    ) -> Result<SessionAnswerQuestionByAgentResponse, RpcError> {
        self.answer_question_by_agent_within(params, /*limit*/ None)
            .await
    }

    /// [`Self::answer_question_by_agent`], refused when the asking session
    /// is beyond `limit`, a linked machine's.
    pub(in crate::app::daemon_host) async fn answer_question_by_agent_within(
        &self,
        params: SessionAnswerQuestionByAgentParams,
        limit: Option<&SessionLimit>,
    ) -> Result<SessionAnswerQuestionByAgentResponse, RpcError> {
        let SessionAnswerQuestionByAgentParams {
            session,
            request,
            answer,
            ..
        } = params;
        let Some(asking) = self.loaded_session(&session).await? else {
            return Err(inputs::not_open(request));
        };
        if let Some(limit) = limit {
            limit.admits(&asking)?;
            // A linked machine answers only the sessions its own started.
            if !self.jobs.started_from(&asking.job, &limit.peer) {
                return Err(limit.refused(format!(
                    "no session of {} started session {session}",
                    limit.machine
                )));
            }
        }
        asking.change_inputs(|inputs| {
            inputs.answer_question(request, answer, AgentAnswerer::Outside)
        })?;
        self.jobs.saved(&asking.job).await;
        Ok(SessionAnswerQuestionByAgentResponse::default())
    }
}
