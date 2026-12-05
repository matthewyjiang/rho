//! What a session job's turns owe the session that started them: whether
//! a turn owes its starter the notice of its end, what it reported, and the
//! ends no daemon told (see `sessions/peer_wake.rs`).

use super::{persist, JobRegistry};
use crate::app::daemon_host::jobs::{JobId, JobRecord, JobState, JobStore, JobSubject, TurnEnd};

impl JobRegistry {
    /// Records that job `id`'s turn `turn` owes session `starter` the notice
    /// of its end, as the `sessions` call that started it asked (see
    /// `sessions/peer_wake.rs`). Does nothing once another turn started.
    pub(in crate::app::daemon_host) fn owe_starter(
        &self,
        id: &JobId,
        turn: &rho_protocol::TurnId,
        starter: &rho_sdk::SessionId,
    ) {
        let mut jobs = self.lock();
        if let Some(record) = jobs.get_mut(id) {
            let current = record.turn.as_mut();
            if let Some(turn) = current.filter(|current| current.id == *turn) {
                turn.starter = Some(starter.clone());
                persist(&self.store, record);
            }
        }
    }

    /// Records that job `id`'s turn `turn` reported `report` to the session
    /// that started its session. Does nothing once another turn started.
    pub(in crate::app::daemon_host) fn report_turn(
        &self,
        id: &JobId,
        turn: &rho_protocol::TurnId,
        report: crate::app::starter_report::ReportKind,
    ) {
        let mut jobs = self.lock();
        if let Some(record) = jobs.get_mut(id) {
            let current = record.turn.as_mut();
            if let Some(turn) = current.filter(|current| current.id == *turn) {
                turn.report = Some(report);
                persist(&self.store, record);
            }
        }
    }

    /// The session job `id`'s last turn tells of its end, if one does.
    pub(in crate::app::daemon_host) fn starter_of(&self, id: &JobId) -> Option<rho_sdk::SessionId> {
        self.lock().get(id)?.turn.as_ref()?.starter.clone()
    }

    /// Records that job `id`'s turn `turn` told its starter of its end in
    /// this daemon's memory, so no later daemon tells it again. Does
    /// nothing once another turn started.
    pub(in crate::app::daemon_host) fn told_starter(
        &self,
        id: &JobId,
        turn: &rho_protocol::TurnId,
    ) {
        let mut jobs = self.lock();
        if let Some(record) = jobs.get_mut(id) {
            let current = record.turn.as_mut();
            if let Some(turn) =
                current.filter(|current| current.id == *turn && current.starter.is_some())
            {
                turn.starter = None;
                persist(&self.store, record);
            }
        }
    }

    /// What job `id`'s last turn owes `starter`, whose call started it or
    /// the interrupted turn it continues. An ended turn's untold end is
    /// taken, on disk too, so `starter` hears of it once. Call under the
    /// job's session's turn lock, which the turn ends under.
    pub(in crate::app::daemon_host) fn owing(
        &self,
        id: &JobId,
        starter: &rho_sdk::SessionId,
    ) -> Owing {
        let mut jobs = self.lock();
        let Some(record) = jobs.get_mut(id) else {
            return Owing::Nothing;
        };
        let owes = record
            .turn
            .as_ref()
            .is_some_and(|turn| turn.starter.as_ref() == Some(starter));
        if !owes {
            return Owing::Nothing;
        }
        if record.state.in_progress() {
            return Owing::Running;
        }
        match take_untold(&self.store, record, starter) {
            Some(untold) => Owing::Ended(untold),
            None => Owing::Nothing,
        }
    }

    /// Job `id`'s last turn's end, which `starter` was never told of, if
    /// it ended so: see [`Self::take_untold_ends`].
    pub(in crate::app::daemon_host) fn take_untold_end(
        &self,
        id: &JobId,
        starter: &rho_sdk::SessionId,
    ) -> Option<UntoldEnd> {
        take_untold(&self.store, self.lock().get_mut(id)?, starter)
    }

    /// The ended last turns that `starter` started, or that continue one it
    /// started, which no daemon told it of: a daemon's end interrupted them,
    /// or they ended while `starter` was not loaded to hear. Leaves out the
    /// sessions `skip` names, as one whose turn will continue and tell of
    /// its own end. Each is taken, on disk too, so `starter` hears of it
    /// once.
    pub(in crate::app::daemon_host) fn take_untold_ends(
        &self,
        starter: &rho_sdk::SessionId,
        skip: impl Fn(&rho_sdk::SessionId) -> bool,
    ) -> Vec<UntoldEnd> {
        let mut jobs = self.lock();
        jobs.values_mut()
            .filter(|record| {
                record
                    .subject
                    .session()
                    .is_none_or(|session| !skip(session))
            })
            .filter_map(|record| take_untold(&self.store, record, starter))
            .collect()
    }
}

/// What a session job's last turn owes the session that started it (see
/// [`JobRegistry::owing`]).
pub(in crate::app::daemon_host) enum Owing {
    Nothing,
    /// The turn runs, and tells of its end as it ends.
    Running,
    /// The turn ended untold.
    Ended(UntoldEnd),
}

/// `record`'s last turn's end, if the turn ended without telling `starter`,
/// which it owed: taken, so the record owes it no more.
fn take_untold(
    store: &JobStore,
    record: &mut JobRecord,
    starter: &rho_sdk::SessionId,
) -> Option<UntoldEnd> {
    let JobSubject::Session { session } = &record.subject else {
        return None;
    };
    let (JobState::Ended(end), Some(turn)) = (&record.state, record.turn.as_mut()) else {
        return None;
    };
    if turn.starter.as_ref() != Some(starter) {
        return None;
    }
    turn.starter = None;
    let untold = UntoldEnd {
        session: session.clone(),
        title: record.title.clone(),
        end: end.clone(),
        outcome: record.outcome.clone(),
        report: turn.report,
    };
    persist(store, record);
    Some(untold)
}

/// A session's ended turn that its starter was never told of (see
/// [`JobRegistry::take_untold_ends`]).
pub(in crate::app::daemon_host) struct UntoldEnd {
    pub(in crate::app::daemon_host) session: rho_sdk::SessionId,
    pub(in crate::app::daemon_host) title: Option<String>,
    pub(in crate::app::daemon_host) end: TurnEnd,
    pub(in crate::app::daemon_host) outcome: Option<rho_protocol::TurnOutcome>,
    /// What the turn reported, for a session that reports to its starter.
    pub(in crate::app::daemon_host) report: Option<crate::app::starter_report::ReportKind>,
}
