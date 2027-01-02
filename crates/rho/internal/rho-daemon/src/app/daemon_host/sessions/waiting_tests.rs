use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use crate::app::{
    daemon_host::{
        jobs::{Grace, JobId, JobRecord, JobRegistry, JobStore, Pushes},
        sessions::{
            test_push::{recording, OneDevice},
            Sessions,
        },
    },
    push::Sent,
};
use rho_pull_requests::ScriptedForge;
use rho_sessions::tools::ui::{Found, WaitingItem, WaitingItemId};

/// The category of a push's `body`, and what the device opens in it.
fn open(body: &str) -> (String, rho_protocol::PushContent) {
    let mut body: serde_json::Value = serde_json::from_str(body).unwrap();
    let sealed = serde_json::from_value(body["rho"].take()).unwrap();
    // The private half of `OneDevice`'s key.
    let key = "gFeZHu-PHxrxj0qUkdFqHOMz9pXU24442nWXXER44Ps";
    let opened = rho_protocol::open_push(key, &sealed).unwrap();
    let category = body["aps"]["category"].as_str().unwrap();
    (category.to_owned(), opened)
}

// Covers: a push due as a daemon stopped must go from the next one, though
// no client opened the session there, once, and as one no lock screen can
// answer
// Owner: daemon sessions -> push
#[tokio::test]
async fn what_waits_is_pushed_once_without_its_session_loaded() {
    let home = TempDir::new().unwrap();
    let registry = || Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let (job, session) = (JobId::generate(), rho_sdk::SessionId::new());
    let earlier = registry();
    let record = JobRecord::new_session(job.clone(), home.path().to_owned(), session.clone());
    earlier.register(record).unwrap();
    let store = WaitingItem {
        id: WaitingItemId::for_tests("store"),
        title: Some("Which *store*?".to_owned()),
    };
    let began = earlier.set_waiting(&job, &[store], Found::New, Pushes::On);
    drop(earlier);

    let sessions = Sessions::new(registry(), home.path(), ScriptedForge::new());
    let sent = recording();
    sessions.push().set(Some(Arc::clone(&sent) as _));
    for _ in 0..2 {
        let _ = sessions
            .push_waiting(&job, Duration::ZERO, &(Arc::new(OneDevice) as _))
            .await;
    }

    let bodies = sent.sent.lock().unwrap().clone();
    let [body] = bodies.as_slice() else {
        panic!("one push, not {bodies:?}");
    };
    let (category, opened) = open(body);
    assert_eq!(
        (began, category.as_str(), opened),
        (
            Grace::Began,
            "rho.surface",
            rho_protocol::PushContent::Surfaces(rho_protocol::SurfacePush::new(
                rho_protocol::SessionId::new(session.as_str()),
                "",
                "Which store?",
            ))
        )
    );
}

// Covers: a push no device got must not silence the session until the person
// comes back: the next new question is pushed, and the lost one not again
// Owner: daemon sessions -> push
#[tokio::test]
async fn a_push_that_reached_no_device_lets_the_next_question_try() {
    let home = TempDir::new().unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let (job, session) = (JobId::generate(), rho_sdk::SessionId::new());
    let record = JobRecord::new_session(job.clone(), home.path().to_owned(), session);
    jobs.register(record).unwrap();
    let sessions = Sessions::new(Arc::clone(&jobs), home.path(), ScriptedForge::new());
    let sent = recording();
    sessions.push().set(Some(Arc::clone(&sent) as _));
    *sent.next.lock().unwrap() = Some(Sent::Failed("no network".to_owned()));

    let mut shown = Vec::new();
    for question in ["lost", "arrives", "held back"] {
        shown.push(WaitingItem {
            id: WaitingItemId::for_tests(question),
            title: Some(question.to_owned()),
        });
        let _ = jobs.set_waiting(&job, &shown, Found::New, Pushes::On);
        let _ = sessions
            .push_waiting(&job, Duration::ZERO, &(Arc::new(OneDevice) as _))
            .await;
    }

    let bodies = sent.sent.lock().unwrap().clone();
    let question = |body: &String| match open(body).1 {
        rho_protocol::PushContent::Surfaces(push) => push.question,
        other => panic!("a surface's push, not {other:?}"),
    };
    let asked: Vec<String> = bodies.iter().map(question).collect();
    assert_eq!(asked, ["lost", "arrives"]);
}

// Covers: a push due for a session whose files are gone by then, as after
// `rho sessions rm`, does not go: nobody could open what it leads to
// Owner: daemon sessions -> push
#[tokio::test]
async fn nothing_is_pushed_for_a_session_that_is_not_there() {
    let home = TempDir::new().unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let (job, session) = (JobId::generate(), rho_sdk::SessionId::new());
    let record = JobRecord::new_session(job.clone(), home.path().to_owned(), session.clone());
    jobs.register(record).unwrap();
    let store = WaitingItem {
        id: WaitingItemId::for_tests("store"),
        title: Some("Which store?".to_owned()),
    };
    let began = jobs.set_waiting(&job, &[store], Found::New, Pushes::On);
    let sessions = Sessions::new(Arc::clone(&jobs), home.path(), ScriptedForge::new());
    let sent = recording();
    sessions.push().set(Some(Arc::clone(&sent) as _));

    jobs.files_away(&session);
    let _ = sessions
        .push_waiting(&job, Duration::ZERO, &(Arc::new(OneDevice) as _))
        .await;

    let sent = sent.sent.lock().unwrap().clone();
    assert_eq!((began, sent), (Grace::Began, vec![]));
}
