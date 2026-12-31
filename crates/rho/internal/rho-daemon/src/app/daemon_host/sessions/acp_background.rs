//! How a daemon session that an agent of another runtime runs waits for the
//! background work its served tools start, which
//! [`rho_sessions::app::served_tools::delivery`] delivers into its turns.
//!
//! How the session waits follows from whether the daemon wakes it
//! ([`IdleDelivery`], decided as it opens; see [`idle_delivery`]):
//!
//! - Woken ([`IdleDelivery::WakeTurn`]), its `SessionBackground` waits as a
//!   Rho session whose client takes the daemon's turns does
//!   ([`BackgroundWait::HostTurns`]): the work it waits on keeps it active
//!   (see `settle`), its finished results keep it loaded and a daemon
//!   upgrade waiting, as a wake will deliver them
//!   ([`CountedWork::Results`]) until the wake gives up on them (then only
//!   [`CountedWork::Live`], see `unload`), and it takes the news of the pull
//!   requests it watches and the notices of the turns it started in other
//!   sessions too.
//! - Otherwise it waits as [`BackgroundWait::HoldPrompt`], which no daemon
//!   waker wakes: it settles as its turn ends, whatever runs, and its live
//!   work keeps it loaded, but no result does ([`CountedWork::Live`]).

use rho_sessions::{
    app::{
        background_delivery::BackgroundSources,
        served_tools::{delivery::sources, ServedTools},
        session_runtime::BackgroundWait,
    },
    tools::{sdk_registry::IdleDelivery, workflow_tracker::WorkflowRunTracker},
};

use super::background::{SessionBackground, Sources};

/// Whether the daemon wakes the idle session a client opens so that a Rho
/// session opened alike would wait as `rho_wait` ([`BackgroundWait::of`]),
/// for its results: only where the daemon starts a Rho session's turns for
/// them. A host that runs a session's children as its own threads wakes a
/// Rho session through itself (`t3_wake`), which no session an agent of
/// another runtime runs has.
pub(super) fn idle_delivery(rho_wait: BackgroundWait) -> IdleDelivery {
    match rho_wait {
        BackgroundWait::HostTurns => IdleDelivery::WakeTurn,
        // T3 Code's own wake is no daemon wake.
        BackgroundWait::HostWakes | BackgroundWait::HoldPrompt => IdleDelivery::NextPrompt,
    }
}

/// How the background work of a session woken as `idle` says waits: for a
/// turn the daemon starts (see `awaited`), or for the next prompt, which no
/// daemon waker wakes. Rho's boundaries never run the session's turns, so
/// neither holds a prompt open. Not the Rho session's wait it came from: a
/// T3 Code client's `HostWakes` names a waker no such session has.
fn wait(idle: IdleDelivery) -> BackgroundWait {
    match idle {
        IdleDelivery::WakeTurn => BackgroundWait::HostTurns,
        IdleDelivery::NextPrompt | IdleDelivery::HoldRun => BackgroundWait::HoldPrompt,
    }
}

/// The background work of session `session_id`, from the tools it is
/// `served`: none without them.
pub(super) fn background(session_id: String, served: Option<&ServedTools>) -> SessionBackground {
    match served {
        Some(served) => of_sources(session_id, served.idle(), sources(served)),
        None => SessionBackground::of_sources(
            session_id,
            wait(IdleDelivery::NextPrompt),
            Sources::default(),
            WorkflowRunTracker::new(),
        ),
    }
}

/// The background work of session `session_id`, woken as `idle` says, from
/// `sources`.
fn of_sources(
    session_id: String,
    idle: IdleDelivery,
    sources: BackgroundSources<'_>,
) -> SessionBackground {
    SessionBackground::of_sources(
        session_id,
        wait(idle),
        Sources {
            processes: sources.processes.cloned(),
            lost_work: sources.lost_work.cloned(),
            subagents: sources.subagents.cloned(),
            surfaces: sources.surfaces.cloned(),
            pull_requests: sources.pull_requests.cloned(),
            triggers: sources.triggers.cloned(),
            peers: sources.peer_sessions.cloned(),
            answers: sources.answers.cloned(),
        },
        sources.workflows.clone(),
    )
}

#[cfg(test)]
#[path = "acp_background_tests.rs"]
mod tests;
