use std::collections::BTreeSet;

use rho_protocol::{BuildId, Client, ClientEnvironment, ClientHello, ClientInfo, DaemonInfo};
use serde_json::Map;

use super::{act_on, ActError};
use crate::app::session_control::{OutsideCaller, OutsideGrant};
use rho_daemon_link::daemon::{test_support::StubHost, Shutdown};
use rho_sessions::app::session_policy::Limits;
use rho_sessions::caller_context::{Access, CallerContext};
use rho_sessions::session::command::Action;

// Covers: a server whose daemon predates `rho/session_control/act`, as one
// left running across an upgrade of rho, tells the caller to restart it,
// naming the feature, and sends it nothing.
// Owner: rho mcp serve's daemon reach.
#[tokio::test]
async fn a_daemon_that_predates_the_server_is_refused_with_what_to_do() {
    let shutdown = Shutdown::default();
    let host = StubHost::naming(&shutdown, BTreeSet::new());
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
        name: "mcp-control-test".into(),
        version: "0".into(),
    });
    let (client, _, _) = Client::handshake(stream, hello).await.unwrap();
    let caller = OutsideCaller::new(
        OutsideGrant::local(Access::Write, "4242-1a2b3c4d".into()),
        &CallerContext::ROOT,
        ClientEnvironment::default(),
        Limits {
            max_sessions: Some(1),
            max_depth: 1,
        },
    );
    let params = caller.params(Action::List, Map::new());

    let refused = act_on(&client, &params).await;

    assert!(matches!(refused, Err(ActError::Outdated)), "{refused:?}");
}
