//! How a session's turns are recorded in the job registry once it is added.

use super::{stopping, unattended::SavedOpening, writing, LoadedSession};
use crate::app::{
    daemon_host::jobs::{JobAgent, JobRecord, JobRegistry, PreparedJob, RegisterError, SessionJob},
    mesh::addressed::Addressed,
};
use rho_protocol::{ErrorCode, RpcError};
use rho_sdk::SessionId;

/// What a session's job records of it as the session opens.
pub(super) struct JobOpening {
    /// The agent it runs as.
    agent: JobAgent,
    /// The title it opens with, its saved one, if it has one.
    title: Option<String>,
    /// The session it reports to, if it reports to its starter.
    reports_to: Option<Addressed>,
    /// What the daemon opens it with later with no client.
    opening: SavedOpening,
}

/// How a session's turns are recorded once it is added.
pub(super) enum SessionJobRecord {
    /// On a new job, registered as the session is added.
    Register(JobRecord),
    /// On the session's last job, which an earlier daemon or an earlier load
    /// recorded.
    Reuse(JobRecord),
}

impl SessionJobRecord {
    pub(super) fn job(&self) -> &JobRecord {
        match self {
            Self::Register(record) | Self::Reuse(record) => record,
        }
    }

    /// Writes the record of a new job for `session`, which runs as `agent`,
    /// for [`ReadyJobRecord::claim`]. Before `loaded` is taken: this waits
    /// for the disk, which nothing under that lock may.
    pub(super) async fn prepare(
        self,
        jobs: &JobRegistry,
        agent: JobAgent,
        session: &LoadedSession,
    ) -> Result<ReadyJobRecord, RpcError> {
        let opening = JobOpening {
            agent,
            title: session.feed.title(),
            reports_to: session.peer_wake.reports_to().cloned(),
            opening: SavedOpening::of(session),
        };
        match self {
            Self::Register(record) => {
                let JobOpening {
                    agent,
                    title,
                    reports_to,
                    opening,
                } = opening;
                let record = JobRecord {
                    agent: Some(agent),
                    title,
                    reports_to,
                    opening: Some(opening),
                    ..record
                };
                let prepared = jobs.prepare(record).await.map_err(not_recorded)?;
                Ok(ReadyJobRecord::Register(prepared))
            }
            Self::Reuse(record) => Ok(ReadyJobRecord::Reuse(Box::new((record, opening)))),
        }
    }
}

/// A [`SessionJobRecord`] that waits for the disk no more.
pub(super) enum ReadyJobRecord {
    Register(PreparedJob),
    Reuse(Box<(JobRecord, JobOpening)>),
}

fn not_recorded(error: RegisterError) -> RpcError {
    match error {
        // Stopping, or restarting for an upgrade.
        RegisterError::Closed => stopping(),
        RegisterError::Io(error) => RpcError::new(
            ErrorCode::InternalError,
            format!("could not record the session's job: {error}"),
        ),
    }
}

impl ReadyJobRecord {
    /// Records the job in `jobs` as the one of `session`'s turns, refusing
    /// it when the registry no longer agrees, as when another job began
    /// writing the session while it reopened (#1661).
    pub(super) fn claim(self, jobs: &JobRegistry, session: &SessionId) -> Result<(), RpcError> {
        match (self, jobs.session_job(session)) {
            (Self::Register(prepared), SessionJob::New) => jobs.add(prepared).map_err(not_recorded),
            (Self::Reuse(reused), SessionJob::Last(last)) if last.id == reused.0.id => {
                let (
                    record,
                    JobOpening {
                        agent,
                        title,
                        reports_to,
                        opening,
                    },
                ) = *reused;
                // The session reopens with the grant its environment
                // carries, held to the job's limit, so its record says the
                // same.
                jobs.reopened(session);
                jobs.set_grant(&record.id, record.grant);
                jobs.set_agent(&record.id, agent);
                jobs.set_reports_to(&record.id, reports_to.as_ref());
                jobs.set_opening(&record.id, opening);
                if let Some(title) = title {
                    jobs.set_title(&record.id, &title);
                }
                Ok(())
            }
            (_, SessionJob::Busy(job)) => Err(writing(&job, session)),
            (Self::Register(_) | Self::Reuse(_), SessionJob::New | SessionJob::Last(_)) => {
                Err(RpcError::new(
                    ErrorCode::SessionBusy,
                    format!("session {session}'s job changed while the daemon opened it"),
                ))
            }
        }
    }
}

#[cfg(test)]
#[path = "job_record_tests.rs"]
mod tests;
