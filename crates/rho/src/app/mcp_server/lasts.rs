//! Whether a failed call may pass if asked again, and whether a failed
//! check denies for good: the one place a session-control failure's kind
//! decides either, for this server's calls, a hub's remotes and the
//! watches alike.

use rho_protocol::ControlFailureKind;

use crate::app::session_control::ControlError;

/// Whether asking again could change an error: a hub's remote marks a
/// lasting one ([`super::remotes::LASTING`]), and so does this server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lasts {
    /// It refused the call, or knows no such session.
    ForGood,
    /// Anything else, as its daemon down.
    ForNow,
}

/// Whether calling again could change a failure of `kind`: not when the
/// call was refused, named a machine it may never reach, or named a session
/// its daemon does not know.
pub(crate) fn lasts_of(kind: ControlFailureKind) -> Lasts {
    match kind {
        ControlFailureKind::Refused
        | ControlFailureKind::UnknownSession
        | ControlFailureKind::MachineRefused => Lasts::ForGood,
        // A link comes back up, a turn ends, a person prompts, a daemon
        // restarts; and a kind a newer daemon names may pass too.
        ControlFailureKind::Invalid
        | ControlFailureKind::NotSteerable
        | ControlFailureKind::PeerConversationLimit
        | ControlFailureKind::MachineUnavailable
        | ControlFailureKind::Busy
        | ControlFailureKind::Daemon
        | ControlFailureKind::Unknown => Lasts::ForNow,
        // A kind of a later rho-protocol, which this build never reads.
        _ => Lasts::ForNow,
    }
}

/// Whether the core's `error` could change by calling again.
pub(crate) fn control_lasts(error: &ControlError) -> Lasts {
    lasts_of(error.kind())
}

/// Whether a check that failed with `kind` denies a watch's session for
/// good: the call was refused, or named a session its daemon does not know.
pub(crate) fn denies(kind: ControlFailureKind) -> bool {
    matches!(
        kind,
        ControlFailureKind::Refused | ControlFailureKind::UnknownSession
    )
}
