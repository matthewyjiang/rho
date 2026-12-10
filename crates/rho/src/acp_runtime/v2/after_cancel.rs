//! The turn a run sends after a turn it cancelled ended, for an agent
//! whose `session/cancel` ends the turn but not what the turn started
//! ([`AcpAgentPolicy::after_cancel`]): the agent is asked to stop it, and
//! the run ends once the agent took that prompt. It does not wait for the
//! turn, which the agent runs on its own machine: a cancel is also how the
//! daemon stops a turn when it stops or a turn runs out of time, and those
//! wait on the run.
//!
//! [`AcpAgentPolicy::after_cancel`]: crate::acp_runtime::policy::AcpAgentPolicy::after_cancel

use super::{Inbound, Updates};
use agent_client_protocol::{
    v2::{schema as v2, ActiveSession},
    Agent, Error,
};
use std::time::Duration;

/// How long the run waits for the agent to take the prompt. Receipt
/// (Devin CLI 3000.16.16): a new cloud session's first prompt returned in
/// 1.7 s, claiming its VM. The daemon gives its turns 4 s to save as it
/// stops (`DRAIN_TIMEOUT` in `app/daemon_host/sessions/stop.rs`): the
/// cancel's 200 ms grace, this 3 s, and the agent's 200 ms termination
/// grace leave 0.6 s for the save.
pub(super) const TAKEN_BUDGET: Duration = Duration::from_secs(3);

/// Sends `prompt` on `session` and waits for the agent to take it, after
/// the answers to the `unanswered` prompts sent before it, which arrive
/// first ([`Inbound::Took`] names no prompt): what happened, as a notice.
pub(super) async fn clean_up(
    session: &ActiveSession<Agent>,
    prompt: &str,
    updates: &mut Updates,
    mut unanswered: usize,
) -> Result<String, Error> {
    updates.prompt(session, vec![v2::ContentBlock::from(prompt.to_owned())])?;
    let deadline = tokio::time::sleep(TAKEN_BUDGET);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            biased;
            () = &mut deadline => return Ok(format!(
                "acp: the agent did not take the prompt to stop what the cancelled turn started within {} s; ending the run",
                TAKEN_BUDGET.as_secs(),
            )),
            Some(inbound) = updates.next() => match inbound {
                Inbound::Took(_) if unanswered > 0 => unanswered -= 1,
                Inbound::Took(Ok(_)) => {
                    return Ok("acp: asked the agent to stop what the cancelled turn started".to_owned());
                }
                Inbound::Took(Err(refused)) => {
                    return Ok(format!("acp: the agent refused the prompt to stop what the cancelled turn started: {refused}"));
                }
                Inbound::Update(_) | Inbound::Answered => {}
            },
            _ = session.connection().incoming_closed() => {
                return Ok("acp: the agent closed the connection before it took the prompt to stop what the cancelled turn started".to_owned());
            }
        }
    }
}
