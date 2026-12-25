use std::collections::BTreeSet;

use pretty_assertions::assert_eq;
use rho_protocol::{BuildId, Client, ClientHello, ClientInfo, DaemonFeature, DaemonInfo};

use super::{ask_to_stop, AfterStop};
use crate::daemon::{test_support::StubHost, Ending, Shutdown};

// Covers: a command that replaces the daemon asks it with
// `rho/daemon/replace` only once the daemon names `stopping_notice`, and
// stops an earlier daemon as before, so `rho update` and `rho daemon
// restart` still work against one (#1995).
// Owner: daemon stop.
#[tokio::test]
async fn a_replacement_stops_a_daemon_that_cannot_be_told_so() {
    let notice = || BTreeSet::from([DaemonFeature::StoppingNotice]);
    let cases = [
        (
            "earlier daemon",
            BTreeSet::new(),
            AfterStop::Replacement,
            Ending::Stop,
        ),
        (
            "replacement",
            notice(),
            AfterStop::Replacement,
            Ending::Replace,
        ),
        ("plain stop", notice(), AfterStop::Nothing, Ending::Stop),
    ];
    for (name, features, after, ending) in cases {
        let shutdown = Shutdown::default();
        let host = StubHost::naming(&shutdown, features);
        let (stream, served) = tokio::io::duplex(64 * 1024);
        let info = DaemonInfo {
            version: "test".into(),
            pid: 0,
            build: BuildId::of_this_crate(),
        };
        tokio::spawn(async move {
            rho_protocol::serve_connection(served, &info, host, std::future::pending()).await
        });
        let hello = ClientHello::command(ClientInfo {
            name: "daemon-cli-test".into(),
            version: "0".into(),
        });
        let (client, _, _) = Client::handshake(stream, hello).await.unwrap();

        let asked = ask_to_stop(&client, after)
            .await
            .map_err(|error| error.to_string());

        assert_eq!((asked, shutdown.ending()), (Ok(()), ending), "{name}");
    }
}
