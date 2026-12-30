//! Whether a person attends a session an agent runs, from who opens it and
//! what started it.

use rho_other_agents::acp_runtime::person::Attendance;
use rho_sessions::agent::StarterHears;

/// Who opens a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host::sessions) enum Opener {
    /// A person, under no session-control limit.
    Person,
    /// An agent's session control, or a client under its limit.
    SessionControl,
}

impl Opener {
    /// Who opens a session under `grant`.
    pub(in crate::app::daemon_host::sessions) fn of(
        grant: &rho_sessions::caller_context::CallerContext,
    ) -> Self {
        match grant.is_root() {
            true => Self::Person,
            false => Self::SessionControl,
        }
    }
}

/// Whether another session started a session, now or when it was saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host::sessions) enum StartedAs {
    NotStarted,
    Started,
    /// One did, as an agent that reports to it.
    Reporting,
}

impl StartedAs {
    /// Of a session another `started` or not, as an agent whose starter
    /// hears `hears`.
    pub(in crate::app::daemon_host::sessions) fn of(started: bool, hears: StarterHears) -> Self {
        match (started, hears) {
            (false, _) => Self::NotStarted,
            (true, StarterHears::TurnEnds) => Self::Started,
            (true, StarterHears::Reports) => Self::Reporting,
        }
    }
}

/// Whether a person attends a session `opener` opens, which another
/// session started as `started` says: one a person opens that no session
/// started, and one that reports to its starter, which a person's clients
/// list and show as it works, so what it needs approved waits there for
/// them. Its agent asks that person what its policy leaves to one; nobody
/// answers in any other session an agent started or opened.
pub(in crate::app::daemon_host::sessions) fn attendance(
    started: StartedAs,
    opener: Opener,
) -> Attendance {
    match (started, opener) {
        (StartedAs::Reporting, _) | (StartedAs::NotStarted, Opener::Person) => Attendance::Attended,
        (StartedAs::Started, _) | (StartedAs::NotStarted, Opener::SessionControl) => {
            Attendance::Unattended
        }
    }
}
