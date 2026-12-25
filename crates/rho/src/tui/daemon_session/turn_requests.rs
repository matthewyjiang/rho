//! Requests about the turn the followed session runs: cancelling it,
//! steering it, and answering and holding its input requests. Only an
//! opened session has a turn, so before the first prompt they ask nothing.

use rho_protocol::{
    methods::{
        SessionAnswer, SessionCancelQueried, SessionHold, SessionSteerQueried,
        SessionSurfaceAction, SessionUnsteer,
    },
    ErrorCode, InputAnswer, InputRequestId, SessionAnswerParams, SessionCancelParams,
    SessionCancelQuery, SessionHoldParams, SessionSteerParams, SessionSteerQuery,
    SessionSurfaceActionParams, SessionUnsteerParams, SteerId, TurnId, UnsteerOutcome,
};
use rho_sdk::SteeringId;

use super::{DaemonSession, Following, LOST};
use crate::tui::{
    daemon_events::DaemonView, daemon_failure::DaemonFailure, daemon_inputs::AnswerRefusal,
    daemon_prompt::steer_parts, ChatMedia,
};

impl DaemonSession {
    /// Asks the turn under way, as last shown, to stop: never the next one,
    /// when that ended meanwhile. A closed connection has already ended what
    /// the TUI followed, so it asks nothing.
    pub(in crate::tui) async fn cancel(&mut self) -> anyhow::Result<()> {
        // Only on the connection the session is attached on: one the
        // TUI reconnects on has no turn of its to cancel yet.
        let (Ok(link), Ok(session)) = (self.live_link(), self.opened_id()) else {
            return Ok(());
        };
        let params = SessionCancelParams { session };
        link.ask::<SessionCancelQueried>(&match self.shown_turn() {
            Some(turn) => SessionCancelQuery::of_turn(params, turn),
            None => params.into(),
        })
        .await?;
        if let Following::Attached(attachment) = &mut self.following {
            attachment.events.shown_turn.stop_asked();
        }
        Ok(())
    }

    /// The turn under way, as last shown, when the daemon named it.
    fn shown_turn(&self) -> Option<TurnId> {
        self.attachment()?.events.shown_turn.id().cloned()
    }

    /// Forgets that this terminal stopped the turn under way: what the person
    /// wants next is not what waits.
    pub(in crate::tui) fn forget_stop(&mut self) {
        if let Following::Attached(attachment) = &mut self.following {
            attachment.events.shown_turn.forget_stop();
        }
    }

    /// Hands `text` and `media` to the running turn's next model request;
    /// returns the steer's id, which its user message carries once it
    /// applies. A daemon that would drop images refuses it here instead.
    pub(in crate::tui) async fn steer(
        &self,
        text: String,
        media: &[ChatMedia],
    ) -> anyhow::Result<SteeringId> {
        let session = self.opened_id()?;
        let link = self.live_link()?;
        let (text, attachments) = steer_parts(text, media);
        if !attachments.is_empty() && !link.steers_attachments() {
            anyhow::bail!("this rho daemon steers with text alone");
        }
        let mut query = SessionSteerQuery::new(SessionSteerParams { session, text }, attachments);
        // Not the next turn, which a queued message may have started already.
        if let Some(turn) = self.shown_turn().filter(|_| link.guards_steers()) {
            query = query.with_expected_turn(turn);
        }
        let steered = link.ask::<SessionSteerQueried>(&query).await;
        let id = match steered {
            Ok(response) => response.id,
            Err(error) => return Err(steer_refused(error)),
        };
        SteeringId::from_string(id.as_str())
            .map_err(|_| anyhow::anyhow!("the rho daemon answered with an empty steer id"))
    }

    /// Withdraws steer `id` unless the turn already took it.
    pub(in crate::tui) async fn unsteer(&self, id: &SteeringId) -> anyhow::Result<UnsteerOutcome> {
        let session = self.opened_id()?;
        let withdrawn = self
            .live_link()?
            .ask::<SessionUnsteer>(&SessionUnsteerParams {
                session,
                id: SteerId::new(id.as_str()),
            })
            .await;
        match withdrawn {
            Ok(response) => Ok(response.outcome),
            Err(error) => Err(steer_refused(error)),
        }
    }

