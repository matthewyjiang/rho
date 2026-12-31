//! The tripwire on peer conversations: two sessions, neither of which
//! started the other, prompting each other in reply with nobody else in
//! between. Nothing else stops them: a prompt never deepens the session it
//! prompts, and each turn's end wakes the session that prompted it (see
//! `peer_wake`), which may prompt back.
//!
//! A message a session sends into a running turn, as a steer is, counts as
//! the prompt that starts one does.
//!
//! A prompt is a hop of the conversation between the session that sends it
//! and the session it prompts when the sending turn heard from the prompted
//! session (`PeerWake::heard_from`): that session's prompt started the turn,
//! or the turn took its notice. Either way it replies. A session and one
//! it started never count: a report ends a worker's work, and its starter
//! decides whether to prompt it again.
//!
//! Each session's job keeps the hops it sent (see `jobs::registry_hops`).
//! Every conversation of a session starts over when a person writes to it,
//! or the very session that started it does: a prompt, a steer, or, from
//! its starter, an answer to its question. So two workers of one lead go on
//! for as long as the lead directs them. A notice rho writes, as of a
//! turn's end, starts nothing over. A starter that writes to one of them by
//! itself, over and over, keeps the tripwire from ever going off.
//!
//! A hop past the prompting session's
//! `behavior.max_peer_conversation_hops` is refused before it is taken,
//! naming the budget, the limit, the hops asked, what starts the count over
//! and the setting.
//!
//! A prompt between two of the daemon's own sessions is tallied here. A
//! prompt one of them sends a linked machine's session is a hop by the same
//! rule, checked where it is sent ([`Sessions::remote_hop`]): the sending
//! turn heard from that session when that session's prompt started it, as
//! a linked machine's prompt is recorded here. Each machine counts the hops
//! its own sessions sent, as a message a person or a starter sends on the
//! other machine cannot start a count kept here over; so a conversation
//! between two machines stops once either side sent its own budget of hops.

use rho_protocol::{ErrorCode, RpcError, SessionAddress, TurnId};
use rho_sdk::SessionId;

use super::{super::jobs::JobId, marks::Sender, LoadedSession, Sessions};
use crate::app::daemon_host::jobs::JobRegistry;
use rho_sessions::app::session_address::Addressed;

/// What a message does to the conversations of the session it is sent to,
/// once its turn started ([`Tally::record`]) or took it ([`Tally::count`]).
pub(super) enum Tally {
    /// A person sent it: each conversation of the prompted session starts
    /// over.
    Person,
    /// Session `from` sent it, so the turn that reads it heard from `from`;
    /// it is a hop of their conversation when `hop` says so.
    Session { from: Addressed, hop: Option<Hop> },
    /// Nothing counts it: no session control session sent it, or it was
    /// sent again and starts nothing.
    Untracked,
}

/// A prompt one of the daemon's sessions, `from`, sends `to` from a turn
/// that heard from `to`, neither having started the other: one hop of
/// their conversation.
pub(in crate::app::daemon_host) struct Hop {
    from_job: JobId,
    from: Addressed,
    /// `to`'s job, when `to` is one of the daemon's sessions; a linked
    /// machine's session's hops back are counted there.
    to_job: Option<JobId>,
    to: Addressed,
    /// The prompting session's `behavior.max_peer_conversation_hops`.
    limit: u32,
}

impl Sessions {
    /// What the prompt `sender` sent `to`, from session `prompter` when
    /// session control names one, does to `to`'s conversations; a hop past
    /// the budget is refused. A linked machine's session's prompt is
    /// checked where it was sent. Call under `to`'s turn lock, which comes
    /// before `loaded`, so the prompts that start `to`'s turns count one at
    /// a time. A steer counts once the turn took it, after the lock was let
    /// go, so steers sent at the same moment may pass the limit together.
    pub(super) fn tally(
        &self,
        sender: Sender,
        prompter: Option<&Addressed>,
        to: &LoadedSession,
    ) -> Result<Tally, RpcError> {
        let from = match (sender, prompter) {
            (Sender::Person, _) => return Ok(Tally::Person),
            (Sender::SessionControl, None) => return Ok(Tally::Untracked),
            (Sender::SessionControl, Some(from)) => from,
        };
        let hop = match from {
            Addressed::Here(from) => self.hop(from, to),
            Addressed::There(_) => None,
        };
        if let Some(hop) = &hop {
            hop.check(&self.jobs, /*waiting*/ 0)?;
        }
        Ok(Tally::Session {
            from: from.clone(),
            hop,
        })
    }

