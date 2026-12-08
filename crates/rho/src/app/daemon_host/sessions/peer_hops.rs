//! The tripwire on peer conversations: two sessions, neither of which
//! started the other, prompting each other in reply with no person in
//! between. Nothing else stops them: a prompt never deepens the session it
//! prompts, and each turn's end wakes the session that prompted it (see
//! `peer_wake`), which may prompt back.
//!
//! A prompt is a hop of the conversation between the session that sends it
//! and the session it prompts when the sending turn heard from the prompted
//! session (`PeerWake::heard_from`): that session's prompt started the turn,
//! or the turn took its notice. Either way it replies. A session and one
//! it started never count: a report ends a worker's work, and its starter
//! decides whether to prompt it again. Each session's job keeps the hops it sent (see
//! `jobs::registry_hops`), and a person's prompt to either session starts
//! their count over. A hop past the prompting session's
//! `behavior.max_peer_conversation_hops` is refused before its turn starts,
//! naming the budget, the limit, the hops asked and the setting.
//!
//! Only a prompt between two of the daemon's own sessions is tallied here.
//! The job records name peers as `Addressed`, so a prompt one of them sends
//! another machine's session can be counted the same way once session
//! control reaches other machines, by a check where that prompt is sent.

use rho_protocol::{ErrorCode, RpcError};
use rho_sdk::SessionId;

use super::{super::jobs::JobId, marks::Sender, LoadedSession, Sessions};
use crate::app::{daemon_host::jobs::JobRegistry, mesh::addressed::Addressed};

/// What a prompt does to the conversations of the session it prompts, once
/// its turn started ([`Tally::record`]).
pub(super) enum Tally {
    /// A person sent it: each conversation of the prompted session starts
    /// over.
    Person,
    /// Session `from` sent it, so the turn it starts heard from `from`; it
    /// is a hop of their conversation when `hop` says so.
    Session { from: Addressed, hop: Option<Hop> },
    /// Nothing counts it: no session control session sent it, or it was
    /// sent again and starts nothing.
    Untracked,
}

/// A prompt one of the daemon's sessions, `from`, sends `to` from a turn
/// that heard from `to`, neither having started the other: one hop of
/// their conversation.
pub(super) struct Hop {
    from_job: JobId,
    from: Addressed,
    to_job: JobId,
    to: Addressed,
    /// The prompting session's `behavior.max_peer_conversation_hops`.
    limit: u32,
}

impl Sessions {
    /// What the prompt `sender` sent `to`, from session `prompter` when
    /// session control names one, does to `to`'s conversations; a hop past
    /// the budget is refused. Call under `to`'s turn lock, which comes
    /// before `loaded`, so `to`'s prompts count one at a time.
    pub(super) fn tally(
        &self,
        sender: Sender,
        prompter: Option<&SessionId>,
        to: &LoadedSession,
    ) -> Result<Tally, RpcError> {
        let from = match (sender, prompter) {
            (Sender::Person, _) => return Ok(Tally::Person),
            (Sender::SessionControl, None) => return Ok(Tally::Untracked),
            (Sender::SessionControl, Some(from)) => from,
        };
        let hop = self.hop(from, to);
        if let Some(hop) = &hop {
            hop.check(&self.jobs)?;
        }
        Ok(Tally::Session {
            from: Addressed::Here(from.clone()),
            hop,
        })
    }

    /// The hop that session `from`'s prompt of `to` is, if it is one.
    fn hop(&self, from: &SessionId, to: &LoadedSession) -> Option<Hop> {
        let from = self.loaded().get(from).cloned()?;
        let to_address = to.address();
        if !from.peer_wake.heard_from(&to_address) {
            return None;
        }
        if self.jobs.started_one_another(&from.job, &to.job) {
            return None;
        }
        Some(Hop {
            from_job: from.job.clone(),
            from: from.address(),
            to_job: to.job.clone(),
            to: to_address,
            limit: from.config().max_peer_conversation_hops,
        })
    }
}

impl Tally {
    /// Records what the prompt did, once its turn of `to` started.
    pub(super) fn record(self, jobs: &JobRegistry, to: &LoadedSession) {
        match self {
            Self::Person => jobs.person_prompted(&to.job, &to.address()),
            Self::Session { from, hop } => {
                to.peer_wake.prompted_by_session(from);
                if let Some(hop) = hop {
                    jobs.count_hop(&hop.from_job, &hop.to);
                }
            }
            Self::Untracked => {}
        }
    }
}

impl Hop {
    /// Refuses the hop when the conversation already took as many as the
    /// limit allows.
    fn check(&self, jobs: &JobRegistry) -> Result<(), RpcError> {
        let hops = jobs.hops_between((&self.from_job, &self.from), (&self.to_job, &self.to));
        let asked = hops.saturating_add(1);
        if asked <= self.limit {
            return Ok(());
        }
        Err(RpcError::new(
            ErrorCode::PeerConversationLimit,
            format!(
                "peer conversation budget: limit {limit}, asked {asked}; sessions {from} and {to} \
                 have prompted each other in reply {hops} times since a person last prompted \
                 either, and a person's prompt to either starts the count over (the limit is \
                 `behavior.max_peer_conversation_hops` in config.toml)",
                limit = self.limit,
                from = named(&self.from),
                to = named(&self.to),
            ),
        ))
    }
}

/// How a refusal names `session`: by its id, and another machine's by its
/// machine's too.
fn named(session: &Addressed) -> String {
    match session {
        Addressed::Here(session) => session.as_str().to_owned(),
        Addressed::There(address) => format!("{}:{}", address.machine, address.session),
    }
}

#[cfg(test)]
#[path = "peer_hops_tests.rs"]
mod tests;
