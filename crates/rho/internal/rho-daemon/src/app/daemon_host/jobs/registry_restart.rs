//! What the restart hands to the next daemon, once. A turn either
//! continues or wakes the local sessions it owes its end, never both.

use super::{persist, JobId, JobRecord, JobRegistry};
use rho_daemon_link::daemon::Ending;
use rho_sdk::SessionId;
use std::{
    collections::{BTreeMap, HashMap},
    sync::atomic::Ordering,
};

#[derive(Default)]
pub(in crate::app::daemon_host) struct RestartWork {
    pub(in crate::app::daemon_host) resume: Vec<SessionId>,
    pub(in crate::app::daemon_host) starters: HashMap<SessionId, Vec<JobId>>,
}

impl JobRegistry {
    /// A stop asked for after a restart clears the marks already made.
    pub(in crate::app::daemon_host) fn stopping_for(&self, ending: Ending) {
        let mut jobs = self.lock();
        let restarting = match ending {
            Ending::Stop | Ending::Replace => false,
            Ending::Restart => true,
        };
        self.restarting.store(restarting, Ordering::Relaxed);
        if !restarting {
            let work = self.take_marks(&mut jobs);
            drop(jobs);
            if !work.resume.is_empty() || !work.starters.is_empty() {
                self.store.all_saved();
            }
        }
    }

    /// Every start clears the marks on disk before serving any client.
    pub(in crate::app::daemon_host) fn take_restart_interrupted(&self) -> RestartWork {
        let work = self.take_marks(&mut self.lock());
        self.store.all_saved();
        work
    }

    fn take_marks(&self, jobs: &mut BTreeMap<JobId, JobRecord>) -> RestartWork {
        let mut work = RestartWork::default();
        for record in jobs.values_mut() {
            let resume = std::mem::take(&mut record.resume_after_restart);
            let wake = std::mem::take(&mut record.wake_starter_after_restart);
            if !resume && !wake {
                continue;
            }
            persist(&self.store, record);
            if resume {
                work.resume.extend(record.subject.session().cloned());
            } else if let Some(turn) = &record.turn {
                for address in turn.starter.iter().chain(&turn.prompter) {
                    if let Some(id) = address.local() {
                        work.starters
                            .entry(id.clone())
                            .or_default()
                            .push(record.id.clone());
                    }
                }
            }
        }
        work
    }
}
