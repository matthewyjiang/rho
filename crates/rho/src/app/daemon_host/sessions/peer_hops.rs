//! The tripwire on peer conversations: two sessions, neither of which
//! started the other, prompting each other in reply with no person in
//! between. Nothing else stops them: a prompt never deepens the session it
//! prompts, and each turn's end wakes the session that prompted it (see
//! `peer_wake`), which may prompt back.
//!
//! A prompt is a hop of the conversation between the session that sends it
//! and the session it prompts when the sending turn took a notice of the
//! prompted session (`PeerInbox::heard_from`): it replies. A session and one
//! it started never count: a report ends a worker's work, and its starter
//! decides whether to prompt it again. Each session's job keeps the hops it sent (see
//! `jobs::registry_hops`), and a person's prompt to either session starts
//! their count over. A hop past the prompting session's
//! `behavior.max_peer_conversation_hops` is refused before its turn starts,
//! naming the budget, the limit, the hops asked and the setting.
//!
//! Sessions are named as `Addressed`, so a prompt to another machine's
//! session counts as one to the daemon's own does; this daemon keeps only
//! the hops its own sessions sent.

use rho_protocol::{ErrorCode, RpcError};
use rho_sdk::SessionId;

use super::{super::jobs::JobId, LoadedSession, Sessions};
use crate::app::{daemon_host::jobs::JobRegistry, mesh::addressed::Addressed};

/// A prompt one of the daemon's sessions, `from`, sends `to` from a turn
/// that heard from `to`, neither having started the other: one hop of
/// their conversation.
pub(super) struct Hop {
    from_job: JobId,
    from: Addressed,
    to_job: Option<JobId>,
    to: Addressed,
    /// The prompting session's `behavior.max_peer_conversation_hops`.
    limit: u32,
}

impl Sessions {
    /// The hop that session `from`'s prompt of `to` is, if it is one. Call
    /// under `to`'s turn lock, which comes before `loaded`.
    pub(super) fn hop(&self, from: &SessionId, to: &LoadedSession) -> Option<Hop> {
        let from = self.loaded().get(from).cloned()?;
        let to_address = to.address();
        if !from.peer_wake.inbox()?.heard_from(&to_address) {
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

    /// A person prompted `session`, and its turn started: each conversation
    /// it takes part in starts over.
    pub(super) fn person_prompted(&self, session: &LoadedSession) {
        self.jobs.person_prompted(&session.job, &session.address());
    }
}

impl Hop {
    /// Refuses the hop when the conversation already took as many as the
    /// limit allows.
    pub(super) fn check(&self, jobs: &JobRegistry) -> Result<(), RpcError> {
        let hops = jobs.hops_between(
            (&self.from_job, &self.from),
            (self.to_job.as_ref(), &self.to),
        );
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

    /// Counts the hop, once its prompt started a turn.
    pub(super) fn count(self, jobs: &JobRegistry) {
        jobs.count_hop(&self.from_job, &self.to);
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
