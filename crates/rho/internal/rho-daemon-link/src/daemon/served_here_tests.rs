use std::time::Duration;

use futures_util::poll;
use rho_sdk::CancellationToken;
use tempfile::TempDir;
use tokio::time::timeout;

use super::ServedHere;
use crate::daemon::{
    client::{connect, ConnectAs, ConnectError},
    lock,
    server::bind,
    shutdown::{Ending, Shutdown},
    test_support::StubHost,
    DaemonPaths,
};

/// Failure bound for a connection that would wait for the next daemon.
const DEADLINE: Duration = Duration::from_secs(10);

fn paths(root: &TempDir) -> DaemonPaths {
    let paths = DaemonPaths::resolve(root.path(), |_| None).unwrap();
    paths.prepare_runtime_dir().unwrap();
    paths
}

// Covers: a daemon that restarts, which waits for its requests before it
// makes way, tells one that connects to it from its own process that no
// daemon runs, rather than have it wait for the restarted one.
// Owner: daemon server lifecycle.
#[tokio::test]
async fn a_restarting_daemon_does_not_wait_for_itself() {
    let root = TempDir::new().unwrap();
    let paths = paths(&root);
    let bound = bind(&paths, lock::acquire(&paths).unwrap()).unwrap();
    let shutdown = Shutdown::default();
    shutdown.request(Ending::Restart, |_| {});
    let service = StubHost::new(&shutdown);
    let mut connected = None;

    let serving = bound.serve(
        service,
        shutdown,
        crate::daemon::pipes().1,
        std::sync::Arc::new(|_, _| {}),
        |_| async {
            connected = Some(connect(&paths, ConnectAs::Agent.hello()).await.map(drop));
        },
    );
    let served = timeout(DEADLINE, serving)
        .await
        .expect("serving ends while its own process connects");

    assert!(
        matches!(connected, Some(Err(ConnectError::NotRunning))),
        "{connected:?}"
    );
    served.release().unwrap();
}

// Covers: a connection already made, whose hello waits in the socket for a
// daemon that no longer reads it, ends as that daemon is asked to.
// Owner: daemon::connect.
#[tokio::test]
async fn a_hello_the_ending_daemon_never_read_is_given_up() {
    let root = TempDir::new().unwrap();
    let paths = paths(&root);
    // Bound and never served, as its accepting has ended.
    let bound = bind(&paths, lock::acquire(&paths).unwrap()).unwrap();
    let ending = CancellationToken::new();
    let _here = ServedHere::new(&paths.socket, ending.clone());
    let connecting = connect(&paths, ConnectAs::Agent.hello());
    tokio::pin!(connecting);
    assert!(poll!(&mut connecting).is_pending());

    ending.cancel();

    let connected = timeout(DEADLINE, connecting).await.expect("it is given up");
    assert!(matches!(connected, Err(ConnectError::NotRunning)));
    drop(bound);
}
