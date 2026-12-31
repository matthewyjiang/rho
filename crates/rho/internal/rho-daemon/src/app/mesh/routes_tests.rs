use std::{sync::Arc, time::Duration};

use futures_util::FutureExt;
use pretty_assertions::assert_eq;
use rho_protocol::{
    BuildId, Client, ClientHello, ClientInfo, DaemonInfo, Notifications, SessionId,
};

use super::SessionRoutes;
use rho_daemon_link::daemon::{test_support::StubHost, Shutdown};

/// A client of a stub daemon whose connection stays open, and its
/// notifications.
async fn connected(shutdown: &Shutdown) -> (Arc<Client>, Notifications) {
    let host = StubHost::new(shutdown);
    let (stream, served) = tokio::io::duplex(64 * 1024);
    let info = DaemonInfo {
        version: "test".into(),
        pid: 0,
        build: BuildId::of_this_crate(),
    };
    tokio::spawn(async move {
        rho_protocol::serve_connection(served, &info, host, std::future::pending()).await
    });
    let hello = ClientHello::agent(ClientInfo {
        name: "mesh-routes-test".into(),
        version: "0".into(),
    });
    let (client, notifications, _) = Client::handshake(stream, hello).await.unwrap();
    (Arc::new(client), notifications)
}

/// Where the link's routing was when the link's teardown dropped it.
#[derive(Clone, Copy, Debug)]
enum Dropped {
    /// Waiting for the connection's next notification, as when the
    /// teardown aborts it before it read the connection's end.
    WhileWaiting,
    /// Before it first ran, as when the link ends at once.
    BeforeItRan,
}

// Covers: a connection's routes close once its routing ends, also when the
// link's teardown drops the routing with the link's other tasks, waiting or
// before it ran: the route an observer holds reads closed, and so does one
// opened after. A route left open waited forever, and with it a `wait`
// reading its replay, so a webhook watch of a linked machine's session never
// told why it waited once the machine went away.
// Owner: mesh::routes.
#[tokio::test]
async fn routes_close_once_their_routing_is_dropped() {
    let within = Duration::from_secs(1);
    let shutdown = Shutdown::default();
    for dropped in [Dropped::WhileWaiting, Dropped::BeforeItRan] {
        let (client, notifications) = connected(&shutdown).await;
        let routes = Arc::new(SessionRoutes::default());
        let routing = Arc::clone(&routes).serve(notifications, /*jobs*/ None);
        let mut held = routes
            .observe(&client, &SessionId::new("held"), within)
            .await
            .unwrap();

        match dropped {
            Dropped::WhileWaiting => {
                let routing = tokio::spawn(routing);
                // The test's runtime has one thread: the routing runs now,
                // up to its wait for the next notification.
                tokio::task::yield_now().await;
                routing.abort();
                assert!(routing.await.unwrap_err().is_cancelled());
            }
            Dropped::BeforeItRan => drop(routing),
        }
        let mut later = routes
            .observe(&client, &SessionId::new("later"), within)
            .await
            .unwrap();

        assert_eq!(
            (held.recv().now_or_never(), later.recv().now_or_never()),
            (Some(None), Some(None)),
            "{dropped:?}"
        );
    }
}
