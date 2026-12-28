//! A capable daemon takes the message in one request. Only a synchronous
//! refusal from an older daemon allows a second send, as a steer.

use std::sync::Arc;

use rho_protocol::{
    methods::SessionSteerQueried, DaemonFeature, ErrorCode, IdempotencyKey, SessionSteerParams,
    SessionSteerQuery, SteerId,
};

use super::{
    error_code,
    new::{requires, update_first},
    prompt_content, remote_hop,
    router::{Reached, Routed, Sender},
    Caller, ControlError, News, PromptParams, PromptedTurn, Refusal, SessionControl, SteerParams,
    SteerResult,
};
use crate::app::{
    daemon_client::Link, peer_sessions::Registration, session_commands::may_be_command,
};

/// The connection checked for this steer. A local daemon can reconnect
/// and a peer link can be replaced, so never look either up again to send.
enum SteerRoute<'a> {
    Local(Arc<Link>),
    Peer(Reached<'a>),
}

/// How to send a prompt. Keep the local link that advertised the feature:
/// a reconnect could land on an older daemon.
pub(super) enum Delivery {
    Start,
    QueueLocal(Arc<Link>),
    QueuePeer,
}

impl Delivery {
    async fn negotiated(reached: &Reached<'_>) -> Result<Self, ControlError> {
        let feature = DaemonFeature::AgentPromptSteers;
        Ok(match reached {
            Reached::Local(daemon) => {
                let link = daemon.link().await?;
                if link.names(feature) && link.names(DaemonFeature::SteerModeCaps) {
                    Self::QueueLocal(link)
                } else {
                    Self::Start
                }
            }
            Reached::Peer { link, .. }
                if link.client.daemon_features().contains(&feature)
                    && link
                        .client
                        .daemon_features()
                        .contains(&DaemonFeature::SteerModeCaps) =>
            {
                Self::QueuePeer
            }
            Reached::Peer { .. } => Self::Start,
        })
    }
}

impl SessionControl {
    /// At the session cap a message may only join an existing turn. Never
    /// queue a message to ourselves or steer a command as ordinary text.
    pub(super) async fn prompt(
        &self,
        caller: &Caller,
        at: &Routed,
        params: PromptParams,
    ) -> Result<(PromptedTurn, News), ControlError> {
        let content = prompt_content(&params.prompt)?;
        let own = at.address().is_none() && caller.session.as_ref() == Some(&at.session);
        let refused = match self.admit(caller, &at.target, Some(at)).await {
            Ok(admitted) => {
                let reached = self.reached(&at.target)?;
                let delivery = if own {
                    Delivery::Start
                } else {
                    Delivery::negotiated(&reached).await?
                };
                let sent = self
                    .send_prompt(
                        &caller.on(&at.target),
                        at,
                        &reached,
                        content,
                        admitted,
                        &delivery,
                    )
                    .await;
                if !matches!(delivery, Delivery::Start) {
                    sent?;
                    return Ok((PromptedTurn::Queued, News::None));
                }
                match sent {
                    Ok(()) => return Ok((PromptedTurn::Started, News::started(caller))),
                    Err(error) if !own && error_code(&error) == Some(ErrorCode::SessionBusy) => {
                        error
                    }
                    Err(error) => return Err(error),
                }
            }
            Err(error @ ControlError::Refused(Refusal::Sessions { .. })) if !own => error,
            Err(error) => return Err(error),
        };
        let capped = matches!(refused, ControlError::Refused(Refusal::Sessions { .. }));
        if !may_be_command(&params.prompt) {
            let route = match self.steer_route(caller, at).await {
                Ok(route) => route,
                Err(_) if capped => return Err(refused),
                Err(error) => return Err(error),
            };
            match route.join(caller, at, &params.prompt).await {
                Ok(news) => return Ok((PromptedTurn::Joined, news)),
                Err(ControlError::NotSteerable(_)) => {}
                Err(error) => return Err(error),
            }
        }
        if capped {
            return Err(refused);
        }
        Err(ControlError::NotTaken {
            session: at.shown(),
            why: match refused {
                ControlError::Daemon(super::DaemonError::Request(
                    rho_protocol::ClientError::Rpc { error, .. },
                )) => error.message,
                other => other.to_string(),
            },
        })
    }

