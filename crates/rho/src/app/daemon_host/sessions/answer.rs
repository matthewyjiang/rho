//! A client's answers to a session's open input requests (#1660), on a
//! person's behalf: `rho/session/answer` answers one, the first answer
//! winning, and `rho/session/hold` stops one from timing out while its user
//! starts on it. An agent's answers go through `answer_question`.

use rho_protocol::{
    RpcError, SessionAnswerParams, SessionAnswerResponse, SessionHoldParams, SessionHoldResponse,
};

use super::{inputs, secret_answer, Sessions};

impl Sessions {
    /// Hands a client's answer to one of a session's open input requests
    /// (#1660). The first answer wins: a later one finds the request gone.
    pub(in crate::app::daemon_host) async fn answer(
        &self,
        params: SessionAnswerParams,
    ) -> Result<SessionAnswerResponse, RpcError> {
        let Some(session) = self.loaded_session(&params.session).await? else {
            return Err(inputs::not_open(params.request));
        };
        match params.answer {
            rho_protocol::InputAnswer::Secret { value } => {
                secret_answer::answer(&session, params.request, value).await?;
            }
            answer => session.change_inputs(|inputs| inputs.answer(params.request, answer))?,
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
