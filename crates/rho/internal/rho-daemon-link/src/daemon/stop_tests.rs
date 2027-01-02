use pretty_assertions::assert_eq;
use rho_protocol::{BuildId, Client, ClientHello, ClientInfo, DaemonInfo};

use super::{ask_to_stop, AfterStop};
use crate::daemon::{test_support::StubHost, Ending, Shutdown};

// Covers: a command that replaces the daemon asks it with
// `rho/daemon/replace`, so its clients hear that another follows, and
// `rho daemon stop` with `rho/daemon/stop`.
// Owner: daemon stop.
#[tokio::test]
async fn the_daemon_is_told_what_follows_its_stop() {
    let cases = [
        ("replacement", AfterStop::Replacement, Ending::Replace),
        ("plain stop", AfterStop::Nothing, Ending::Stop),
    ];
    for (name, after, ending) in cases {
        let shutdown = Shutdown::default();
        let host = StubHost::new(&shutdown);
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
