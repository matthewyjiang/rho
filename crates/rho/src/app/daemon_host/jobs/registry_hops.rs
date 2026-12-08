//! How far each peer conversation of the daemon's sessions went since a
//! person last prompted either side (see `sessions/peer_hops.rs`). Each
//! session's job keeps the hops that session sent ([`JobRecord::peer_hops`]),
//! so a restart keeps the count, and a conversation between two of the
//! daemon's sessions counts the hops of both. Peers are named as
//! `Addressed`, so the same records can count another machine's.

use serde::{Deserialize, Serialize};

use super::{persist, starter_job, JobRegistry};
use crate::app::{
    daemon_host::jobs::{JobId, JobRecord},
    mesh::addressed::Addressed,
};

/// The hops a session sent one peer, as its job keeps them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::app::daemon_host) struct PeerHops {
    pub(in crate::app::daemon_host) peer: Addressed,
    pub(in crate::app::daemon_host) hops: u32,
}

impl JobRegistry {
    /// The hops of the conversation between two of the daemon's sessions,
    /// each named with its job: those `from` sent `to`, and those `to` sent
    /// back.
    pub(in crate::app::daemon_host) fn hops_between(
        &self,
        (from_job, from): (&JobId, &Addressed),
        (to_job, to): (&JobId, &Addressed),
    ) -> u32 {
        let jobs = self.lock();
        let sent =
            |job: &JobId, peer: &Addressed| jobs.get(job).map_or(0, |record| sent_to(record, peer));
        sent(from_job, to).saturating_add(sent(to_job, from))
    }

    /// The hops job `from`'s session sent `to`, a linked machine's session,
    /// which counts those sent back on its own machine.
    pub(in crate::app::daemon_host) fn hops_sent(&self, from: &JobId, to: &Addressed) -> u32 {
        self.lock()
            .get(from)
            .map_or(0, |record| sent_to(record, to))
    }

    /// The linked machine's session that started job `id`'s session, if
    /// one did.
    pub(in crate::app::daemon_host) fn parent_address_of(&self, id: &JobId) -> Option<Addressed> {
        self.lock()
            .get(id)
            .and_then(|record| record.parent_address.clone())
    }

    /// Counts one more hop from job `from`'s session to `to`.
    pub(in crate::app::daemon_host) fn count_hop(&self, from: &JobId, to: &Addressed) {
        let mut jobs = self.lock();
        let Some(record) = jobs.get_mut(from) else {
            return;
        };
        match record.peer_hops.iter_mut().find(|sent| sent.peer == *to) {
            Some(sent) => sent.hops = sent.hops.saturating_add(1),
            None => record.peer_hops.push(PeerHops {
                peer: to.clone(),
                hops: 1,
            }),
        }
        persist(&self.store, record);
    }

    /// A person prompted `session`, whose job is `id`: each conversation it
    /// takes part in starts over, the hops it sent and those sent to it.
    pub(in crate::app::daemon_host) fn person_prompted(&self, id: &JobId, session: &Addressed) {
        let mut jobs = self.lock();
        for (job, record) in jobs.iter_mut() {
            let before = record.peer_hops.len();
            if job == id {
                record.peer_hops.clear();
            } else {
                record.peer_hops.retain(|sent| sent.peer != *session);
            }
            if record.peer_hops.len() != before {
                persist(&self.store, record);
            }
        }
    }

    /// Whether the session of job `one` started the session of job
    /// `other`, or the other way round: the job that started one writes the
    /// other, as [`JobRegistry::may_answer`] names a starter.
    pub(in crate::app::daemon_host) fn started_one_another(
        &self,
        one: &JobId,
        other: &JobId,
    ) -> bool {
        let jobs = self.lock();
        let session = |job: &JobId| jobs.get(job)?.subject.session();
        let opener = |job: &JobId| starter_job(&jobs, job)?.subject.session();
        let opened = |opened: &JobId, by: &JobId| {
            opener(opened).is_some_and(|opener| Some(opener) == session(by))
        };
        opened(other, one) || opened(one, other)
    }
}

/// The hops `record`'s session sent `peer`.
fn sent_to(record: &JobRecord, peer: &Addressed) -> u32 {
    record
        .peer_hops
        .iter()
        .find(|sent| sent.peer == *peer)
        .map_or(0, |sent| sent.hops)
}

#[cfg(test)]
#[path = "registry_hops_tests.rs"]
mod tests;
