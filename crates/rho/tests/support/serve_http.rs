//! What the tests of `rho daemon serve --http` share: starting a bridge
//! where it says it listens, and, for its moving onto another executable,
//! a free address, the server's stderr lines, and the pid a server on
//! Windows names once it started another in its place.

use std::{fs, path::Path, process::Stdio, time::SystemTime};

use tokio::io::{AsyncBufReadExt, BufReader};

use super::sessions::{Sandbox, DEADLINE};

/// The server's stderr, line by line.
pub(super) type Lines = tokio::io::Lines<BufReader<tokio::process::ChildStderr>>;

/// What the line says, before the new process's pid, once a server on
/// Windows started another to take its place.
const TOOK_OVER: &str = " as process ";

/// A loopback port nothing listens on now. Not port 0: on Windows the
/// server that takes over binds the address it was started with again.
pub(super) fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Starts `rho daemon serve --http address` in `sandbox`, as a person
/// does: the bridge, and where it says it listens (`host:port`), once it
/// recorded that in the rho home. Its later stderr goes to the test's.
/// Port 0 picks a free port the bridge then says, so nothing can take it
/// between choosing and binding.
pub(super) async fn spawn_bridge(
    sandbox: &Sandbox,
    address: &str,
) -> (tokio::process::Child, String) {
    let mut bridge = tokio::process::Command::from(sandbox.rho("fixed"));
    bridge
        .args(["daemon", "serve", "--http", address])
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut bridge = bridge.spawn().unwrap();
    let mut stderr = BufReader::new(bridge.stderr.take().unwrap()).lines();
    let listening = next_line(&mut stderr).await;
    let address = listening
        .strip_prefix("rho daemon serve listening on ws://")
        .and_then(|rest| rest.strip_suffix("/ws"))
        .unwrap_or_else(|| panic!("not where the bridge listens: {listening:?}"))
        .to_owned();
    tokio::spawn(async move {
        while let Ok(Some(line)) = stderr.next_line().await {
            eprintln!("bridge: {line}");
        }
    });
    (bridge, address)
}

/// The next line on `lines`, within [`DEADLINE`].
pub(super) async fn next_line(lines: &mut Lines) -> String {
    tokio::time::timeout(DEADLINE, lines.next_line())
        .await
        .expect("the server prints a line")
        .unwrap()
        .expect("the server's stderr stays open")
}

/// The pid of the process `line` says a server started in its place, if
/// it says so. Panics on a line that says so without a pid, so a changed
/// line fails here rather than leaving a stale pid to stop.
pub(super) fn took_over(line: &str) -> Option<u32> {
    let (_, rest) = line.split_once(TOOK_OVER)?;
    let pid = rest.split(' ').next().and_then(|pid| pid.parse().ok());
    Some(pid.unwrap_or_else(|| panic!("no pid in {line:?}")))
}

/// Writes the test's rho at `path`, stamped now, as a newer build's file
/// differs from the old.
pub(super) fn write_newer_rho(path: &Path) {
    fs::copy(env!("CARGO_BIN_EXE_rho"), path).unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now())
        .unwrap();
}

/// Puts the rho at `staged` in the place of the one at `exe`, which moves to
/// `aside`, as `rho update` does on Windows while it runs.
#[cfg(windows)]
pub(super) fn swap_running_rho(exe: &Path, staged: &Path, aside: &Path) {
    rename_once_free(exe, aside);
    rename_once_free(staged, exe);
}

/// Renames an executable written or started a moment ago. Another process,
/// such as a virus scanner, may still hold it open without sharing it, which
/// Windows refuses the rename for.
#[cfg(windows)]
fn rename_once_free(from: &Path, to: &Path) {
    const SHARING_VIOLATION: i32 = 32;
    let started = std::time::Instant::now();
    while let Err(error) = fs::rename(from, to) {
        if error.raw_os_error() != Some(SHARING_VIOLATION) || started.elapsed() >= DEADLINE {
            panic!("could not rename {}: {error}", from.display());
        }
        // timing-ok: retry interval while the file is held, behind the DEADLINE tripwire
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// The status the server at `address` answers a WebSocket upgrade without
/// a token with: 401 once it serves.
pub(super) async fn status_without_token(address: &str) -> u16 {
    rho_providers::ensure_rustls_ring_provider();
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("http://{address}/ws"))
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}
