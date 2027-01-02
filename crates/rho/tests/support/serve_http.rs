//! What the tests of `rho daemon serve --http` share: starting a bridge
//! where it says it listens, and, for its moving onto another executable,
//! an address it keeps, the server's stderr lines, and the pid a server on
//! Windows names once it started another in its place.

use std::{
    fmt,
    net::{TcpListener, UdpSocket},
    ops::{Deref, Range},
    path::Path,
    process::Stdio,
};

use tokio::io::{AsyncBufReadExt, BufReader};

use super::sessions::{Sandbox, DEADLINE};

/// The server's stderr, line by line.
pub(super) type Lines = tokio::io::Lines<BufReader<tokio::process::ChildStderr>>;

/// What the line says, before the new process's pid, once a server on
/// Windows started another to take its place.
const TOOK_OVER: &str = " as process ";

/// A loopback address (`host:port`) that is this test's until dropped, also
/// while nothing listens there: for a server that stops and starts again, or
/// a port that stays closed. Declare it before what listens or dials there,
/// so it is given up last.
pub(super) struct HeldAddress {
    address: String,
    /// Bound to the same port number. TCP and UDP ports are apart, so a
    /// server can still listen there, but no other test can hold it.
    _claim: UdpSocket,
}

impl HeldAddress {
    /// Below the ports Linux (32768 and up), macOS and Windows (49152 and
    /// up) hand out by default, for port 0 and for outgoing connections, so
    /// only a program that names one can take it. Above the ones `guest`
    /// claims its own way.
    const PORTS: Range<u16> = 29_000..32_000;

    pub(super) fn claim() -> Self {
        // From a random port on, so that a port just given up, which a
        // machine of the test before may still dial, isn't the next one.
        let start = uuid::Uuid::new_v4().as_u128() % Self::PORTS.len() as u128;
        Self::PORTS
            .cycle()
            .skip(start as usize)
            .take(Self::PORTS.len())
            .find_map(|port| {
                let claim = UdpSocket::bind(("127.0.0.1", port)).ok()?;
                // Another program may listen there.
                TcpListener::bind(("127.0.0.1", port)).ok()?;
                Some(Self {
                    address: format!("127.0.0.1:{port}"),
                    _claim: claim,
                })
            })
            .unwrap_or_else(|| panic!("every loopback port in {:?} is taken", Self::PORTS))
    }
}

impl Deref for HeldAddress {
    type Target = str;

    fn deref(&self) -> &str {
        &self.address
    }
}

impl fmt::Display for HeldAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self)
    }
}

// Covers: a test's server that is down loses its port to a port 0 or an
// outgoing connection, on a system that hands out the ports tests hold.
// Owner: the tests' own `HeldAddress`.
#[cfg(target_os = "linux")]
#[test]
fn the_system_hands_out_no_port_a_test_holds() {
    let range = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").unwrap();
    let handed_out: Vec<u16> = range
        .split_whitespace()
        .map(|port| port.parse().unwrap())
        .collect();
    let [first, last] = handed_out[..] else {
        panic!("not a port range: {range:?}");
    };
    let held = HeldAddress::PORTS;
    assert!(
        held.end <= first || last < held.start,
        "tests hold ports in {held:?}, but this system hands out {first} to {last}"
    );
}

/// Starts `rho daemon serve --http address` in `sandbox`, as a person
/// does: the bridge, and where it says it listens (`host:port`), once it
/// recorded that in the rho home. Its later stderr goes to the test's.
/// Port 0 picks a free port the bridge then says, so nothing can take it
/// between choosing and binding; a bridge that starts there again needs a
/// [`HeldAddress`].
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
    let address = loop {
        let line = next_line(&mut stderr).await;
        let listening = line.strip_prefix("rho daemon serve listening on ws://");
        if let Some(address) = listening.and_then(|rest| rest.strip_suffix("/ws")) {
            break address.to_owned();
        }
    };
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
/// line fails here rather than reading as no move.
pub(super) fn took_over(line: &str) -> Option<u32> {
    let (_, rest) = line.split_once(TOOK_OVER)?;
    let pid = rest.split(' ').next().and_then(|pid| pid.parse().ok());
    Some(pid.unwrap_or_else(|| panic!("no pid in {line:?}")))
}

/// Writes the test's rho at `path`, stamped now, as a newer build's file
/// differs from the old.
pub(super) fn write_newer_rho(path: &Path) {
    rho_tui_pty::copy_program(env!("CARGO_BIN_EXE_rho").as_ref(), path);
    // Elsewhere the copy is stamped now already, and opening it for writing
    // here could keep it from running.
    #[cfg(windows)]
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(std::time::SystemTime::now())
        .unwrap();
}

/// `rho.exe` copied into a sandbox's folder, where the test can replace it,
/// as an install is, and the sandbox ends whatever runs from it.
#[cfg(windows)]
pub(super) struct Install {
    dir: std::path::PathBuf,
}

#[cfg(windows)]
impl Install {
    pub(super) fn new(sandbox: &Sandbox) -> Self {
        let dir = sandbox.isolated.path().join("install");
        std::fs::create_dir(&dir).unwrap();
        let install = Self { dir };
        rho_tui_pty::copy_program(env!("CARGO_BIN_EXE_rho").as_ref(), &install.rho());
        install
    }

    pub(super) fn rho(&self) -> std::path::PathBuf {
        self.dir.join("rho.exe")
    }

    /// Replaces the running `rho.exe` as `rho update` does on Windows: the
    /// running file moves aside, and a newer one takes its name.
    pub(super) fn replace(&self) {
        let staged = self.dir.join("rho.new.exe");
        write_newer_rho(&staged);
        rename_once_free(&self.rho(), &self.dir.join("rho.old.exe"));
        rename_once_free(&staged, &self.rho());
    }
}

/// Renames an executable written or started a moment ago. Another process,
/// such as a virus scanner, may still hold it open without sharing it, which
/// Windows refuses the rename for.
#[cfg(windows)]
fn rename_once_free(from: &Path, to: &Path) {
    const SHARING_VIOLATION: i32 = 32;
    let started = std::time::Instant::now();
    while let Err(error) = std::fs::rename(from, to) {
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
    status_of(&format!("http://{address}/ws")).await
}

/// The status a plain request for `url` is answered with.
pub(super) async fn status_of(url: &str) -> u16 {
    rho_providers::ensure_rustls_ring_provider();
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(url)
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}
