//! `rho daemon serve --http` on Windows moving onto a replaced executable:
//! once an update renames the running `rho.exe` aside and puts a new one at
//! its path, the server starts the new one with its arguments and exits,
//! and the new one listens on the same address.

use std::process::Stdio;

use pretty_assertions::assert_eq;
use tokio::io::{AsyncBufReadExt, BufReader};

use super::{
    serve_http::{next_line, status_without_token, took_over, HeldAddress, Install},
    sessions::{Sandbox, DEADLINE},
};

// Covers: on Windows a server whose executable an update replaced starts
// the new one with its arguments and its stderr, then exits, and the new
// one waits for it and listens on the same address.
// Owner: rho daemon serve upgrade in place (Windows relaunch).
#[tokio::test]
async fn a_replaced_server_hands_its_address_to_the_new_rho() {
    let address = HeldAddress::claim();
    let sandbox = Sandbox::new();
    let install = Install::new(&sandbox);
    let mut command = tokio::process::Command::from(sandbox.rho_at(&install.rho(), "fixed"));
    command
        .args(["daemon", "serve", "--http", &address])
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut server = command.spawn().unwrap();
    let mut stderr = BufReader::new(server.stderr.take().unwrap()).lines();
    let listening = format!("rho daemon serve listening on ws://{address}/ws");
    assert_eq!(next_line(&mut stderr).await, listening);

    install.replace();
    while took_over(&next_line(&mut stderr).await).is_none() {}
    let exited = tokio::time::timeout(DEADLINE, server.wait())
        .await
        .expect("the server exits once its successor runs")
        .unwrap();
    assert!(exited.success(), "{exited:?}");
    assert_eq!(next_line(&mut stderr).await, listening);
    assert_eq!(status_without_token(&address).await, 401);
}
