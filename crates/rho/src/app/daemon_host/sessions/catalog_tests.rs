use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{ErrorCode, SessionDeleteParams};
use tempfile::TempDir;
use tokio::time::timeout;

use crate::app::daemon_host::{
    jobs::{JobRegistry, JobStore},
    sessions::{
        feed::ResumeFrom,
        test_sessions::{load, load_owned, Load},
        Owner, Sessions,
    },
    wire::session_to_wire,
};
use crate::app::pull_requests::ScriptedForge;

/// Bounds each wait on an explicit signal; never the way a test syncs.
const TEST_BUDGET: Duration = Duration::from_secs(5);

// Covers: a delete that spares sessions a client has open refuses one a
// client attached to while the delete waited for the session's runtime,
// after its first look found no client, and leaves it loaded with its
// client still following, rather than detaching that client as deleted
// (#1818).
// Owner: daemon session delete.
#[tokio::test]
async fn a_client_that_attaches_while_a_sparing_delete_waits_keeps_its_session() {
    use std::{
        future::{poll_fn, Future},
        task::Poll,
    };

    let Some(home) = super::super::test_sessions::isolated_delete_home() else {
        return;
    };
    let root = TempDir::new().unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
    let sessions = Sessions::new(jobs, &home, ScriptedForge::new());
    let session = load(&sessions, &root, Load::Saved).await;
    let ended_turn = session.engine.try_lock().unwrap();

    let delete = sessions.delete(SessionDeleteParams {
        session: session_to_wire(session.id.clone()),
        unless_attached: true,
        work: rho_protocol::DeleteWork::Refuse,
    });
    tokio::pin!(delete);
    // The catalog check can yield first. Only take_to_delete clones the
    // engine mutex in this fixture, to queue its owned lock.
    let owners = Arc::strong_count(&session.engine);
    let (refused, _client) = timeout(TEST_BUDGET, async {
        poll_fn(|cx| {
            assert!(delete.as_mut().poll(cx).is_pending());
            if Arc::strong_count(&session.engine) > owners {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
        let client = session.feed.attach(ResumeFrom::default());
        drop(ended_turn);
        assert!(session.engine.try_lock().is_err(), "delete was not queued");
        (delete.await, client)
    })
    .await
    .expect("the delete waits for the runtime and answers once it is free");
    let refused = refused.map(|_| ()).map_err(|error| error.error_code());

    let loaded = sessions.loaded().contains_key(&session.id);
    let has_runtime = session.engine.lock().await.is_some();
    assert_eq!(
        (refused, session.feed.followed(), loaded, has_runtime),
        (Err(Some(ErrorCode::SessionInUse)), true, true, true)
    );
}

// Covers: the loaded sessions a delete takes with a session are those it
// owns at any depth, as the store deletes them: its forks, its subagents'
// sessions a person reopened, and theirs, and no other session's.
// Owner: daemon session delete.
#[tokio::test]
async fn a_delete_takes_the_loaded_sessions_its_session_owns_at_any_depth() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let deleted = load(&sessions, &root, Load::Saved).await.id.clone();
    let other = load(&sessions, &root, Load::Saved).await.id.clone();
    let fork = load_owned(&sessions, &root, Owner::Forked(deleted.clone())).await;
    let forks_subagent = load_owned(&sessions, &root, Owner::Delegated(fork.id.clone())).await;
    let subagent = load_owned(&sessions, &root, Owner::Delegated(deleted.clone())).await;
    load_owned(&sessions, &root, Owner::Delegated(other)).await;

    let mut owned: Vec<_> = sessions
        .owned_by(&deleted)
        .into_iter()
        .map(|(session, _)| session)
        .collect();
    owned.sort();
    let mut expected = vec![
        fork.id.clone(),
        forks_subagent.id.clone(),
        subagent.id.clone(),
    ];
    expected.sort();
    assert_eq!(owned, expected);
}
