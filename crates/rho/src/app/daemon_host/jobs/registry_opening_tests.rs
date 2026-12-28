use std::path::PathBuf;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::{
    app::{
        daemon_host::jobs::{JobRecord, JobStore, StarterNotice, WordChange},
        mesh::addressed::Addressed,
    },
    caller_context::CallerContext,
};

/// What the session's job says as the daemon fails to open the session.
#[derive(Clone, Copy, Debug)]
enum Before {
    /// Its last turn completed, which nobody waits to hear.
    Completed,
    /// A turn is under way.
    Running,
    /// Its last turn's end is yet to be told to the session that started it.
    Untold,
    /// The daemon failed to open it before, for the same reason.
    FailedSame,
    /// It failed for another reason.
    FailedOther,
}

// Covers: a session that could not be opened shows it as a failed turn, and
// again only for another reason; never over a turn under way, nor over an
// end its starter has yet to take, which this would lose; and the
// session's next turn clears it. It is on disk before the starter can be
// told. A miss hides why a session never woke, drops a worker's report, or
// has a restarted daemon tell it twice.
// Owner: daemon job registry.
#[test]
fn a_session_that_could_not_be_opened_shows_a_failed_turn() {
    let failed = |error: &str| JobState::Ended(TurnEnd::Failed(error.into()));
    let completed = JobState::Ended(TurnEnd::Completed);
    let cases = [
        (Before::Completed, true, failed("gone")),
        (Before::Running, false, JobState::Running),
        (Before::Untold, false, completed.clone()),
        (Before::FailedSame, false, failed("gone")),
        (Before::FailedOther, true, failed("gone")),
    ];
    for (before, recorded, state) in cases {
        let home = TempDir::new().unwrap();
        let store = JobStore::open(home.path()).unwrap();
        let jobs = JobRegistry::open(store.clone());
        let job =
            JobRecord::new_session(JobId::generate(), PathBuf::from("/work"), SessionId::new());
        let id = job.id.clone();
        jobs.register(job).unwrap();
        let starter = Addressed::Here(SessionId::new());
        let start = |jobs: &JobRegistry| {
            let turn = TurnRecord::starting(/*key*/ None);
            let id_of_turn = turn.id.clone();
            jobs.start_turn(&id, turn, CallerContext::ROOT).unwrap();
            id_of_turn
        };
        let end = |jobs: &JobRegistry, notice| {
            jobs.end_turn(
                &id,
                TurnEnd::Completed,
                None,
                notice,
                WordChange::Keep,
                WorkLeft::Nothing,
            )
            .unwrap();
        };
        match before {
            Before::Completed => {
                start(&jobs);
                end(&jobs, StarterNotice::Nothing);
            }
            Before::Running => {
                start(&jobs);
            }
            Before::Untold => {
                let turn = start(&jobs);
                jobs.owe_starter(&id, &turn, &starter);
                end(&jobs, StarterNotice::Owed);
            }
            Before::FailedSame => assert!(jobs.not_opened(&id, "gone")),
            Before::FailedOther => assert!(jobs.not_opened(&id, "locked")),
        }

        let (told, waited) = std::sync::mpsc::channel();
        jobs.on_wait(move |id| told.send(id.clone()).unwrap_or_default());

        let shown = jobs.not_opened(&id, "gone");
        let waits: Vec<_> = waited.try_iter().collect();
        assert_eq!(
            waits.contains(&id),
            recorded,
            "{before:?}: waits for the disk"
        );
        // What the next daemon reads.
        let kept = if matches!(before, Before::Running) {
            jobs.get(&id).unwrap().state
        } else {
            JobRegistry::open(store).get(&id).unwrap().state
        };
        assert_eq!((shown, kept), (recorded, state), "{before:?}");

        if recorded {
            start(&jobs);
            end(&jobs, StarterNotice::Nothing);
            assert_eq!(jobs.get(&id).unwrap().state, completed, "{before:?}");
        }
    }
}
