//! Who started a session or a job: one name for every starter, of this
//! machine or a linked one.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{DaemonId, JobId, SessionAddress, SessionId};

/// What started a job ([`super::JobSummary::started_by`]) or a listed
/// session ([`super::SessionSummary::started_by`]). A person's own has none.
/// Protocol minors may add kinds.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Starter {
    /// A job of the same daemon, as the job list names it.
    Job { job: JobId },
    /// A session, through session control.
    Session {
        /// The linked machine that hosts it; absent for one of the same
        /// daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine: Option<DaemonId>,
        session: SessionId,
    },
    /// An agent outside any session, such as an MCP client of
    /// `rho mcp serve`.
    OutsideAgent {
        /// The linked machine it called through; absent for the same
        /// daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine: Option<DaemonId>,
        /// The name of the MCP server token it called with, for people to
        /// read: a label, never a credential. Absent when it names none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        via: Option<String>,
    },
    /// A kind a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl Starter {
    /// The job, for one the job list names.
    pub fn job(&self) -> Option<&JobId> {
        match self {
            Self::Job { job } => Some(job),
            Self::Session { .. } | Self::OutsideAgent { .. } | Self::Unknown => None,
        }
    }

    /// The session, for one of the same daemon.
    pub fn session(&self) -> Option<&SessionId> {
        match self {
            Self::Session {
                machine: None,
                session,
            } => Some(session),
            Self::Session { .. } | Self::Job { .. } | Self::OutsideAgent { .. } | Self::Unknown => {
                None
            }
        }
    }

    /// The session's address, for one of a linked machine.
    pub fn linked_session(&self) -> Option<SessionAddress> {
        match self {
            Self::Session {
                machine: Some(machine),
                session,
            } => Some(SessionAddress::new(machine.clone(), session.clone())),
            Self::Session { .. } | Self::Job { .. } | Self::OutsideAgent { .. } | Self::Unknown => {
                None
            }
        }
    }

    /// The linked machine it is of, if it is of one.
    pub fn machine(&self) -> Option<&DaemonId> {
        match self {
            Self::Session { machine, .. } | Self::OutsideAgent { machine, .. } => machine.as_ref(),
            Self::Job { .. } | Self::Unknown => None,
        }
    }
}

impl From<JobId> for Starter {
    fn from(job: JobId) -> Self {
        Self::Job { job }
    }
}

impl From<SessionAddress> for Starter {
    fn from(SessionAddress { machine, session }: SessionAddress) -> Self {
        Self::Session {
            machine: Some(machine),
            session,
        }
    }
}

impl From<super::MachineStarter> for Starter {
    fn from(super::MachineStarter { machine, via }: super::MachineStarter) -> Self {
        Self::OutsideAgent {
            machine: Some(machine),
            via,
        }
    }
}
