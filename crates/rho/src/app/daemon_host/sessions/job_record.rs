//! How a session's turns are recorded in the job registry once it is added.

use super::{stopping, unattended::SavedOpening, writing};
use crate::app::daemon_host::jobs::{JobAgent, JobRecord, JobRegistry, RegisterError, SessionJob};
use rho_protocol::{ErrorCode, RpcError};
use rho_sdk::SessionId;
use rho_sessions::app::session_address::Addressed;

/// What a session's job records of it as the session opens.
pub(super) struct JobOpening {
    /// The agent it runs as.
    pub(super) agent: JobAgent,
    /// The title it opens with, its saved one, if it has one.
    pub(super) title: Option<String>,
    /// The session it reports to, if it reports to its starter.
    pub(super) reports_to: Option<Addressed>,
    /// The session it is a subagent's of, if it is one's.
    pub(super) subagent_of: Option<SessionId>,
    /// What the daemon opens it with later with no client.
    pub(super) opening: SavedOpening,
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

    /// The job as it opens, saved in `jobs` if it is new, so [`Self::claim`]
    /// waits for no disk.
    pub(super) fn saved(self, jobs: &JobRegistry, opening: &JobOpening) -> Result<Self, RpcError> {
        let Self::Register(record) = self else {
            return Ok(self);
        };
        let record = JobRecord {
            agent: Some(opening.agent.clone()),
            title: opening.title.clone(),
            reports_to: opening.reports_to.clone(),
            subagent_of: opening.subagent_of.clone(),
            opening: Some(opening.opening.clone()),
            ..record
        };
        jobs.save_new(&record).map_err(|error| match error {
            RegisterError::Closed => stopping(),
            RegisterError::Io(error) => RpcError::new(
                ErrorCode::InternalError,
                format!("could not record the session's job: {error}"),
            ),
        })?;
        Ok(Self::Register(record))
    }

    /// Records the job, which [`Self::saved`] saved, in `jobs` as the one of
    /// `session`'s turns, which open as `opening` says, refusing it when the registry no longer agrees, as
    /// when another job began writing the session while it reopened
    /// (#1661).
    pub(super) fn claim(
        self,
        jobs: &JobRegistry,
        session: &SessionId,
        opening: JobOpening,
    ) -> Result<(), RpcError> {
        let JobOpening {
            agent,
            title,
            reports_to,
            subagent_of,
            opening,
        } = opening;
        match (self, jobs.session_job(session)) {
            // Stopping, or restarting for an upgrade.
            (Self::Register(record), SessionJob::New) => jobs.add(record).map_err(|_| stopping()),
            (Self::Reuse(record), SessionJob::Last(last)) if last.id == record.id => {
                // The session reopens with the grant its environment
                // carries, held to the job's limit, so its record says the
                // same.
                jobs.reopened(session);
                jobs.set_grant(&record.id, record.grant);
                jobs.set_agent(&record.id, agent);
                jobs.set_reports_to(&record.id, reports_to.as_ref());
                jobs.set_subagent_of(&record.id, subagent_of);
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
