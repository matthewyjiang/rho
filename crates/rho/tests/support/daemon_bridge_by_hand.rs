//! A bridge a person started by hand, on an OS where
//! `rho daemon bridge setup` has no service manager to set one up
//! (Windows): with one running where other machines reach it,
//! `rho machines link` links two machines and `rho machines pair` pairs a
//! device, through the real binary and two daemons in sandboxed homes,
//! each with its own credential store and by-hand bridge. Without one, or
//! with one on loopback alone, the daemon refuses to listen or mint.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    process::{Output, Stdio},
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{DevicePair, MeshListen, MeshRename},
    AnyPairing, Client, DaemonIdentity, Device, DevicePairParams, DevicePairResponse, ErrorCode,
    LinkedMachine, ListenRefusal, MeshLinkCodeResponse, MeshListenParams, MeshRenameParams,
    PairRequest, PairResponse,
};
use serde::Deserialize;

use super::{
    auth::rpc_error,
    serve_http::spawn_bridge,
    sessions::{Sandbox, DEADLINE},
};

/// What `rho machines list --json` prints.
#[derive(Debug, Deserialize)]
struct Listed {
    this_machine: DaemonIdentity,
    url: Option<String>,
    machines: Vec<LinkedMachine>,
    /// Absent while the bridge is not running.
    devices: Option<Vec<Device>>,
}

/// A machine: its bridge once it serves one, its sandbox and daemon, and a
/// client connected to that daemon. The bridge comes first, so it stops
/// before the sandbox stops the daemon and removes the home it serves.
struct Machine {
    _bridge: Option<tokio::process::Child>,
    sandbox: Sandbox,
    client: Client,
}

impl Machine {
    /// A machine called `name`, with no bridge.
    async fn start(name: &str) -> Self {
        let sandbox = Sandbox::new();
        let client = sandbox.start_daemon("fixed").await;
        client
            .request::<MeshRename>(&MeshRenameParams::new(name))
            .await
            .unwrap();
        let _ = rustls::crypto::ring::default_provider().install_default();
        Self {
            _bridge: None,
            sandbox,
            client,
        }
    }

    /// A machine called `name`, with a bridge started by hand on a free
    /// port of `ip`.
    async fn serving(name: &str, ip: IpAddr) -> Self {
        let mut machine = Self::start(name).await;
        machine.serve(ip).await;
        machine
    }

    /// Starts `rho daemon serve --http` on a free port of `ip`, as a person
    /// does.
    async fn serve(&mut self, ip: IpAddr) {
        let (bridge, _) = spawn_bridge(&self.sandbox, &SocketAddr::new(ip, 0).to_string()).await;
        self._bridge = Some(bridge);
    }

    /// Runs `rho machines ARGS` in this machine's sandbox to its end.
    async fn rho(&self, args: &[&str]) -> Output {
        let mut command = tokio::process::Command::from(self.sandbox.rho("fixed"));
        command
            .arg("machines")
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        tokio::time::timeout(DEADLINE, command.output())
            .await
            .expect("rho machines ends")
            .unwrap()
    }

    /// What `rho machines ARGS` printed on stdout, which it must succeed.
    async fn said(&self, args: &[&str]) -> String {
        let output = self.rho(args).await;
        assert!(
            output.status.success(),
            "rho machines {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    async fn listed(&self) -> Listed {
        serde_json::from_str(&self.said(&["list", "--json"]).await).unwrap()
    }
}

/// An address of this machine other machines on its network reach: the
/// private IPv4 address it would send from. Connecting a UDP socket sends
/// nothing.
fn private_address() -> IpAddr {
    let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).unwrap();
    let ip = socket.local_addr().unwrap().ip();
    assert!(
        matches!(ip, IpAddr::V4(v4) if v4.is_private()),
        "this machine sends from {ip}, which is no private address a bridge may listen on"
    );
    ip
}

// Covers: on an OS with no service manager, a bridge each machine's
// person started by hand counts as listening, so a link string printed on
// one, `rho machines link --json`, is redeemed with `rho machines link`
// on the other at the first's bridge, and each lists the other; and
// `rho machines pair --json` prints a device's pairing string for that
// bridge, which a device redeems there and is then listed.
// Owner: daemon mesh listen and code minting without setup, through the
// machines CLI and two real daemons and bridges.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bridges_started_by_hand_link_machines_and_pair_devices() {
    let ip = private_address();
    let win = Machine::serving("win", ip).await;
    let other = Machine::serving("box", ip).await;

    let offered: MeshLinkCodeResponse =
        serde_json::from_str(&win.said(&["link", "--json"]).await).unwrap();
    other.said(&["link", &offered.pairing]).await;

    let paired: DevicePairResponse =
        serde_json::from_str(&win.said(&["pair", "--json"]).await).unwrap();
    let Ok(AnyPairing::Code(code)) = paired.pairing.parse() else {
        panic!("a version-2 pairing string, not {:?}", paired.pairing);
    };
    let device: PairResponse = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(code.redeem_url())
        .json(&PairRequest::new(&code.code, "Test Phone").with_platform("ios"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let (win_listed, other_listed) = (win.listed().await, other.listed().await);
    let names = |listed: &Listed| -> Vec<String> {
        listed
            .machines
            .iter()
            .map(|machine| machine.name.clone())
            .collect()
    };
    let devices: Vec<String> = win_listed
        .devices
        .iter()
        .flatten()
        .map(|device| device.name.clone())
        .collect();
    assert_eq!(
        (
            win_listed.this_machine.name.as_str(),
            names(&win_listed),
            names(&other_listed),
            code.url.to_string(),
            devices,
        ),
        (
            "win",
            vec!["box".to_owned()],
            vec!["win".to_owned()],
            win_listed
                .url
                .clone()
                .expect("win lists where its bridge is"),
            vec![device.name.clone()],
        )
    );
}
// Covers: on an OS with no service manager, the daemon neither listens
// for other machines nor mints a device's pairing code before a bridge
// serves them, with none started and with one on loopback alone, which
// serves this machine only: listening refuses as `unsupported`, whose
// message says what to run, and pairing as `BridgeNotSetUp`.
// Owner: daemon mesh listen and code minting without setup.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_bridge_off_loopback_the_daemon_neither_listens_nor_mints() {
    let mut win = Machine::start("win").await;
    let refusals = async |win: &Machine| {
        let listen = win
            .client
            .request::<MeshListen>(&MeshListenParams::default())
            .await
            .map_err(rpc_error)
            .unwrap_err();
        let pair = win
            .client
            .request::<DevicePair>(&DevicePairParams::unnamed())
            .await
            .map_err(rpc_error)
            .unwrap_err();
        (ListenRefusal::of(&listen), pair.code)
    };
    let none = refusals(&win).await;
    win.serve(IpAddr::V4(Ipv4Addr::LOCALHOST)).await;
    let loopback = refusals(&win).await;

    let refused = (
        Some(ListenRefusal::Unsupported),
        ErrorCode::BridgeNotSetUp.code(),
    );
    assert_eq!([none, loopback], [refused.clone(), refused]);
}
