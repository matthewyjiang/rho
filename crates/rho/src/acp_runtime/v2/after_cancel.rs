//! The turn a run sends after a turn it cancelled ended, for an agent
//! whose `session/cancel` ends the turn but not what the turn started
//! ([`AcpAgentPolicy::after_cancel`]): the agent is asked to stop it, and
//! the run ends once that turn does. Nobody attends it: its asks are
//! answered as in an unattended run, and what it says is not the run's.

use super::{
    ask_bridge::{self, AgentAsk},
    Inbound, Updates,
};
use crate::acp_runtime::{asks::Asker, deciders::Deciders, policy::AcpAgentPolicy};
use agent_client_protocol::{
    v1::schema::ToolCallId,
    v2::{schema as v2, ActiveSession},
    Agent, Error,
};
use rho_tools::cancellation::RunCancellation;
use std::{collections::HashSet, time::Duration};
use tokio::sync::mpsc;

/// How long the run waits for the cleanup turn to end. Receipt: a Devin
/// turn that ran one command (`sw_vers`) took 18.8 s from prompt to
/// `idle`; a stop is about as small, so 60 s is a tripwire, not a guess.
pub(super) const CANCEL_CLEANUP_BUDGET: Duration = Duration::from_secs(60);

/// Shown as the cleanup turn starts.
pub(super) const CLEANING_UP: &str = "acp: asked the agent to stop what the cancelled turn started";

/// Sends `prompt` on `session` and waits for the turn it starts to end:
/// an `idle` after the turn's `running`, so the `idle`s the cancel left
/// behind end nothing. Returns a notice when the turn did not end well.
pub(super) async fn clean_up<P: AcpAgentPolicy>(
    session: &ActiveSession<Agent>,
    prompt: &str,
    updates: &mut Updates,
    asks: &mut mpsc::UnboundedReceiver<AgentAsk>,
    deciders: &Deciders<'_, P>,
    cancellation: &RunCancellation,
    rejected: &mut HashSet<ToolCallId>,
) -> Result<Option<String>, Error> {
    updates.prompt(session, vec![v2::ContentBlock::from(prompt.to_owned())])?;
    let session_id = session.session_id().to_string();
    let deadline = tokio::time::sleep(CANCEL_CLEANUP_BUDGET);
    tokio::pin!(deadline);
    let mut started = false;
    loop {
        tokio::select! {
            biased;
            () = &mut deadline => return Ok(Some(format!(
                "acp: the agent did not end the turn that stops what the cancelled turn started within the cleanup budget {} s; ending the run",
                CANCEL_CLEANUP_BUDGET.as_secs(),
            ))),
            Some(ask) = asks.recv() => {
                let asker = Asker { person: None, cancellation, cancelled_by_us: false };
                // With no person, every ask is answered now: none pends.
                let pending = ask_bridge::answer(ask, deciders, asker, rejected)?;
                debug_assert!(pending.is_none(), "an unattended ask pends");
            }
            Some(inbound) = updates.next() => match inbound {
                Inbound::Took(Err(refused)) => {
                    return Ok(Some(format!("acp: the agent refused the turn that stops what the cancelled turn started: {refused}")));
                }
                Inbound::Update(notification) if notification.session_id.to_string() == session_id => {
                    match notification.update {
                        v2::SessionUpdate::StateUpdate(v2::StateUpdate::Running(_) | v2::StateUpdate::RequiresAction(_)) => started = true,
                        v2::SessionUpdate::StateUpdate(v2::StateUpdate::Idle(_)) if started => return Ok(None),
                        _ => {}
                    }
                }
                Inbound::Took(Ok(_)) | Inbound::Update(_) | Inbound::Answered => {}
            },
            _ = session.connection().incoming_closed() => {
                return Ok(Some("acp: the agent closed the connection before it stopped what the cancelled turn started".to_owned()));
            }
        }
    }
}
