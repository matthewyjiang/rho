use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use crate::{
    app::{
        daemon_host::{
            jobs::{Grace, JobId, JobRecord, JobRegistry, JobStore, Pushes, StoreGate},
            sessions::{
                test_push::{recording, OneDevice},
                Sessions,
            },
        },
        pull_requests::ScriptedForge,
        push::Sent,
    },
    tools::ui::{Found, WaitingItem, WaitingItemId},
};

/// The category of a push's `body`, and what the device opens in it.
fn open(body: &str) -> (String, rho_protocol::SurfacePushContent) {
    let mut body: serde_json::Value = serde_json::from_str(body).unwrap();
    let sealed = serde_json::from_value(body["rho"].take()).unwrap();
    // The private half of `OneDevice`'s key.
    let key = "gFeZHu-PHxrxj0qUkdFqHOMz9pXU24442nWXXER44Ps";
    let opened = rho_protocol::open_surface_push(key, &sealed).unwrap();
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
            rho_protocol::SurfacePushContent::new(
                rho_protocol::SessionId::new(session.as_str()),
                "",
                "Which store?",
            )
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
    let asked: Vec<String> = bodies.iter().map(|body| open(body).1.question).collect();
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

// Covers: a daemon that dies once it sent a push must not send it again from
// the next one, so the push waits until its job says it went
// Owner: daemon sessions -> push
#[tokio::test(start_paused = true)]
async fn a_push_goes_once_its_record_is_on_disk() {
    let home = TempDir::new().unwrap();
    let (gate, store) = StoreGate::before(JobStore::open(home.path()).unwrap());
    let jobs = Arc::new(JobRegistry::open(store));
    let job = JobId::generate();
    let session = rho_sdk::SessionId::new();
    let record = JobRecord::new_session(job.clone(), home.path().to_owned(), session);
    jobs.register(record).unwrap();
    let item = WaitingItem {
        id: WaitingItemId::for_tests("store"),
        title: None,
    };
    let _ = jobs.set_waiting(&job, &[item], Found::New, Pushes::On);
    jobs.flush().await;
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let sent = recording();
    sessions.push().set(Some(Arc::clone(&sent) as _));

    let hanging = gate.hang(None);
    let context = Arc::new(OneDevice) as _;
    let pushing = sessions.push_waiting(&job, Duration::ZERO, &context);
    tokio::pin!(pushing);
    // The paused clock moves on only once nothing runs, the read of the
    // devices included, so a push that didn't wait would end first.
    let waited = tokio::time::timeout(Duration::from_secs(1), &mut pushing).await;
    let while_stuck = (waited.is_err(), sent.sent.lock().unwrap().len());
    drop(hanging);
    let _ = pushing.await;

    let after = sent.sent.lock().unwrap().len();
    assert_eq!((while_stuck, after), ((true, 0), 1));
}
