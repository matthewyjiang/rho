use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use pretty_assertions::assert_eq;
use serde_json::json;
use tempfile::TempDir;

use super::{HeldBy, QuestionState, SavedQuestion};
use crate::{
    app::{
        daemon_host::jobs::{
            JobId, JobRecord, JobRegistry, JobStore, StarterNotice, TurnEnd, TurnRecord,
            WordChange, WorkLeft,
        },
        peer_sessions::Stop,
        session_address::Addressed,
    },
    caller_context::CallerContext,
};
use rho_other_agents::question_id::QuestionId;

fn question_id(name: &str) -> QuestionId {
    serde_json::from_value(json!(name)).unwrap()
}

fn asked(name: &str) -> SavedQuestion {
    SavedQuestion {
        id: question_id(name),
        arguments: json!({"questions": [{"id": "color", "question": name}]}),
        ask: name.into(),
        state: QuestionState::Open { held_by: None },
    }
}

/// A registry over a store in `home`, as each daemon opens it.
fn open(home: &TempDir) -> JobRegistry {
    JobRegistry::open(JobStore::open(home.path()).unwrap())
}

fn session_job() -> JobRecord {
    JobRecord::new_session(
        JobId::generate(),
        PathBuf::from("/work"),
        rho_sdk::SessionId::new(),
    )
}

/// Who a question is given to.
#[derive(Clone, Copy, Debug)]
enum Holder {
    /// Its asker's starter, told as it is asked.
    Starter,
    /// The lead, the starter having passed it up.
    Lead,
    Person,
}

// Covers: the questions a reporting session asked without waiting outlive
// the daemon, each with who holds it as last given and the answer no turn
// took yet, until a turn takes that answer. A miss loses a question or its
// holder across a restart, so the lead's held question goes to the person,
// or delivers an answer twice.
// Owner: daemon job registry, a session's own questions.
#[test]
fn a_sessions_questions_outlive_the_daemon_until_a_turn_takes_their_answers() {
    #[derive(Clone, Debug)]
    enum Step {
        Ask(&'static str),
        Give(&'static str, Holder),
        Answer(&'static str),
        Close(&'static str),
    }
    use Step::{Answer, Ask, Close, Give};
    let starter = Addressed::Here(rho_sdk::SessionId::new());
    let lead = Addressed::Here(rho_sdk::SessionId::new());
    let held_by = |holder| match holder {
        Holder::Starter => Some(HeldBy {
            session: starter.clone(),
            passed_by: None,
        }),
        Holder::Lead => Some(HeldBy {
            session: lead.clone(),
            passed_by: Some(starter.clone()),
        }),
        Holder::Person => None,
    };
    let saved = |name, holder, answer: Option<&str>| SavedQuestion {
        state: match answer {
            Some(answer) => QuestionState::Answered {
                answer: answer.to_owned(),
            },
            None => QuestionState::Open {
                held_by: held_by(holder),
            },
        },
        ..asked(name)
    };
    let cases = vec![
        (vec![Ask("a")], vec![saved("a", Holder::Person, None)]),
        (
            vec![Ask("a"), Give("a", Holder::Starter)],
            vec![saved("a", Holder::Starter, None)],
        ),
        (
            vec![
                Ask("a"),
                Give("a", Holder::Starter),
                Give("a", Holder::Lead),
            ],
            vec![saved("a", Holder::Lead, None)],
        ),
        (
            vec![Ask("a"), Give("a", Holder::Lead), Give("a", Holder::Person)],
            vec![saved("a", Holder::Person, None)],
        ),
        (
            vec![Ask("a"), Give("a", Holder::Starter), Answer("a")],
            vec![saved("a", Holder::Starter, Some("Blue"))],
        ),
        (vec![Ask("a"), Answer("a"), Close("a")], vec![]),
        (
            vec![Ask("a"), Ask("b"), Answer("a"), Close("a")],
            vec![saved("b", Holder::Person, None)],
        ),
    ];
    for (steps, expected) in cases {
        let name = format!("{steps:?}");
        let home = TempDir::new().unwrap();
        let job = session_job();
        let id = job.id.clone();
        let registry = open(&home);
        registry.register(job).unwrap();
        for step in steps {
            match step {
                Ask(question) => registry.ask_question(&id, asked(question)),
                Give(question, holder) => {
                    registry.hold_question(&id, &question_id(question), held_by(holder));
                }
                Answer(question) => {
                    registry.answer_saved_question(&id, &question_id(question), "Blue".into());
                }
                Close(question) => registry.close_question(&id, &question_id(question)),
            }
        }
        drop(registry);

        assert_eq!(open(&home).questions_of(&id), expected, "{name}");
    }
}

// Covers: a starter that loads to find a reporting session stopped hears
// what question it stopped waiting on, while one is open, and an answered
// question no turn took is not one it waits on. A miss tells the lead a
// worker merely stopped, so nobody knows to re-prompt it for its question,
// or names a question already answered.
// Owner: daemon job registry, the stop a starter is told of.
#[test]
fn a_stop_names_the_open_question_it_waits_on() {
    let cases = [
        (vec![], None),
        (vec![("a", false)], Some("a")),
        (vec![("a", true)], None),
        (vec![("a", true), ("b", false)], Some("b")),
    ];
    for (questions, expected) in cases {
        let name = format!("{questions:?}");
        let home = TempDir::new().unwrap();
        let starter = Addressed::Here(rho_sdk::SessionId::new());
        let job = session_job();
        let id = job.id.clone();
        let registry = open(&home);
        registry.register(job).unwrap();
        registry.owe_word(&id, &starter);
        registry
            .start_turn(&id, TurnRecord::starting(/*key*/ None), CallerContext::ROOT)
            .unwrap();
        let ended = WordChange::Answered {
            answer: "asked".into(),
        };
        registry
            .end_turn(
                &id,
                TurnEnd::Completed,
                None,
                StarterNotice::Nothing,
                ended,
                WorkLeft::Nothing,
            )
            .unwrap();
        for (question, answered) in questions {
            registry.ask_question(&id, asked(question));
            if answered {
                registry.answer_saved_question(&id, &question_id(question), "Blue".into());
            }
        }

        let stopped = registry.stop_word(&id, &starter).expect("a stop");

        let expected = match expected {
            Some(ask) => Stop::Asking { ask: ask.into() },
            None => Stop::Unreported {
                answer: "asked".into(),
            },
        };
        assert_eq!(stopped.stop, expected, "{name}");
    }
}

// Covers: a question, and then its answer, is on disk before anyone is told.
// One asked and lost would leave the session waiting for good, and one
// answered and lost would be asked again.
// Owner: daemon job registry.
#[test]
fn a_question_and_its_answer_are_saved_before_they_are_told() {
    let home = TempDir::new().unwrap();
    let job = session_job();
    let id = job.id.clone();
    let registry = open(&home);
    registry.register(job).unwrap();
    let waits = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&waits);
    registry.on_wait(move |job| seen.lock().unwrap().push(job.clone()));

    registry.ask_question(&id, asked("color"));
    let once_asked = waits.lock().unwrap().len();
    registry.answer_saved_question(&id, &question_id("color"), "Blue".into());

    assert_eq!(
        (once_asked, waits.lock().unwrap().as_slice()),
        (1, [id.clone(), id].as_slice())
    );
}
