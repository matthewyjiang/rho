//! Local prompts wait only for a saved receipt. Linked machines and older
//! local daemons still start a turn or steer the one already running.

use std::{sync::Arc, time::Duration};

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
    SteerResult, WhenBusy,
};
use rho_daemon_link::daemon_client::Link;
use rho_sessions::app::{peer_sessions::Registration, session_commands::may_be_command};

/// The connection checked for this steer. A local daemon can reconnect
/// and a peer link can be replaced, so never look either up again to send.
enum SteerRoute<'a> {
    Local(Arc<Link>),
    Peer(Reached<'a>),
}

/// How long a linked `prompt` waits before each further try while the session is busy
/// and its turn takes no input: 30 s in all, `wait`'s default. A turn that
/// starts or ends does so in milliseconds, one that reopens its session's MCP
/// servers in seconds, and `/compact` takes up to a minute.
const PAUSES: [Duration; 8] = [
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(7),
    Duration::from_secs(7),
    Duration::from_secs(8),
];

impl SessionControl {
    /// Sends the session a message, which starts its next turn or joins the
    /// running one, and says what the caller hears of that turn.
    ///
    /// The holder's session cap counts turns it starts, so at the cap the
    /// message may still join one. It joins only where the daemon [holds it
    /// to the caller's mode](Self::steer_route): one that answered busy
    /// may not have checked that mode, and another turn may run by now.
    ///
    /// A session's own turn is the one it runs, so a prompt of itself is
    /// refused as busy, not joined. A command, such as `/compact`, joins none
    /// either: a turn under way reads any message as text.
    ///
    /// A message whose session's agent takes none mid-turn waits in the
    /// session's queue, on a daemon that keeps one. Not at the cap, which
    /// counts the turn it would start.
    pub(super) async fn prompt(
        &self,
        caller: &Caller,
        at: &Routed,
        params: PromptParams,
    ) -> Result<(PromptedTurn, News), ControlError> {
        let content = prompt_content(&params.prompt)?;
        let own = at.address().is_none() && caller.session.as_ref() == Some(&at.session);
        let joins = !may_be_command(&params.prompt);
        let mut pauses = PAUSES.into_iter();
        let mut queues = false;
        loop {
            let started = async {
                // Held for this try alone, never through the pauses.
                let admitted = self.admit(caller, &at.target, Some(at)).await?;
                let reached = self.reached(&at.target)?;
                let link = match &reached {
                    Reached::Local(daemon) if !own => {
                        let link = daemon.link().await?;
                        (link.names(DaemonFeature::AgentPromptSteers)
                            && link.names(DaemonFeature::SteerModeCaps))
                        .then_some(link)
                    }
                    _ => None,
                };
                let when_busy = match &link {
                    Some(link) => WhenBusy::JoinOrQueue(link),
                    None if queues => WhenBusy::Queue,
                    None => WhenBusy::Refuse,
                };
                let caller = at.target.caller(caller);
                self.send_prompt(&caller, at, &reached, content.clone(), admitted, when_busy)
                    .await
                    // The daemon saved it, whether or not a turn is under way.
                    .map(|queued| queued || link.is_some())
            };
            let mut refused = match started.await {
                Ok(true) => return Ok((PromptedTurn::Queued, News::None)),
                Ok(false) => return Ok((PromptedTurn::Started, super::started_news(caller))),
                Err(error) if own => return Err(error),
                Err(error) => error,
            };
            let capped = matches!(refused, ControlError::Refused(Refusal::Sessions { .. }));
            if !capped && error_code(&refused) != Some(ErrorCode::SessionBusy) {
                return Err(refused);
            }
            if joins {
                match self.steer_route(caller, at).await {
                    Ok(route) => match route.join(caller, at, &params.prompt).await {
                        Ok(news) => return Ok((PromptedTurn::Joined, news)),
                        Err(ControlError::NotSteerable(_)) => {}
                        Err(error) if error_code(&error) == Some(ErrorCode::EngineUnsupported) => {
                            let reached = self.reached(&at.target)?;
                            if !capped
                                && !queues
                                && reached.names(DaemonFeature::PromptQueue).await?
                            {
                                queues = true;
                                continue;
                            }
                            // Why no turn takes it says more than busy does.
                            if !capped {
                                refused = error;
                            }
                        }
                        Err(error) => return Err(error),
                    },
                    // Refused for the cap below: the session may be idle,
                    // with no turn to join, whatever its rho checks.
                    Err(_) if capped => {}
                    Err(error) => return Err(error),
                }
            }
            if capped || at.address().is_none() {
                return Err(refused);
            }
            let Some(pause) = pauses.next() else {
                return Err(ControlError::NotTaken {
                    session: at.shown(),
                    why: match refused {
                        ControlError::Daemon(super::DaemonError::Request(
                            rho_protocol::ClientError::Rpc { error, .. },
                        )) => error.message,
                        other => other.to_string(),
                    },
                });
            };
            tracing::debug!(target: "rho_coding_agent::app::session_control::prompt",
                session = %at.shown(),
                error = %refused,
                ?pause,
                "a prompt found neither a free session nor a turn taking input; waiting to send its message again"
            );
            tokio::time::sleep(pause).await;
        }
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
