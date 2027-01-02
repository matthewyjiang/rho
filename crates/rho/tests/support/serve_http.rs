//! What tests of a server over HTTP share: an address it keeps, what it
//! answers, and, on Windows, an install of rho.

use std::{
    fmt,
    net::{TcpListener, UdpSocket},
    ops::{Deref, Range},
};

#[cfg(windows)]
use super::sessions::Sandbox;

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

/// `rho.exe` copied into a sandbox's folder, as an install is, and the sandbox ends
/// whatever runs from it.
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
