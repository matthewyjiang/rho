use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{self as wire};
use tempfile::TempDir;

use super::Held;
use crate::app::daemon_host::{
    jobs::{JobRegistry, JobStore},
    sessions::{
        test_sessions::{load, Load},
        Entered, LoadedSession, OpenWith, Sessions,
    },
};
use rho_pull_requests::ScriptedForge;

fn new_sessions(home: &TempDir) -> Arc<Sessions> {
    Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    )
}

/// Starts a turn on `session` as the daemon does, for a result: `Ok` with
/// whether it started, or the refusal's code.
fn daemon_turn(sessions: &Sessions, session: &LoadedSession) -> Result<bool, i64> {
    let with = OpenWith::of_open(session, sessions.jobs.grant_of(&session.job).unwrap());
    sessions
        .start_turn(
            session,
            &mut session.turn(),
            &with,
            /*key*/ None,
            /*limit*/ None,
            Some(rho_protocol::PromptedBy::Rho),
        )
        .map(|entered| matches!(entered, Entered::Started(_)))
        .map_err(|error| error.code)
}

// Covers: from the request of a switch to another runtime on, no turn
// starts, the daemon's included, so none is left behind when the switch
// unloads the session, and a lead whose workers keep telling it things still
// gets to switch; one that lets go of the session, refused or failed, lets
// turns start again.
// Owner: daemon session hold.
#[tokio::test]
async fn a_switch_starts_no_turn_until_it_lets_go() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = new_sessions(&home);
    let session = load(&sessions, &root, Load::Saved).await;
    let switch = Held::switch(&session, &mut session.turn()).unwrap();

    let under_way = daemon_turn(&sessions, &session);
    drop(switch);
    let after = daemon_turn(&sessions, &session);

    assert_eq!(
        (under_way, after),
        (Err(wire::ErrorCode::SessionBusy.code()), Ok(true))
    );
}

// Covers: a switch that lets go of the session, which stays on Rho's loop,
// has its results looked for again, since it refused the turns that deliver
// them meanwhile; another change refused none.
// A miss leaves a result that came during a failed handoff undelivered
// until the next prompt.
// Owner: daemon session hold.
#[tokio::test]
async fn a_switch_that_lets_go_has_results_looked_for_again() {
    for (name, switches, looks) in [("a change", false, 0), ("a switch", true, 1)] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = new_sessions(&home);
        let session = load(&sessions, &root, Load::Waking).await;
        let wake = session.idle_wake.as_ref().unwrap();
        let before = wake.looks();
        let hold = if switches { Held::switch } else { Held::change };
        let held = hold(&session, &mut session.turn()).unwrap();

        drop(held);

        assert_eq!(wake.looks() - before, looks, "{name}");
    }
}
