use std::{ffi::OsString, net::TcpListener, path::PathBuf};

use pretty_assertions::assert_eq;

use rho_daemon_link::daemon::Executable;

// Covers: a re-execution passes on the arguments the server started with
// and drops the socket, predecessor or installed path an earlier one handed
// it, so an HTTP server upgraded again and again hands on exactly one, and a
// Scoop install's moves onto its next copy with exactly one `--copy-of`.
// Owner: shared HTTP in-place upgrade.
#[test]
fn a_relaunch_keeps_the_arguments_but_an_earlier_handoff() {
    let args = |args: &[&str]| args.iter().map(OsString::from).collect::<Vec<_>>();
    let cases = [
        (
            args(&[
                "mcp",
                "serve",
                "--http",
                "127.0.0.1:8765",
                "--name",
                "lab-box",
            ]),
            args(&[
                "mcp",
                "serve",
                "--http",
                "127.0.0.1:8765",
                "--name",
                "lab-box",
            ]),
        ),
        (
            args(&[
                "mcp",
                "serve",
                "--http",
                "127.0.0.1:8765",
                "--listener-fd",
                "7",
            ]),
            args(&["mcp", "serve", "--http", "127.0.0.1:8765"]),
        ),
        (
            args(&[
                "daemon",
                "serve",
                "--http",
                "127.0.0.1:8766",
                "--allow-host",
                "rho.example.com",
                "--listener-fd",
                "9",
            ]),
            args(&[
                "daemon",
                "serve",
                "--http",
                "127.0.0.1:8766",
                "--allow-host",
                "rho.example.com",
            ]),
        ),
        (
            args(&[
                "daemon",
                "serve",
                "--http",
                "127.0.0.1:8766",
                "--predecessor",
                "4242",
            ]),
            args(&["daemon", "serve", "--http", "127.0.0.1:8766"]),
        ),
        (
            args(&[
                "daemon",
                "serve",
                "--http",
                "127.0.0.1:8766",
                "--copy-of",
                r"C:\Users\me\scoop\apps\rho\current\rho.exe",
                "--predecessor",
                "4242",
            ]),
            args(&["daemon", "serve", "--http", "127.0.0.1:8766"]),
        ),
    ];
    for (given, kept) in cases {
        let upgrade = super::Upgrade::new(
            "rho daemon serve",
            Executable::at(PathBuf::from("rho")),
            given.into_iter(),
        );
        assert_eq!(upgrade.args, kept);
    }
}

// Covers: adopting an inherited listener rejects a socket bound to a different
// address/port than `--http` requested, and accepts a matching address or port 0.
// Owner: shared HTTP in-place upgrade.
#[tokio::test]
async fn adopted_listener_checks_bound_address() {
    let std_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    std_listener.set_nonblocking(true).unwrap();
    let local = std_listener.local_addr().unwrap();

    let wrong = std::net::SocketAddr::from(([127, 0, 0, 1], local.port().wrapping_add(1).max(1)));
    let dup = std_listener.try_clone().unwrap();
    assert!(super::adopted_listener(dup, wrong).is_err());

    let wildcard_port = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
    let dup = std_listener.try_clone().unwrap();
    assert_eq!(
        super::adopted_listener(dup, wildcard_port)
            .unwrap()
            .local_addr()
            .unwrap(),
        local
    );

    assert_eq!(
        super::adopted_listener(std_listener, local)
            .unwrap()
            .local_addr()
            .unwrap(),
        local
    );
}
