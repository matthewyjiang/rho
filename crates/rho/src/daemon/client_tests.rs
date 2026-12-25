use std::sync::Arc;

use tempfile::TempDir;
use tokio::time::timeout;

use super::*;
use crate::daemon::{
    server,
    shutdown::{Ending, Shutdown},
    test_support::{RefusingListener, StubHost},
};

// Covers: a client of a restart is answered by the daemon that stays, where the
// restarted one makes way for it while the client connects, as it does for
// the process of rho's service.
// Owner: daemon client.
#[tokio::test]
async fn a_client_of_a_restart_outlasts_a_daemon_that_makes_way() {
    let root = TempDir::new().unwrap();
    let paths = DaemonPaths::resolve(root.path(), |_| None).unwrap();
    let lock = lock::acquire(&paths).unwrap();
    let restarted = RefusingListener::bind(&paths);
    let shutdown = Shutdown::default();

    let client = async {
        let hello = ConnectAs::Command.hello();
        let params = rho_protocol::methods::StatusParams::default();
        let asked = request_restarting::<rho_protocol::methods::Status>(&paths, hello, &params);
        let answered = timeout(DAEMON_RESTART_TIMEOUT, asked).await;
        shutdown.request(Ending::Stop, |_| {});
        answered.expect("the daemon that stays answers in time")
    };
    let daemons = async {
        restarted.leave_next().await;
        let stays = server::bind(&paths, lock).unwrap();
        let served = stays.serve(
            StubHost::new(&shutdown),
            shutdown.clone(),
            crate::daemon::pipes().1,
            Arc::new(|_, _| {}),
            |_| std::future::ready(()),
        );
        served.await.release().unwrap();
    };
    let (answered, ()) = tokio::join!(client, daemons);

    let (connection, status) = answered.unwrap();
    assert_eq!(
        (connection.hello.daemon.pid, status.unwrap().version),
        (std::process::id(), "test".to_owned())
    );
}
