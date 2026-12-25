use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use crate::{
    app::{
        daemon_host::{
            jobs::{Grace, JobId, JobRecord, JobRegistry, JobStore, Pushes},
            sessions::{
                test_push::{recording, OneDevice},
                Sessions,
            },
        },
        pull_requests::ScriptedForge,
    },
    tools::ui::{Found, WaitingItem, WaitingItemId},
};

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
        sessions
            .push_waiting(job.clone(), Duration::ZERO, Arc::new(OneDevice))
            .await;
    }

    let bodies = sent.sent.lock().unwrap().clone();
    let [body] = bodies.as_slice() else {
        panic!("one push, not {bodies:?}");
    };
    let mut body: serde_json::Value = serde_json::from_str(body).unwrap();
    let sealed = serde_json::from_value(body["rho"].take()).unwrap();
    let opened = rho_protocol::open_surface_push(
        // The private half of `OneDevice`'s key.
        "gFeZHu-PHxrxj0qUkdFqHOMz9pXU24442nWXXER44Ps",
        &sealed,
    );
    assert_eq!(
        (began, body["aps"]["category"].as_str(), opened),
        (
            Grace::Began,
            Some("rho.surface"),
            Ok(rho_protocol::SurfacePushContent::new(
                rho_protocol::SessionId::new(session.as_str()),
                "",
                "Which store?",
            ))
        )
    );
}
