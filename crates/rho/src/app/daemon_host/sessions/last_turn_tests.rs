use pretty_assertions::assert_eq;
use rho_protocol::{TurnError, TurnErrorKind, TurnOutcome};
use rho_sdk::SessionId;

use super::of_job;
use crate::app::daemon_host::jobs::{JobId, JobRecord, JobState, TurnEnd, TurnRecord};
use rho_sessions::session::settled_turn::{SettledTurn, TurnEnd as SavedEnd};

// Covers: a turn that failed before the agent's journal had anything of it
// does not close the turn before it with its reason.
// Owner: daemon session replay (another runtime's sessions)
#[test]
fn a_turn_the_journal_lacks_tells_no_end() {
    let error = TurnError {
        kind: TurnErrorKind::Other,
        message: "could not start the agent".into(),
    };
    let ended = |began| {
        let mut job = JobRecord::new_session(JobId::generate(), "/work".into(), SessionId::new());
        let mut turn = TurnRecord::starting(/*key*/ None);
        turn.began = began;
        job.turn = Some(turn);
        job.state = JobState::Ended(TurnEnd::Failed(error.message.clone()));
        job.outcome = Some(TurnOutcome::Failed {
            error: error.clone(),
        });
        of_job(&job)
    };
    assert_eq!(
        [ended(false), ended(true)],
        [
            None,
            Some(SettledTurn {
                failure: Some(error.clone()),
                ..SavedEnd::Failed.into()
            })
        ]
    );
}
