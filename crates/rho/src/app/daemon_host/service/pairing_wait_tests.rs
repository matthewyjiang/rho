use pretty_assertions::assert_eq;
use rho_protocol::ClientInfo;

use super::*;

fn caller(connection: u64) -> Caller {
    let client = ClientInfo {
        name: "test".to_owned(),
        version: "0".to_owned(),
    };
    Caller::new(ConnectionId::new(connection), client)
}

// Covers: the daemon stays while a code just minted is good, and while the
// connection that paired still lists machines, as `rho machines pair --all`
// does for hours; another client's listing holds it no longer.
// Owner: daemon_host::service::pairing_wait.
#[tokio::test(start_paused = true)]
async fn the_daemon_stays_while_someone_pairs() {
    let wait = PairingWait::default();
    let mut over = vec![wait.is_over()];
    let half = PAIRING_WAIT / 2;
    wait.pairs(&caller(1));
    tokio::time::advance(half).await;
    wait.lists(&caller(1));
    tokio::time::advance(half).await;
    over.push(wait.is_over());
    wait.lists(&caller(2));
    tokio::time::advance(half).await;
    over.push(wait.is_over());
    assert_eq!(over, [true, false, true]);
}