    /// The hop that session `from`'s prompt of `to` is, if it is one.
    pub(super) fn hop(&self, from: &SessionId, to: &LoadedSession) -> Option<Hop> {
        let from = self.loaded().get(from).cloned()?;
        let to_address = to.address();
        if !from.peer_wake.links.heard_from(&to_address) {
            return None;
        }
        if self.jobs.started_one_another(&from.job, &to.job) {
            return None;
        }
        Some(Hop {
            from_job: from.job.clone(),
            from: from.address(),
            to_job: Some(to.job.clone()),
            to: to_address,
            limit: from.config().max_peer_conversation_hops,
        })
    }

    /// The hop that session `from`'s prompt of `to`, a linked machine's
    /// session, is, checked before the prompt is sent: refused past the
    /// budget, and `None` when it is no hop, as when `from` and `to`
    /// started one another or `from`'s turn did not hear from `to`. Count it
    /// with [`Self::count_remote_hop`] once `to`'s machine took the prompt.
    pub(in crate::app::daemon_host) fn remote_hop(
        &self,
        from: &SessionId,
        to: &SessionAddress,
    ) -> Result<Option<Hop>, RpcError> {
        let Some(from) = self.loaded().get(from).cloned() else {
            return Ok(None);
        };
        let started_by_from = self.remote_children.get().is_some_and(|children| {
            children.started_by(to, &rho_protocol::SessionId::new(from.id.to_string()))
        });
        let to = &Addressed::There(to.clone());
        if started_by_from
            || !from.peer_wake.links.heard_from(to)
            || self.jobs.parent_address_of(&from.job).as_ref() == Some(to)
        {
            return Ok(None);
        }
        let hop = Hop {
            from_job: from.job.clone(),
            from: from.address(),
            to_job: None,
            to: to.clone(),
            limit: from.config().max_peer_conversation_hops,
        };
        hop.check(&self.jobs, /*waiting*/ 0)?;
        Ok(Some(hop))
    }

    /// Counts `hop`, which [`Self::remote_hop`] checked, once its prompt was
    /// taken.
    pub(in crate::app::daemon_host) fn count_remote_hop(&self, hop: &Hop) {
        self.jobs.count_hop(&hop.from_job, &hop.to);
    }
}

impl Tally {
    /// Records what the prompt did, once its turn `turn` of `to` started. A
    /// linked machine's session that sent it is owed the notice of the
    /// turn's end, which its job keeps until it is handed to that machine's
    /// outbox (see `remote_notices`): as the turn's starter, or as its
    /// prompter when `to` reports to another session. When `to` reports to
    /// that very session, which the turn owes already, it asks more of `to`:
    /// `to` owes it a report.
    pub(super) fn record(self, jobs: &JobRegistry, to: &LoadedSession, turn: &TurnId) {
        self.count(jobs, to);
        match self {
            Self::Session { from, .. } => {
                if let Addressed::There(_) = &from {
                    match to.peer_wake.reports_to() {
                        Some(starter) if *starter == from => jobs.owe_word(&to.job, &from),
                        Some(_) => jobs.owe_prompter(&to.job, turn, &from),
                        None => jobs.owe_starter(&to.job, turn, &from),
                    }
                }
                to.peer_wake.links.heard_message_from(from);
            }
            Self::Person | Self::Untracked => {}
        }
    }

    /// Counts the message, once `to` took it: the hop it is, or the
    /// conversations it starts over.
    pub(super) fn count(&self, jobs: &JobRegistry, to: &LoadedSession) {
        match self {
            Self::Person => jobs.person_wrote(&to.job, &to.address()),
            Self::Session { from, hop } => {
                jobs.session_wrote(&to.job, &to.address(), from);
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
    pub(super) fn check(&self, jobs: &JobRegistry, waiting: usize) -> Result<(), RpcError> {
        let hops = match &self.to_job {
            Some(to_job) => jobs.hops_between((&self.from_job, &self.from), (to_job, &self.to)),
            None => jobs.hops_sent(&self.from_job, &self.to),
        };
        let hops = hops.saturating_add(u32::try_from(waiting).unwrap_or(u32::MAX));
        let asked = hops.saturating_add(1);
        if asked <= self.limit {
            return Ok(());
        }
        Err(RpcError::new(
            ErrorCode::PeerConversationLimit,
            format!(
                "peer conversation budget: limit {limit}, asked {asked}; sessions {from} and {to} \
                 have replied to each other {hops} times; the count starts over once a person \
                 writes to either, or the session that started one of them writes to that one \
                 (the limit is `behavior.max_peer_conversation_hops` in config.toml)",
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
