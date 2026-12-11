//! `rho daemon serve --http` started where a bridge on its rho home already
//! serves, as the bridge's scheduled task on Windows starts one every
//! minute its last one stopped: it says so and exits with success, so
//! nothing records a failure, and the bridge that serves is left alone.

use std::process::{Output, Stdio};

use pretty_assertions::assert_eq;

use super::{
    serve_http::{spawn_bridge, status_without_token},
    sessions::{Sandbox, DEADLINE},
};

/// Runs `rho daemon serve --http address` in `sandbox`, on the credential
/// store `store`, to its end.
async fn serve(sandbox: &Sandbox, address: &str, store: &str) -> Output {
    let mut command = tokio::process::Command::from(sandbox.rho("fixed"));
    command
        .env("RHO_CREDENTIAL_STORE", store)
        .args(["daemon", "serve", "--http", address])
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    tokio::time::timeout(DEADLINE, command.output())
        .await
        .expect("a bridge that cannot serve exits")
        .unwrap()
}

// Covers: a bridge started on the address a bridge on its rho home serves
// exits at once with success, and that bridge still serves; one that would
// read another credential store, or one on an address another program
// holds, still fails.
// Owner: rho daemon serve startup.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bridge_started_where_one_serves_exits_quietly() {
    let sandbox = Sandbox::new();
    let (_bridge, address) = spawn_bridge(&sandbox, "127.0.0.1:0").await;
    let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let elsewhere = held.local_addr().unwrap().to_string();

    // The sandbox runs every rho on the file store.
    let again = serve(&sandbox, &address, "file").await;
    let other_store = serve(&sandbox, &address, "os").await;
    let taken = serve(&sandbox, &elsewhere, "file").await;

    assert_eq!(
        (
            again.status.success(),
            status_without_token(&address).await,
            other_store.status.success(),
            taken.status.success(),
        ),
        (true, 401, false, false),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
}
