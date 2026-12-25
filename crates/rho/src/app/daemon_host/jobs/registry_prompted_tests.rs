use std::path::PathBuf;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::{
    app::daemon_host::jobs::{JobStore, StarterNotice, TurnEnd, TurnRecord, WordChange},
    caller_context::CallerContext,
};

/// What happens to the job.
#[derive(Clone, Copy)]
enum Step {
    Starts(PromptedBy),
    /// A person steers or answers the turn under way, or, between turns,
    /// answers a question the session asked without waiting.
    PersonActs,
    /// A person answers a subagent's question between turns, which no turn
    /// takes.
    AnswersSubagent,
    Ends(WorkLeft),
    /// The daemon stops with the turn under way, and another one opens.
    Restarts,
}

// Covers: a person whose turn left work running hears of the turn that
// ends with none left, whoever started it, and of no turn between or after:
// a child's report alone woke those. One who joined a turn, or answered
// between turns, waits as one who prompted: the turn that takes the answer
// is theirs though it leaves work running. A restart keeps the wait, a turn
// it cut short does not end it, and a failed delivery, which leaves its
// result untaken, tells them and leaves them waiting. A person never told,
// or told of every report, is what this fails on.
// Owner: daemon job registry.
#[test]
fn a_person_hears_of_the_turn_that_leaves_none_of_their_work_running() {
    use PromptedBy::{Agent, Person, Rho};
    use Step::{AnswersSubagent, Ends, PersonActs, Restarts, Starts};
    use WorkLeft::{Nothing, Running, Untaken};
    let cases: [(&str, &[Step], &[PromptedBy]); 9] = [
        (
            "nothing left, then a report",
            &[Starts(Person), Ends(Nothing), Starts(Agent), Ends(Nothing)],
            &[Person, Agent],
        ),
        (
            "a report while the work runs, then its result, then another report",
            &[
                Starts(Person),
                Ends(Running),
                Starts(Agent),
                Ends(Running),
                Starts(Rho),
                Ends(Nothing),
                Starts(Agent),
                Ends(Nothing),
            ],
            &[Person, Agent, Person, Agent],
        ),
        (
            "an agent's work",
            &[Starts(Agent), Ends(Running), Starts(Rho), Ends(Nothing)],
            &[Agent, Rho],
        ),
        (
            "a person joins an agent's turn",
            &[
                Starts(Agent),
                PersonActs,
                Ends(Running),
                Starts(Rho),
                Ends(Nothing),
            ],
            &[Person, Person],
        ),
        (
            "a person answers between turns",
            &[
                Starts(Agent),
                Ends(Nothing),
                PersonActs,
                Starts(Agent),
                Ends(Running),
                Starts(Agent),
                Ends(Running),
                Starts(Rho),
                Ends(Nothing),
            ],
            &[Agent, Person, Agent, Person],
        ),
        (
            "a person answers a subagent between turns",
            &[
                Starts(Agent),
                Ends(Running),
                AnswersSubagent,
                Starts(Agent),
                Ends(Running),
                Starts(Rho),
                Ends(Nothing),
            ],
            &[Agent, Agent, Person],
        ),
        (
            "a delivery fails before it takes the result",
            &[
                Starts(Person),
                Ends(Running),
                Starts(Rho),
                Ends(Untaken),
                Starts(Agent),
                Ends(Nothing),
                Starts(Agent),
                Ends(Nothing),
            ],
            &[Person, Person, Person, Agent],
        ),
        (
            "a restart between turns",
            &[
                Starts(Person),
                Ends(Running),
                Starts(Rho),
                Restarts,
                Starts(Rho),
                Ends(Nothing),
            ],
            &[Person, Rho, Person],
        ),
        (
            "a restart after",
            &[Starts(Person), Ends(Nothing), Starts(Agent), Restarts],
            &[Person, Agent],
        ),
    ];
    let end = |registry: &JobRegistry, id: &JobId, end, left| {
        let (starter, word) = (StarterNotice::Nothing, WordChange::Keep);
        registry
            .end_turn(id, end, /*outcome*/ None, starter, word, left)
            .unwrap();
    };
    let behind = |steps: &[Step]| {
        let home = TempDir::new().unwrap();
        let store = JobStore::open(home.path()).unwrap();
        let mut registry = JobRegistry::open(store.clone());
        let job = JobRecord::new_session(
            JobId::generate(),
            PathBuf::from("/work"),
            rho_sdk::SessionId::new(),
        );
        let id = job.id.clone();
        registry.register(job).unwrap();
        let mut ended = Vec::new();
        for step in steps {
            match *step {
                Starts(by) => {
                    let turn = TurnRecord {
                        prompted_by: Some(by),
                        ..TurnRecord::starting(/*key*/ None)
                    };
                    registry.start_turn(&id, turn, CallerContext::ROOT).unwrap();
                }
                AnswersSubagent => registry.person_joined(&id, PersonWaits::Result),
                PersonActs => registry.person_joined(&id, PersonWaits::NextTurn),
                Ends(left) => {
                    end(&registry, &id, TurnEnd::Completed, left);
                    ended.extend(registry.prompted_by(&id));
                }
                Restarts => {
                    end(&registry, &id, TurnEnd::Interrupted, Nothing);
                    registry.store.flush_blocking();
                    registry = JobRegistry::open(store.clone());
                    ended.extend(registry.prompted_by(&id));
                }
            }
        }
        ended
    };

    let seen = cases.map(|(name, steps, _)| (name, behind(steps)));

    assert_eq!(seen, cases.map(|(name, _, by)| (name, by.to_vec())));
}