    /// Answers input request `id` with `answer`. Once this returns, a
    /// refusal's views wait for [`Self::take_views`]: an error row, then
    /// the request again while it is still open. An answer the daemon
    /// took shows nothing: the prompt already closed.
    pub(in crate::tui) async fn answer(&mut self, id: InputRequestId, answer: InputAnswer) {
        // Only an opened session has input requests to answer.
        let Following::Attached(attachment) = &mut self.following else {
            return;
        };
        attachment.events.answering(id);
        let params = SessionAnswerParams {
            session: attachment.id.clone(),
            request: id,
            answer,
        };
        let answered = match self.live_link() {
            Ok(link) => link.ask::<SessionAnswer>(&params).await.map_err(Some),
            Err(_) => Err(None),
        };
        let refusal = match answered {
            Ok(_) => return,
            Err(Some(error)) if error.error_code() == Some(ErrorCode::InputNotOpen) => {
                AnswerRefusal::NotOpen
            }
            Err(Some(error)) => AnswerRefusal::Failed(error.to_string()),
            // Following ends once the TUI reads the connection's loss.
            Err(None) => AnswerRefusal::Failed(LOST.to_owned()),
        };
        let Following::Attached(attachment) = &mut self.following else {
            return;
        };
        let views = attachment.events.answer_refused(id, refusal);
        self.pending.extend(views);
    }

    /// Stops input request `id`'s timeout, as once the person starts on
    /// it, and says whether it needs no more holding: the daemon held
    /// it, it already closed (its resolution says how), or the
    /// connection is gone. Once a hold fails, its error row waits for
    /// [`Self::take_views`].
    pub(in crate::tui) async fn hold(&mut self, id: InputRequestId) -> bool {
        // Without the attached connection there is nothing to hold for:
        // following ends once the TUI reads its loss.
        let (Ok(link), Ok(session)) = (self.live_link(), self.opened_id()) else {
            return true;
        };
        let params = SessionHoldParams {
            session,
            request: id,
        };
        match link.ask::<SessionHold>(&params).await {
            Ok(_) => true,
            Err(error) if error.error_code() == Some(ErrorCode::InputNotOpen) => true,
            Err(error) => {
                self.pending.push(DaemonView::Error(format!(
                    "could not hold the request: {error}"
                )));
                false
            }
        }
    }

    /// Hands the session what the user did on `surface`: `action` is
    /// A2UI's `action` message, and `data_model` the surface's data model
    /// when it was created to send one. Once a refusal fails it, its error
    /// row waits for [`Self::take_views`]. Returns whether the session accepted it.
    pub(in crate::tui) async fn surface_action(
        &mut self,
        surface: String,
        action: serde_json::Value,
        data_model: Option<serde_json::Value>,
    ) -> bool {
        let sent = match (self.live_link(), self.opened_id()) {
            (Ok(link), Ok(session)) => link
                .ask::<SessionSurfaceAction>(&SessionSurfaceActionParams {
                    session,
                    surface,
                    action,
                    data_model,
                })
                .await
                .map(drop)
                .map_err(|error| error.to_string()),
            // Following ends once the TUI reads the connection's loss.
            _ => Err(LOST.to_owned()),
        };
        if let Err(error) = sent {
            self.pending.push(DaemonView::Error(format!(
                "could not send the surface action: {error}"
            )));
            return false;
        }
        true
    }
}

/// Why a steer, or its withdrawal, was refused, as the TUI says it.
fn steer_refused(error: DaemonFailure) -> anyhow::Error {
    if error.error_code() == Some(ErrorCode::NotSteerable) {
        anyhow::anyhow!("no model request is taking input")
    } else {
        error.into()
    }
}
