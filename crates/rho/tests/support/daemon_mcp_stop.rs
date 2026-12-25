//! `rho mcp serve --http` told to stop, as a service manager does, through
//! the real binary.

use std::{fs, net::TcpListener, os::unix::fs::PermissionsExt, path::PathBuf};

use pretty_assertions::assert_eq;

use super::{listening, Sandbox, DEADLINE};

// Covers: a server leaves the daemon a note of how it was set while it
// runs, which can hold secrets, so nobody else reads it; on SIGTERM it ends
// by itself, takes the note with it and gives up its address, so another
// server can take its place.
// Owner: rho mcp serve --http stopping, through the actual binary.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_server_gives_up_its_address_and_its_note() {
    let sandbox = Sandbox::new();
    let notes = || -> Vec<PathBuf> {
        fs::read_dir(sandbox.isolated.rho_home().join("daemon/old-servers"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .collect()
    };
    let (mut server, _stderr, url) = listening(sandbox.rho("tool-call"), &[]).await;
    let modes: Vec<u32> = notes()
        .iter()
        .map(|note| fs::metadata(note).unwrap().permissions().mode() & 0o777)
        .collect();
    assert_eq!(modes, [0o600]);

    let pid = server.id().unwrap().try_into().unwrap();
    // SAFETY: `server` is this test's child, not waited for yet.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    let ended = tokio::time::timeout(DEADLINE, server.wait())
        .await
        .expect("the server ends")
        .unwrap();

    assert!(ended.success(), "{ended}");
    assert_eq!(notes(), Vec::<PathBuf>::new());
    let address = url
        .strip_prefix("http://")
        .and_then(|rest| rest.strip_suffix("/mcp"))
        .unwrap();
    TcpListener::bind(address).expect("the address is free");
}
