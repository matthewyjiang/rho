use std::{path::Path, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{methods, StatusParams, StopParams, StopResponse};
use tempfile::TempDir;

use super::*;
use crate::daemon::{
    client, lock,
    paths::SocketFound,
    shutdown::Shutdown,
    test_support::{test_status, StubHost},
};

/// Failure bound for the server task to finish after a stop request.
const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(10);

fn prepared_paths(root: &Path) -> DaemonPaths {
    let paths = DaemonPaths::resolve(root, |_| None).unwrap();
    paths.prepare_runtime_dir().unwrap();
    paths
}

// Covers: a daemon serves the handshake, routes requests to the service its
// caller passed, keeps its socket private, and when that service stops it on
// `rho/daemon/stop`,
// acknowledges, ends its serve task, removes its socket and info file, and
// frees the lock.
// Owner: daemon server lifecycle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn daemon_serves_status_and_cleans_up_on_stop() {
    let root = TempDir::new().unwrap();
    let paths = prepared_paths(root.path());
    let bound = bind(&paths, lock::acquire(&paths).unwrap()).unwrap();
    let shutdown = Shutdown::default();
    let server = tokio::spawn(async move {
        bound
            .serve(
                StubHost::new(&shutdown),
                shutdown,
                crate::daemon::pipes().1,
                std::sync::Arc::new(|_, _| {}),
                |_| std::future::ready(()),
            )
            .await
            .release()
    });

    assert_eq!(paths.inspect_socket(), Ok(SocketFound::Private));
    let client::Connection { client, hello, .. } =
        client::connect(&paths, client::ConnectAs::Command.hello())
            .await
            .unwrap();
    assert_eq!(hello.daemon.pid, std::process::id());
    assert_eq!(hello.protocol, PROTOCOL_VERSION);

    let status = client
        .request::<methods::Status>(&StatusParams {})
        .await
        .unwrap();
    assert_eq!(status, test_status());
    assert_eq!(
        lock::read_record(&paths).map(|record| record.pid),
        Some(std::process::id())
    );

    let ack = client
        .request::<methods::Stop>(&StopParams {})
        .await
        .unwrap();
    assert_eq!(ack, StopResponse {});
    tokio::time::timeout(SHUTDOWN_DEADLINE, server)
        .await
        .expect("server stops after rho/daemon/stop")
        .unwrap()
        .unwrap();

    // Dropping a Windows pipe only cancels its pending read or accept: its
    // handle closes once the runtime has seen that complete. Until then the
    // pipe is busy, so wait that out; one that still takes clients fails.
    let mut found = paths.inspect_socket();
    let _ = tokio::time::timeout(SHUTDOWN_DEADLINE, async {
        while matches!(&found, Err(error) if error.is_unreadable()) {
            // timing-ok: poll interval inside the tripwire timeout
            tokio::time::sleep(Duration::from_millis(10)).await;
            found = paths.inspect_socket();
        }
    })
    .await;
    assert_eq!(found, Ok(SocketFound::Missing));
    assert!(!paths.info_file.exists(), "info file removed");
    // A child another test forks at this moment shares the lock's open file
    // description until it execs, so wait for the release rather than
    // sample it once.
    assert!(
        lock::wait_until_released(&paths, std::process::id(), SHUTDOWN_DEADLINE)
            .await
            .unwrap()
            .is_some(),
        "lock released"
    );
}
