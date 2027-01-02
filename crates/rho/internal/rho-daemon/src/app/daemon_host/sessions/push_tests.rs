use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, InputRequestId, PushEnvironment};
use rho_providers::credentials::{CredentialStore, FileCredentialStore};
use tempfile::TempDir;

use crate::app::{
    daemon_host::{
        jobs::{JobRegistry, JobStore},
        sessions::{
            test_push::{recording, OneDevice, Recording},
            test_sessions::{load, Load},
            LoadedSession, Sessions,
        },
    },
    daemon_http::devices,
    push::{Push, Sent},
};
use rho_pull_requests::ScriptedForge;

/// The device names the daemon's pushes would go to now.
fn pushed_to(sessions: &Sessions) -> Vec<String> {
    let mut devices: Vec<String> = sessions
        .push_context()
        .targets()
        .unwrap()
        .into_iter()
        .map(|target| target.device)
        .collect();
    devices.sort();
    devices
}

// Covers: the daemon's pushes go to the devices registered in the store
// the running bridge reads its tokens from, where `rho/device/push/register`
// put them, never the daemon's own store, which an auto-started daemon may
// not share with the bridge (#1779): none while no bridge has recorded its
// store, and the bridge's once one has.
// Owner: daemon push wiring.
#[test]
fn pushes_go_to_the_devices_registered_in_the_bridges_store() {
    let home = TempDir::new().unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    // The bridge's store: the file store of the rho home it serves, which
    // this test's process does not select for itself.
    let bridge = FileCredentialStore::with_rho_home(home.path()).unwrap();
    bridge
        .set_secret(
            "daemon-http-tokens",
            r#"{"tokens":[{"name":"phone","sha256":"00"}]}"#,
        )
        .unwrap();
    devices::register_push(
        &bridge,
        "phone",
        "apns-1".to_owned(),
        PushEnvironment::Sandbox,
        "QxDul9iMwfCIpVdsd6sM9cOseX89lROcbIS1QpxZZio".to_owned(),
    )
    .unwrap();
    let before = pushed_to(&sessions);

    // What the bridge records as it starts on the file store, with
    // this test standing for the running bridge.
    let state_dir = rho_other_agents::paths::daemon_state_dir(home.path());
    std::fs::create_dir_all(&state_dir).unwrap();
    std::fs::write(
        state_dir.join("bridge-store.json"),
        format!(
            r#"{{"credential_store":"file","pid":{}}}"#,
            std::process::id()
        ),
    )
    .unwrap();

    assert_eq!(
        (before, pushed_to(&sessions)),
        (Vec::<String>::new(), vec!["phone".to_owned()])
    );
}

/// Approval `id` opens, which the person must answer.
fn opened(id: u64) -> wire::SessionEvent {
    wire::SessionEvent::InputRequested {
        request: Box::new(wire::InputRequest {
            id: InputRequestId(id),
            ask: wire::Ask::Approval(wire::ApprovalAsk {
                source: wire::ApprovalSource::Rho,
                operation: wire::Operation::Network { url: None },
                reason: String::new(),
            }),
            tool_call: None,
            timeout: None,
            asker: wire::InputAsker::Turn,
            subagent: None,
            told_starter: false,
            held_by: None,
        }),
    }
}

/// A loaded session whose pushes go to a recording sender at once.
async fn pushing() -> (Arc<LoadedSession>, Arc<Recording>, [TempDir; 2]) {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let session = load(&sessions, &root, Load::Busy).await;
    let (push, sender) = (Arc::new(Push::default()), recording());
    push.set(Some(Arc::clone(&sender) as _));
    session.link_push(push, Arc::new(OneDevice), Duration::ZERO);
    (session, sender, [root, home])
}

/// Waits for `sender`'s next push, and gives the requests pushed so far.
async fn pushed_after_next(sender: &Recording) -> Vec<InputRequestId> {
    tokio::time::timeout(Duration::from_secs(10), sender.notify.notified())
        .await
        .expect("another push goes");
    let bodies = sender.sent.lock().unwrap().clone();
    let request = |body: &String| {
        let mut body: serde_json::Value = serde_json::from_str(body).unwrap();
        let sealed = serde_json::from_value(body["rho"].take()).unwrap();
        // The private half of `OneDevice`'s key.
        let key = "gFeZHu-PHxrxj0qUkdFqHOMz9pXU24442nWXXER44Ps";
        match wire::open_push(key, &sealed).unwrap() {
            wire::PushContent::Request(push) => push.request,
            other => panic!("not about a request: {other:?}"),
        }
    };
    bodies.iter().map(request).collect()
}

// Covers: a push no device got must not silence the requests that open
// while its own still waits: the next one is pushed, and the lost one not
// again
// Owner: daemon input requests -> push
#[tokio::test]
async fn a_push_that_reached_no_device_lets_the_next_request_try() {
    let (session, sender, _dirs) = pushing().await;
    *sender.next.lock().unwrap() = Some(Sent::Failed("no network".to_owned()));

    session.publish_inputs(vec![opened(1)]);
    let lost = pushed_after_next(&sender).await;
    session.publish_inputs(vec![opened(2)]);
    let next = pushed_after_next(&sender).await;

    assert_eq!(
        (lost, next),
        (
            vec![InputRequestId(1)],
            vec![InputRequestId(1), InputRequestId(2)]
        )
    );
}

// Covers: a session sends one push at a time, so an old one still retrying
// never replaces a newer; and a request answered while its push waits for
// that, or within its grace period, must not silence one that still waits
// Owner: daemon input requests -> push
#[tokio::test]
async fn a_push_waits_for_the_one_before_it() {
    let (session, sender, _dirs) = pushing().await;
    let sending = Arc::clone(&session.push.get().unwrap().sending);
    let earlier = sending.lock_owned().await;
    tokio::time::pause();
    session.publish_inputs(vec![opened(1)]);
    session.publish_inputs(vec![opened(2)]);
    // timing-ok: the clock is paused, so this ends only once 1's push is held up
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(*sender.sent.lock().unwrap(), Vec::<String>::new());

    let answer = |id| {
        session.publish_inputs(vec![wire::SessionEvent::InputResolved {
            id: InputRequestId(id),
            resolution: wire::Resolution::Answered,
        }]);
    };
    answer(1);
    drop(earlier);
    tokio::time::resume();
    assert_eq!(pushed_after_next(&sender).await, [InputRequestId(2)]);
    answer(2);

    // No push's task runs before the next await, so 3, the only one then,
    // and 4 are answered within their grace periods.
    session.publish_inputs(vec![opened(3)]);
    answer(3);
    session.publish_inputs(vec![opened(4)]);
    session.publish_inputs(vec![opened(5)]);
    answer(4);
    assert_eq!(
        pushed_after_next(&sender).await,
        [InputRequestId(2), InputRequestId(5)]
    );
}
