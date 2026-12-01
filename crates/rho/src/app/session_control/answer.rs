//! `answer`: the caller answers a question a session asks. Approvals and
//! plan approvals are never answered here: they wait for a person, and the
//! daemon refuses them on this path whatever the caller.
//!
//! Who answers is the [`Answerer`] the check found. A calling session, as
//! the native `sessions` tool's is, answers through
//! `rho/session/answer_question`, naming itself, and the daemon alone
//! decides whether it may (#1714): it refuses a session that did not start
//! the asker, or whose grant may not act on sessions, and its refusal is
//! the call's error. An agent outside any session, as an MCP client of
//! `rho mcp serve` is, answers through `rho/session/answer_question_by_agent`
//! any session its grant may drive, which the check already held it to, as
//! it does for a prompt or a steer.

use rho_protocol::{
    methods::{SessionAnswerQuestion, SessionAnswerQuestionByAgent},
    ClientError, ErrorCode, InputRequestId, QuestionAnswer, SessionAnswerQuestionByAgentParams,
    SessionAnswerQuestionParams, SessionId,
};

use super::{check::Answerer, AnswerResult, ControlError, DaemonError, SessionControl};

impl SessionControl {
    /// Hands `answer` to question `request` of `session`, as `by`'s. An
    /// answer that lost, to a person's or the timeout's, or to a request
    /// the turn withdrew, says the question is not open.
    pub(super) async fn answer(
        &self,
        session: SessionId,
        request: InputRequestId,
        answer: QuestionAnswer,
        by: Answerer,
    ) -> Result<AnswerResult, ControlError> {
        let answered = match by {
            Answerer::Session(by) => self
                .daemon
                .request::<SessionAnswerQuestion>(&SessionAnswerQuestionParams {
                    session: session.clone(),
                    request,
                    answer,
                    by,
                })
                .await
                .map(drop),
            Answerer::Outside => self
                .daemon
                .request::<SessionAnswerQuestionByAgent>(&SessionAnswerQuestionByAgentParams {
                    session: session.clone(),
                    request,
                    answer,
                })
                .await
                .map(drop),
        };
        match answered {
            Ok(()) => Ok(AnswerResult { session }),
            Err(DaemonError::Request(ClientError::Rpc { error, .. }))
                if error.error_code() == Some(ErrorCode::InputNotOpen) =>
            {
                Err(not_open(&session, request))
            }
            Err(error) => Err(error.into()),
        }
    }
}

/// The refusal of an answer to request `request` of `session`, which is not
/// open: from the daemon, or from the check, which reads the open requests
/// first and also sees an id that never opened.
pub(super) fn not_open(session: &SessionId, request: InputRequestId) -> ControlError {
    ControlError::Invalid(format!(
        "input request {request} of session {session} is not open: it was already answered, it timed out, or its turn withdrew it"
    ))
}
