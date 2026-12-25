//! A client's answers to a session's open input requests (#1660), on a
//! person's behalf: `rho/session/answer` answers one, the first answer
//! winning, and `rho/session/hold` stops one from timing out while its user
//! starts on it. An agent's answers go through `answer_question`.

use rho_protocol::{
    RpcError, SessionAnswerParams, SessionAnswerQuery, SessionAnswerResponse, SessionHoldParams,
    SessionHoldResponse,
};

use super::{inputs, secret_answer, Sessions};

impl Sessions {
    /// Hands a client's answer to one of a session's open input requests
    /// (#1660). The first answer wins: a later one finds the request gone.
    /// An answer that echoes a push's fingerprint is taken only while the
    /// request still asks what the push showed.
    pub(in crate::app::daemon_host) async fn answer(
        &self,
        query: SessionAnswerQuery,
    ) -> Result<SessionAnswerResponse, RpcError> {
        let SessionAnswerQuery {
            params:
                SessionAnswerParams {
                    session,
                    request,
                    answer,
                },
            fingerprint,
            ..
        } = query;
        let fingerprint = fingerprint.as_ref();
        let Some(session) = self.loaded_session(&session).await? else {
            return Err(inputs::not_open(request));
        };
        match answer {
            rho_protocol::InputAnswer::Secret { value } => {
                secret_answer::answer(&session, request, fingerprint, value)?;
            }
            answer => {
                session.change_inputs(|inputs| {
                    if let Some(answered) =
                        inputs.answer_bot_approval(request, &answer, fingerprint)?
                    {
                        return self.settle_bot_approval(&session, request, answered);
                    }
                    let asker = inputs.answer(request, answer, fingerprint)?;
                    // A person's: no agent's connection may call this. The
                    // answer is sent as this change ends, so the turn is
                    // theirs before it has it.
                    session
                        .jobs
                        .person_joined(&session.job, asker.answer_waits_for());
                    Ok::<_, RpcError>(())
                })?;
            }
        }
        Ok(SessionAnswerResponse {})
    }

    /// Stops one of a session's open input requests from timing out, for a
    /// client whose user started on it (#1660).
    pub(in crate::app::daemon_host) async fn hold(
        &self,
        params: SessionHoldParams,
    ) -> Result<SessionHoldResponse, RpcError> {
        let Some(session) = self.loaded_session(&params.session).await? else {
            return Err(inputs::not_open(params.request));
        };
        session.change_inputs(|inputs| inputs.hold(params.request))?;
        Ok(SessionHoldResponse {})
    }
}
