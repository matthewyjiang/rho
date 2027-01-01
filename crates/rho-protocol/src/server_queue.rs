//! `rho/session/queue/*`: the [`QueueService`] that answers them, which
//! [`crate::HostService::queue`] hands out. Kept apart from
//! [`crate::server_calls`] so the methods sit behind one
//! [`crate::server_calls::ServiceCall`] variant.

use std::future::Future;

use serde_json::Value;

use crate::methods::*;
use crate::{
    server_calls::{answer, Answer},
    server_codec::{decode_params, unsupported},
    Caller, DaemonIdentity, ErrorCode, LinkedService, RpcError,
};

/// Reads and removes the messages that wait in a session's queue
/// ([`SessionPromptQuery::queue`]), and stops a turn without reaching the
/// next message's. Each method answers
/// [`ErrorCode::MethodNotFound`] unless overridden; a daemon that queues
/// messages names [`DaemonFeature::PromptQueue`]. An implementor holds each
/// call to the messages its caller may reach
/// ([`SessionQueueMessageParams::from`]).
pub trait QueueService: Send + Sync {
    /// Handles `rho/session/queue/read`.
    fn read(
        &self,
        params: SessionQueueMessageParams,
    ) -> impl Future<Output = Result<SessionQueueReadResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_QUEUE_READ)
    }

    /// Handles `rho/session/queue/remove`.
    fn remove(
        &self,
        params: SessionQueueMessageParams,
    ) -> impl Future<Output = Result<SessionQueueRemoveResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_QUEUE_REMOVE)
    }

    /// Handles `rho/session/queue/sendNow` for a person's client.
    fn send_now(
        &self,
        params: SessionQueueMessageParams,
    ) -> impl Future<Output = Result<SessionQueueSendNowResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_QUEUE_SEND_NOW)
    }

    /// Handles `rho/session/cancel` for one turn
    /// ([`SessionCancelQuery::turn`]), or refuses it with
    /// [`ErrorCode::InvalidParams`] rather than stop another. Without a turn
    /// it is [`crate::Service::cancel_session`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add turn to SessionCancelParams and remove SessionCancelQuery, SessionCancelQueried and QueueService::stop_turn.
    fn stop_turn(
        &self,
        params: SessionCancelParams,
        turn: TurnId,
    ) -> impl Future<Output = Result<SessionCancelResponse, RpcError>> + Send {
        let _ = (params, turn);
        async { Err(cannot_name_a_turn()) }
    }
}

/// A `rho/session/queue/*` request whose params decoded.
pub(crate) enum QueueCall {
    Read(SessionQueueMessageParams),
    Remove(SessionQueueMessageParams),
    SendNow(SessionQueueMessageParams),
}

impl QueueCall {
    /// What every queue method's name starts with.
    pub(crate) const PREFIX: &str = "rho/session/queue/";

    /// Decodes a request for a method named under [`Self::PREFIX`], or
    /// refuses one the protocol does not define.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            SESSION_QUEUE_READ => decode_params::<SessionQueueRead>(params).map(Self::Read),
            SESSION_QUEUE_REMOVE => decode_params::<SessionQueueRemove>(params).map(Self::Remove),
            SESSION_QUEUE_SEND_NOW => {
                decode_params::<SessionQueueSendNow>(params).map(Self::SendNow)
            }
            method => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown method {method}"),
            )),
        }
    }

    /// The session whose queue the call is about.
    pub(crate) fn session(&self) -> &SessionId {
        match self {
            Self::Read(params) | Self::Remove(params) | Self::SendNow(params) => &params.session,
        }
    }

    /// The [`Answer`] to the call, made by `caller`.
    pub(crate) fn run<'a>(self, queue: &'a impl QueueService, caller: &Caller) -> Answer<'a> {
        let role = caller.role;
        match self {
            Self::Read(params) => answer::<SessionQueueRead, _>(|| {
                queue.read(SessionQueueMessageParams { role, ..params })
            }),
            Self::SendNow(params) => answer::<SessionQueueSendNow, _>(|| {
                queue.send_now(SessionQueueMessageParams { role, ..params })
            }),
            Self::Remove(params) => answer::<SessionQueueRemove, _>(|| {
                queue.remove(SessionQueueMessageParams { role, ..params })
            }),
        }
    }

    /// The [`Answer`] to the call, made by linked machine `peer`.
    pub(crate) fn run_linked<'a>(
        self,
        linked: &'a impl LinkedService,
        peer: &'a DaemonIdentity,
    ) -> Answer<'a> {
        match self {
            Self::Read(params) => {
                answer::<SessionQueueRead, _>(|| linked.read_queued(peer, params))
            }
            Self::SendNow(_) => {
                answer::<SessionQueueSendNow, _>(|| unsupported(SESSION_QUEUE_SEND_NOW))
            }
            Self::Remove(params) => {
                answer::<SessionQueueRemove, _>(|| linked.remove_queued(peer, params))
            }
        }
    }
}
