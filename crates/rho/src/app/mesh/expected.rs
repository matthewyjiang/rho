//! The turns this machine's sessions started on linked machines that still
//! owe them a notice of how they ended, which keep each such session
//! loaded and awake to hear it, as a turn on this machine does
//! (`app::peer_sessions::Expectation`).
//!
//! Session control expects a turn before it sends the prompt that starts
//! it, so the notice of a turn that ends at once still finds it, and
//! withdraws it if that machine refused the prompt. The notice that the
//! turn ended, or that its session stopped, fulfils it as it is told
//! ([`ExpectedTurns::fulfil`]); unlinking the machine withdraws every one
//! of its turns ([`ExpectedTurns::machine_gone`]), once each session that
//! expected one was told. They live in this
//! daemon's memory only: after a restart, the notice still comes, and is
//! told as the session it is for loads.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rho_protocol::{DaemonId, SessionAddress, SessionId};

use crate::app::{
    mesh::addressed::Addressed,
    peer_sessions::{Expectation, PeerInbox},
};

/// The turns on linked machines that still owe this machine's sessions a
/// notice. Cloning shares them.
#[derive(Clone, Default)]
pub(crate) struct ExpectedTurns(Arc<Mutex<Vec<Expected>>>);

struct Expected {
    /// The session here that is owed.
    starter: SessionId,
    /// The session there whose turn owes it.
    address: SessionAddress,
    _expectation: Expectation,
}

impl ExpectedTurns {
    /// Has `starter`, whose notices arrive in `inbox`, expect a notice of
    /// the turn it is about to start in the session at `address`; whether
    /// that is a new expectation, which the caller withdraws should the
    /// turn not start. One expected already, as of a turn still running,
    /// stands.
    pub(crate) fn expect(
        &self,
        starter: &SessionId,
        inbox: &PeerInbox,
        address: &SessionAddress,
    ) -> bool {
        let mut expected = self.lock();
        if expected
            .iter()
            .any(|kept| kept.starter == *starter && kept.address == *address)
        {
            return false;
        }
        expected.push(Expected {
            starter: starter.clone(),
            address: address.clone(),
            _expectation: inbox.expect(Addressed::There(address.clone())),
        });
        true
    }

    /// Withdraws what `starter` expects of the session at `address`: its
    /// turn did not start, or it ended and that notice was just told.
    pub(crate) fn fulfil(&self, starter: &SessionId, address: &SessionAddress) {
        // Dropped outside the lock, which tells the inbox's waiters.
        let withdrawn: Vec<Expected> = {
            let mut expected = self.lock();
            let (gone, kept) = std::mem::take(&mut *expected)
                .into_iter()
                .partition(|kept| kept.starter == *starter && kept.address == *address);
            *expected = kept;
            gone
        };
        drop(withdrawn);
    }

    /// The turns machine `machine` owes: each session here that expects
    /// one, and the session there.
    pub(crate) fn of_machine(&self, machine: &DaemonId) -> Vec<(SessionId, SessionAddress)> {
        self.lock()
            .iter()
            .filter(|kept| kept.address.machine == *machine)
            .map(|kept| (kept.starter.clone(), kept.address.clone()))
            .collect()
    }

    /// Withdraws every turn machine `machine` owed, as it is unlinked.
    pub(crate) fn machine_gone(&self, machine: &DaemonId) {
        // Dropped outside the lock, which tells the inboxes' waiters.
        let withdrawn: Vec<Expected> = {
            let mut expected = self.lock();
            let (gone, kept) = std::mem::take(&mut *expected)
                .into_iter()
                .partition(|kept| kept.address.machine == *machine);
            *expected = kept;
            gone
        };
        drop(withdrawn);
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Expected>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
