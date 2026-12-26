//! The reports a session made to its starter that no turn of the starter
//! took yet (see `app::starter_report`), each kept on the session's job
//! with its own text, whatever turns the session takes next, whether it
//! stays loaded, and across a daemon restart.
//!
//! A turn's record keeps only the last turn's end, so a report is no part
//! of it: the turn that made a report ends having told its starter nothing
//! more, and the report stays until its own notice is delivered.

use serde::{Deserialize, Serialize};

use super::{persist, JobRegistry};
use crate::app::{
    daemon_host::jobs::{JobId, JobRecord, JobSubject},
    mesh::addressed::Addressed,
    starter_report::{Report, ReportId},
};

/// A report no turn of its starter took yet, as its session's job keeps it
/// ([`JobRecord::reports`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::app::daemon_host) struct KeptReport {
    /// The session it goes to.
    starter: Addressed,
    #[serde(flatten)]
    report: Report,
}

/// A report its starter has yet to take, to be told (see
/// [`JobRegistry::untold_reports`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) struct UntoldReport {
    pub(in crate::app::daemon_host) job: JobId,
    pub(in crate::app::daemon_host) session: rho_sdk::SessionId,
    pub(in crate::app::daemon_host) title: Option<String>,
    pub(in crate::app::daemon_host) starter: Addressed,
    pub(in crate::app::daemon_host) report: Report,
}

impl KeptReport {
    /// `reports`, each to be told to `starter`.
    pub(in crate::app::daemon_host) fn to(starter: &Addressed, reports: Vec<Report>) -> Vec<Self> {
        let kept = reports.into_iter().map(|report| Self {
            starter: starter.clone(),
            report,
        });
        kept.collect()
    }
}

impl JobRegistry {
    /// Keeps `reports`, which job `id`'s session just made to `starter`,
    /// oldest first, after those it still keeps, each until its notice is
    /// delivered ([`JobRegistry::delivered`]).
    pub(in crate::app::daemon_host) fn keep_reports(
        &self,
        id: &JobId,
        starter: &Addressed,
        reports: Vec<Report>,
    ) {
        if reports.is_empty() {
            return;
        }
        let mut jobs = self.lock();
        let Some(record) = jobs.get_mut(id) else {
            return;
        };
        keep(record, KeptReport::to(starter, reports));
        persist(&self.store, record);
    }

    /// The reports job `id`'s session made that `starter` has yet to take,
    /// oldest first.
    pub(in crate::app::daemon_host) fn untold_reports(
        &self,
        id: &JobId,
        starter: &Addressed,
    ) -> Vec<UntoldReport> {
        let jobs = self.lock();
        jobs.get(id)
            .into_iter()
            .flat_map(untold)
            .filter(|untold| untold.starter == *starter)
            .collect()
    }

    /// Every report that goes to a session `wanted` names and that this one
    /// has yet to take, each reporting session's oldest first.
    pub(in crate::app::daemon_host) fn all_untold_reports(
        &self,
        wanted: impl Fn(&Addressed) -> bool,
    ) -> Vec<UntoldReport> {
        let jobs = self.lock();
        jobs.values()
            .flat_map(untold)
            .filter(|untold| wanted(&untold.starter))
            .collect()
    }
}

/// The reports `record`'s session made that no starter took yet, oldest
/// first.
fn untold(record: &JobRecord) -> impl Iterator<Item = UntoldReport> + '_ {
    let session = match &record.subject {
        JobSubject::Session { session } => Some(session),
        // Only a session reports to a starter.
        JobSubject::Subagent { .. } | JobSubject::Workflow { .. } => None,
    };
    session.into_iter().flat_map(|session| {
        record.reports.iter().map(|kept| UntoldReport {
            job: record.id.clone(),
            session: session.clone(),
            title: record.title.clone(),
            starter: kept.starter.clone(),
            report: kept.report.clone(),
        })
    })
}

/// Keeps `reports` on `record`, but for those it keeps already, as from a turn
/// whose end the daemon's stop recorded first ([`JobRecord::end_ahead`]).
pub(super) fn keep(record: &mut JobRecord, reports: Vec<KeptReport>) {
    for new in reports {
        if !(record.reports.iter()).any(|kept| kept.report.id == new.report.id) {
            record.reports.push(new);
        }
    }
}

/// The report `id`'s notice was delivered: `record` keeps it no more;
/// whether it did.
pub(super) fn delivered(record: &mut JobRecord, id: &ReportId) -> bool {
    let kept = record.reports.len();
    record.reports.retain(|kept| kept.report.id != *id);
    record.reports.len() != kept
}

#[cfg(test)]
#[path = "registry_reports_tests.rs"]
mod tests;