    /// Refuses a steer of the session `at` names by a caller held to a
    /// permission mode, unless that session's daemon holds a steer to one: an
    /// earlier daemon would take it whatever the session's mode.
    async fn steer_route(
        &self,
        caller: &Caller,
        at: &Routed,
    ) -> Result<SteerRoute<'_>, ControlError> {
        let capped = caller.child_context().scope.max_mode.is_some();
        let holds = "hold a message that joins a turn there to your permission mode";
        match self.reached(&at.target)? {
            Reached::Local(daemon) => {
                let link = daemon.link().await?;
                if capped && !link.names(DaemonFeature::SteerModeCaps) {
                    return Err(update_first("this machine", holds));
                }
                Ok(SteerRoute::Local(link))
            }
            peer @ Reached::Peer { .. } => {
                if capped {
                    requires(&peer, DaemonFeature::SteerModeCaps, holds).await?;
                }
                Ok(SteerRoute::Peer(peer))
            }
        }
    }

    /// Stages text for the running turn's next model request, as sent by
    /// the calling session. The daemon answers as soon as the turn staged
    /// it, and refuses at once a session with no turn taking input.
    pub(super) async fn steer(
        &self,
        caller: &Caller,
        at: &Routed,
        params: SteerParams,
    ) -> Result<SteerResult, ControlError> {
        let id = self
            .steer_route(caller, at)
            .await?
            .send_steer(caller, at, params.prompt, /*key*/ None)
            .await?;
        Ok(SteerResult {
            id,
            session: at.shown(),
        })
    }
}

impl SteerRoute<'_> {
    /// Adds `text` to the running turn of the session `at` names, and says
    /// what the caller hears of that turn.
    async fn join(&self, caller: &Caller, at: &Routed, text: &str) -> Result<News, ControlError> {
        let registration = match (&caller.told, at.addressed()) {
            (Some(inbox), Some(session)) if at.address().is_none() => Some(inbox.register(session)),
            _ => None,
        };
        let key = registration.as_ref().map(Registration::key);
        self.send_steer(caller, at, text.to_owned(), key).await?;
        Ok(match (registration, &caller.told) {
            (Some(registration), _) if registration.claimed() => News::Joined,
            (_, Some(_)) => News::JoinedUntold,
            (_, None) => News::None,
        })
    }

    /// Steers the session `at` names with `text`, under `key`. One to
    /// another machine's session is held to the calling session's
    /// peer-conversation budget here, as a prompt is (see `send_prompt`). The
    /// daemon holds it to the permission mode the caller is held to, once
    /// its rho [does](SessionControl::steer_route).
    async fn send_steer(
        &self,
        caller: &Caller,
        at: &Routed,
        text: String,
        key: Option<IdempotencyKey>,
    ) -> Result<SteerId, ControlError> {
        let (sender, hop) = match self {
            Self::Local(_) => (Sender::Here(caller.session.clone()), None),
            Self::Peer(peer) => (peer.sender(caller), remote_hop(caller, at, peer)?),
        };
        let mut query = SessionSteerQuery::from(SessionSteerParams {
            session: at.session.clone(),
            text,
        });
        query.idempotency_key = key;
        if let Some(cap) = caller.child_context().scope.max_mode {
            query = query.with_max_permission_mode(cap.0.into());
        }
        match sender {
            Sender::Here(from) => query.from = from,
            Sender::There(from) => query = query.sent_from(from),
            // The other machine takes it as this machine's: it names no
            // session there to tell of the turn.
            Sender::Machine { .. } | Sender::Nobody => {}
        }
        // Unbounded but by the link, as a prompt is: a message given up on
        // here might still go in there, and be sent again.
        let steered = match self {
            Self::Local(link) => link
                .request::<SessionSteerQueried>(&query)
                .await
                .map_err(ControlError::from),
            Self::Peer(peer) => {
                peer.request_unbounded::<SessionSteerQueried>(&query, "took the message")
                    .await
            }
        }
        .map_err(|error| match error_code(&error) {
            Some(ErrorCode::NotSteerable) => ControlError::NotSteerable(at.shown()),
            _ => at.message_error(error),
        })?;
        if let Some(count) = hop {
            count();
        }
        Ok(steered.id)
    }
}
