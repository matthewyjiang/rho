use std::sync::Arc;

use pretty_assertions::assert_eq;
use serde_json::json;
use tempfile::TempDir;

use super::super::{
    job_record::SessionJobRecord,
    reopen::FirstTurn,
    test_sessions::{opened_unadded, Load},
    Sessions,
};
use crate::app::daemon_host::jobs::{
    JobRegistry, JobStore, QuestionState, SavedQuestion, StarterNotice, TurnEnd, TurnRecord, Word,
    WordChange, WorkLeft,
};
use rho_pull_requests::ScriptedForge;
use rho_sessions::{
    app::{session_address::Addressed, session_runtime::HangUntilCancel},
    caller_context::CallerContext,
};

/// What a reporting session's job keeps of a question it asked.
#[derive(Debug)]
enum Kept {
    Nothing,
    Open,
    Answered,
}

// Covers: a reporting session that loads, after a restart, with no starter
// to prompt it and a question its job keeps, open or answered with no turn
// having taken the answer, waits on that question rather than settling, so
// its last turn's answer stays unreported, not stopped; one that kept no
// question settles and stops. A miss tells the starter its worker stopped
// while the worker still waits on an answer.
// Owner: daemon session add (saved questions before the first settle).
#[tokio::test]
async fn a_saved_question_keeps_a_reloaded_session_from_stopping() {
    let unreported = || Word::Unreported {
        answer: "asked".into(),
    };
    let stopped = Word::Stopped {
        answer: Some("asked".into()),
    };
    for (kept, expected) in [
        (Kept::Nothing, stopped),
        (Kept::Open, unreported()),
        (Kept::Answered, unreported()),
    ] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            ScriptedForge::new(),
        );
        let (record, opened) = opened_unadded(
            &sessions,
            &root,
            Load::Reporting,
            Arc::new(HangUntilCancel),
            /*parent*/ None,
        )
        .await;
        let job = record.id.clone();
        // Its last turn answered without a report, as before a restart.
        sessions.jobs.register(record).unwrap();
        sessions
            .jobs
            .owe_word(&job, &Addressed::Here(rho_sdk::SessionId::new()));
        sessions
            .jobs
            .start_turn(
                &job,
                TurnRecord::starting(/*key*/ None),
                CallerContext::ROOT,
            )
            .unwrap();
        let answered = WordChange::Answered {
            answer: "asked".into(),
        };
        sessions
            .jobs
            .end_turn(
                &job,
                TurnEnd::Completed,
                None,
                StarterNotice::Nothing,
                answered,
                WorkLeft::Nothing,
            )
            .unwrap();
        let state = match kept {
            Kept::Nothing => None,
            Kept::Open => Some(QuestionState::Open { held_by: None }),
            Kept::Answered => Some(QuestionState::Answered {
                answer: "Blue".into(),
            }),
        };
        if let Some(state) = state {
            let question = SavedQuestion {
                id: serde_json::from_value(json!("color")).unwrap(),
                arguments: json!({"questions": [{
                    "id": "color",
                    "question": "Which color?",
                    "choices": ["Red", "Blue"],
                }]}),
                ask: "Which color?".into(),
                state,
            };
            sessions.jobs.ask_question(&job, question);
        }

        let reused = SessionJobRecord::Reuse(sessions.jobs.get(&job).unwrap());
        let _session = sessions
            .add(reused, opened, FirstTurn::Daemon)
            .await
            .unwrap();
        let word = sessions.jobs.get(&job).unwrap().word.map(|owed| owed.word);

        assert_eq!(word, Some(expected), "{kept:?}");
    }
}

// Covers: a session asking without waiting must receive a storage failure
// in its answer inbox, not stay awake waiting on an invisible question.
// Owner: daemon self questions.
#[tokio::test]
async fn an_unsaved_question_wakes_its_asker_without_a_user_decision() {
    use super::super::test_sessions::{load, until};
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Asking).await;
    sessions.jobs.wait_saved(&session.job);
    let jobs = home.path().join("jobs");
    std::fs::rename(&jobs, home.path().join("saved")).unwrap();
    std::fs::write(jobs, []).unwrap();
    sessions.watch_self_questions(&session, super::Reopening::default());
    let inbox = session.own_questions.as_ref().unwrap().questions.answers();
    until(|| inbox.has_answers(), "the asker's answer").await;
    assert!(!inbox.expecting());
    let saved = sessions.jobs.questions_of(&session.job);
    let [SavedQuestion {
        state: QuestionState::Answered { answer },
        ..
    }] = &saved[..]
    else {
        panic!("{saved:?}")
    };
    assert!(
        answer.contains("could not save") && answer.contains("No decision"),
        "{answer}"
    );
}
