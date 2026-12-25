//! Linking two machines (`rho/mesh/*`), through two real daemons in
//! sandboxed homes, each with its own credential store: one with a real
//! `rho daemon serve --http` on loopback, whose link code the other
//! redeems at that bridge (`POST /link`, then `POST /link/finish`), the
//! linked machine then controlling sessions over that bridge, and the two
//! keeping their link up.

use pretty_assertions::assert_eq;
use std::path::PathBuf;

use rho_protocol::{
    methods::{
        DeviceList, DevicePair, JobList, MeshAway, MeshGrantGet, MeshGrantSet, MeshGrantUpdate,
        MeshLink, MeshLinkCode, MeshList, MeshUnlink, Method, SessionConfigure, SessionNew,
        SessionNewQueried, Status, MESH_GRANT_UPDATE,
    },
    AnyPairing, AwayReason, Client, CodePairing, DaemonId, DaemonIdentity, DeviceKind,
    DeviceListParams, DevicePairParams, ErrorCode, JobListParams, LinkGrant, LinkGrantFolders,
    LinkOpener, LinkState, LinkedMachine, MeshAwayParams, MeshGrantGetParams, MeshGrantResponse,
    MeshGrantSetParams, MeshGrantUpdateParams, MeshLinkCodeParams, MeshLinkParams, MeshListParams,
    MeshUnlinkParams, PairRequest, PermissionMode, SessionChange, SessionConfigureParams,
    SessionId, SessionNewParams, SessionNewQuery, SessionSetup, StatusParams,
};
use rho_providers::credentials::{CredentialStore, FileCredentialStore};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::watch,
    task::{JoinHandle, JoinSet},
};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use super::{
    auth::rpc_error,
    devices::{connect_over_bridge, serve_bridge},
    git_repo::{git, init_repo},
    sessions::Sandbox,
};

/// A daemon id neither machine has.
const ANOTHER_DAEMON: &str = "0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d";

/// When, after a goodbye, a machine's daemon asks the machine that said it
/// whether it is still there (`RHO_TEST_AWAY_CHECK`), in place of the
/// release's 45 s `AWAY_CHECK`.
#[derive(Clone, Copy, Debug)]
enum AwayCheck {
    /// Never: a goodbye stands until its connection ends or another
    /// replaces it, so nothing a test reads after one races the check.
    Never,
    /// At once: a test that reads what the goodbye shows first holds the
    /// check's ping back ([`Flow::Hold`]).
    AtOnce,
}

impl AwayCheck {
    /// The value of `RHO_TEST_AWAY_CHECK` for it.
    fn value(self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::AtOnce => "0",
        }
    }
}

/// Two machines: `there`, whose daemon has a bridge on loopback, and
/// `here`, whose daemon has none, each with a frontend connected directly,
/// as over ssh.
struct Machines {
    here: Machine,
    there: Machine,
    /// Where `there`'s bridge listens.
    address: String,
    http: reqwest::Client,
    _bridge: tokio::process::Child,
}

struct Machine {
    sandbox: Sandbox,
    client: Client,
    away_check: AwayCheck,
}

impl Machine {
    async fn start(away_check: AwayCheck) -> Self {
        let sandbox = Sandbox::new();
        let client = Self::start_daemon(&sandbox, away_check).await;
        Self {
            sandbox,
            client,
            away_check,
        }
    }

    /// Starts its daemon again, once it stopped, as it started.
    async fn restart(&mut self) {
        self.client = Self::start_daemon(&self.sandbox, self.away_check).await;
    }

    /// Starts `sandbox`'s daemon, checking a goodbye as `away_check` says.
    async fn start_daemon(sandbox: &Sandbox, away_check: AwayCheck) -> Client {
        let mut daemon = sandbox.rho("fixed");
        daemon.env("RHO_TEST_AWAY_CHECK", away_check.value());
        sandbox.spawn_daemon(daemon, &[]).await.1
    }

    fn identity(&self) -> DaemonIdentity {
        self.client
            .daemon_identity()
            .expect("the daemon names itself")
            .clone()
    }

    /// Stops its daemon, as `rho daemon stop` does.
    async fn stop(&self) {
        let stopped = tokio::process::Command::from(self.sandbox.rho("fixed"))
            .args(["daemon", "stop"])
            .status()
            .await
            .unwrap();
        assert!(stopped.success(), "rho daemon stop");
    }

    /// What its daemon logged of its last goodbye: the machines that heard
    /// it, refused it, and did not answer, each list as logged, through its
    /// closing `]`. The log is the only place a daemon tells how its goodbye
    /// went, so this reads its fields, as tracing's text format writes a
    /// `Vec<String>`'s Debug.
    fn goodbye(&self) -> [String; 3] {
        let log = self.sandbox.isolated.daemon_log();
        let line = log
            .lines()
            .rev()
            .find(|line| line.contains(" unanswered="))
            .unwrap_or_else(|| panic!("no goodbye in the daemon log:\n{log}"));
        let field = |name: &str| {
            line.split(&format!(" {name}="))
                .nth(1)
                .and_then(|rest| rest.split_inclusive(']').next())
                .unwrap_or_else(|| panic!("no {name} in {line:?}"))
                .to_owned()
        };
        ["heard", "refused", "unanswered"].map(field)
    }

    /// Waits until the machine lists one linked machine for which `ready`
    /// holds, and answers it.
    async fn wait_for(&self, what: &str, ready: impl Fn(&LinkedMachine) -> bool) -> LinkedMachine {
        self.sandbox
            .poll_until(what, async || {
                let listed = self.list().await;
                listed.into_iter().find(|machine| ready(machine))
            })
            .await
    }

    async fn list(&self) -> Vec<LinkedMachine> {
        let listed = self
            .client
            .request::<MeshList>(&MeshListParams::default())
            .await
            .unwrap();
        assert_eq!(listed.this_machine, self.identity());
        listed.machines
    }

    /// Unlinks `machine`: whether it was linked.
    async fn unlink(&self, machine: &str) -> bool {
        self.client
            .request::<MeshUnlink>(&MeshUnlinkParams::new(machine))
            .await
            .unwrap()
            .unlinked
    }

    /// The token this machine reaches the machine it linked with with, as
    /// its credential store keeps it.
    fn dial_token(&self) -> String {
        let store = FileCredentialStore::with_rho_home(self.sandbox.isolated.rho_home()).unwrap();
        let links: serde_json::Value =
            serde_json::from_str(&store.get_secret_fresh("mesh-links").unwrap().unwrap()).unwrap();
        links["links"][0]["dial_token"]
            .as_str()
            .expect("the link holds a token to reach the other machine with")
            .to_owned()
    }
}

impl Machines {
    /// Two machines that never check a goodbye ([`AwayCheck::Never`]).
    async fn start() -> Self {
        Self::start_checking(AwayCheck::Never).await
    }

    /// Two machines that check a goodbye as `away_check` says.
    async fn start_checking(away_check: AwayCheck) -> Self {
        let there = Machine::start(away_check).await;
        let (bridge, address) = serve_bridge(&there.sandbox).await;
        let here = Machine::start(away_check).await;
        rho_providers::ensure_rustls_ring_provider();
        Self {
            here,
            there,
            address,
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            _bridge: bridge,
        }
    }

    /// A fresh link code from `there`.
    async fn link_code(&self) -> CodePairing {
        let minted = self
            .there
            .client
            .request::<MeshLinkCode>(&MeshLinkCodeParams::default())
            .await
            .unwrap();
        code_pairing(&minted.pairing)
    }

    /// A fresh device code from `there`.
    async fn device_code(&self) -> CodePairing {
        let paired = self
            .there
            .client
            .request::<DevicePair>(&DevicePairParams::unnamed())
            .await
            .unwrap();
        code_pairing(&paired.pairing)
    }

    /// `here` links with a fresh link code from `there`, reaching its
    /// bridge through `relay`.
    async fn link_through(&self, relay: &Relay) {
        let link = self.link_code().await;
        let through_relay = CodePairing::new(
            format!("ws://{}/ws", relay.address).parse().unwrap(),
            link.code,
            link.name,
        )
        .for_link(self.there.identity().id);
        self.link(&through_relay).await.unwrap();
    }

    /// `here` links with what `pairing` says.
    async fn link(&self, pairing: &CodePairing) -> Result<LinkedMachine, rho_protocol::RpcError> {
        self.here
            .client
            .request::<MeshLink>(&MeshLinkParams::new(pairing.to_string()))
            .await
            .map(|linked| linked.machine)
            .map_err(rpc_error)
    }

    /// `there`'s grant to `here` set to `grant`.
    async fn grant(&self, grant: LinkGrant) {
        self.there
            .client
            .request::<MeshGrantSet>(&MeshGrantSetParams::new(&self.here.identity().name, grant))
            .await
            .unwrap();
    }
}

/// A loopback TCP relay to a bridge, which passes what the bridge sends
/// back as its [`Flow`] says, keeping each connection open. Stops relaying
/// when dropped.
struct Relay {
    address: String,
    flow: watch::Sender<Flow>,
    accepting: JoinHandle<()>,
}

/// What a [`Relay`] does with what the bridge sends back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flow {
    /// Passes it on.
    Pass,
    /// Keeps it until it passes again, as a machine slow to read.
    Hold,
    /// Drops it, as a network that went down under a machine going to
    /// sleep just after its goodbye left.
    Drop,
}

impl Relay {
    async fn to(upstream: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (flow, flowing) = watch::channel(Flow::Pass);
        let upstream = upstream.to_owned();
        let accepting = tokio::spawn(async move {
            // Dropped with this task, which ends every connection.
            let mut connections = JoinSet::new();
            while let Ok((client, _)) = listener.accept().await {
                let upstream = TcpStream::connect(&upstream).await.unwrap();
                let (mut client_read, mut client_write) = client.into_split();
                let (mut upstream_read, mut upstream_write) = upstream.into_split();
                connections.spawn(async move {
                    let _ = tokio::io::copy(&mut client_read, &mut upstream_write).await;
                    let _ = upstream_write.shutdown().await;
                });
                let mut flowing = flowing.clone();
                connections.spawn(async move {
                    let mut buffer = vec![0; 64 * 1024];
                    while let Ok(read @ 1..) = upstream_read.read(&mut buffer).await {
                        // Checked after each read, so bytes read once a hold
                        // began wait for it to end.
                        let Ok(flow) = flowing
                            .wait_for(|flow| *flow != Flow::Hold)
                            .await
                            .map(|flow| *flow)
                        else {
                            return;
                        };
                        if flow == Flow::Pass
                            && client_write.write_all(&buffer[..read]).await.is_err()
                        {
                            return;
                        }
                    }
                    let _ = client_write.shutdown().await;
                });
            }
        });
        Self {
            address,
            flow,
            accepting,
        }
    }

    /// Does `flow` with what the bridge sends from now on, and with what it
    /// sent that a hold kept.
    fn set(&self, flow: Flow) {
        self.flow.send_replace(flow);
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}

/// `machine`, but for what comes and goes as the two connect, and what the
/// other side's grant report brings, when and whether it takes this one's
/// vouches: the link as both sides keep it.
pub(super) fn at_rest(mut machine: LinkedMachine) -> LinkedMachine {
    machine.state = LinkState::Connecting;
    machine.opened_by = None;
    machine.last_seen = None;
    machine.path = None;
    machine.may_there_reported_at = None;
    machine.vouch_accepted = None;
    machine
}

/// Whether `machine` is online, and a ping over the link has been timed.
pub(super) fn online(machine: &LinkedMachine) -> bool {
    matches!(
        machine.state,
        LinkState::Online {
            rtt_ms: Some(_),
            ..
        }
    )
}

fn code_pairing(pairing: &str) -> CodePairing {
    match pairing.parse::<AnyPairing>() {
        Ok(AnyPairing::Code(pairing)) => pairing,
        other => panic!("a v2 pairing string, not {other:?}"),
    }
}

// Covers: a person links two machines once, with a link code minted on the
// one with a bridge and redeemed on the other, and each then lists the
// other with what a new link may do, both ways: start sessions, up to
// Bypass, in any folder; the one with no bridge is listed without one.
// The string must be a link code naming the daemon its bridge answers as:
// a device's string is refused before anything is sent, a device's code
// is refused by the bridge, and a bridge that answers as another daemon is
// sent nothing more and leaves nothing linked here, as is one naming this
// machine itself, before anything is sent. A link code is refused as a
// device's at `POST /pair`. The token a linked machine reaches the other's
// bridge with is no device's: the bridge does not open its WebSocket to
// it. Linking the two again while they are linked is refused.
// Owner: daemon mesh links, through the bridge's link exchange.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_machines_link_both_ways_once() {
    let machines = Machines::start().await;
    let (here, there) = (machines.here.identity(), machines.there.identity());

    let device_string = machines
        .link(&machines.device_code().await)
        .await
        .unwrap_err();
    let device_code = machines.device_code().await;
    let device_code_as_link = machines
        .link(
            &CodePairing::new(device_code.url, device_code.code, device_code.name)
                .for_link(there.id.clone()),
        )
        .await
        .unwrap_err();
    let link = machines.link_code().await;
    let as_device = machines
        .http
        .post(link.redeem_url())
        .json(&PairRequest::new(&link.code, "Phone"))
        .send()
        .await
        .unwrap()
        .status()
        .as_u16();
    let naming = |pairing: CodePairing, id: &str| {
        CodePairing::new(pairing.url, pairing.code, pairing.name)
            .for_link(DaemonId::new(id).unwrap())
    };
    let named_another = machines
        .link(&naming(machines.link_code().await, ANOTHER_DAEMON))
        .await
        .unwrap_err();
    let named_itself = machines
        .link(&naming(machines.link_code().await, here.id.as_str()))
        .await
        .unwrap_err();
    assert_eq!(
        (
            device_string.code,
            device_code_as_link.code,
            as_device,
            named_another.code,
            named_itself.code,
        ),
        (
            ErrorCode::InvalidParams.code(),
            ErrorCode::LinkFailed.code(),
            403,
            ErrorCode::LinkFailed.code(),
            ErrorCode::InvalidParams.code(),
        )
    );
    assert_eq!(machines.here.list().await, []);

    let linked = machines.link(&machines.link_code().await).await.unwrap();
    let bridge_url = format!("ws://{}/ws", machines.address);
    let expected_there = LinkedMachine::new(
        there.clone(),
        &there.name,
        LinkGrant::default(),
        linked.linked_at,
    )
    .with_url(Some(bridge_url))
    .with_may_there(Some(LinkGrant::default()));
    assert_eq!(at_rest(linked), expected_there);
    let listed_here: Vec<_> = machines
        .here
        .list()
        .await
        .into_iter()
        .map(at_rest)
        .collect();
    assert_eq!(listed_here, [expected_there]);
    let listed_there: Vec<_> = machines
        .there
        .list()
        .await
        .into_iter()
        .map(at_rest)
        .collect();
    let [listed_here] = listed_there.as_slice() else {
        panic!("one linked machine, not {listed_there:?}");
    };
    assert_eq!(
        listed_here,
        &LinkedMachine::new(
            here.clone(),
            &here.name,
            LinkGrant::default(),
            listed_here.linked_at
        )
        .with_may_there(Some(LinkGrant::default()))
    );
    assert_eq!(
        machines
            .link(&machines.link_code().await)
            .await
            .map_err(|error| error.code),
        Err(ErrorCode::LinkFailed.code())
    );
}

// Covers: the machine that keeps a grant lowers it, kept with its folders
// canonical, and reads it back; an agent may read it but not change it,
// nor unlink; a machine not linked is named in the error. Unlinking forgets
// the machine; one unlinked while its daemon was stopped isn't told, so it
// keeps its half, finds its token refused once it starts again and lists
// the other as having unlinked it, and can't link again until it unlinks
// too, after which the two link again.
// Owner: daemon mesh grants and unlink.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_keeping_machine_lowers_a_grant_and_unlinking_revokes() {
    let mut machines = Machines::start().await;
    machines.link(&machines.link_code().await).await.unwrap();
    let here = machines.here.identity();
    let there = &machines.there;
    let lowered = LinkGrant::default()
        .up_to(PermissionMode::AllowEdits)
        .in_folders(vec![there.sandbox.workspace.join(".")]);
    let set = there
        .client
        .request::<MeshGrantSet>(&MeshGrantSetParams::new(&here.name, lowered))
        .await
        .unwrap();
    let kept = LinkGrant::default()
        .up_to(PermissionMode::AllowEdits)
        .in_folders(vec![there.sandbox.workspace.canonicalize().unwrap()]);
    let agent = there.sandbox.connect_as_agent().await;
    let read = agent
        .request::<MeshGrantGet>(&MeshGrantGetParams::new(here.id.to_string()))
        .await
        .unwrap();
    assert_eq!((set.grant, read.grant), (kept.clone(), kept));

    let agent_set = agent
        .request::<MeshGrantSet>(&MeshGrantSetParams::new(&here.name, LinkGrant::default()))
        .await
        .map_err(rpc_error)
        .unwrap_err();
    let agent_unlink = agent
        .request::<MeshUnlink>(&MeshUnlinkParams::new(&here.name))
        .await
        .map_err(rpc_error)
        .unwrap_err();
    let stranger = there
        .client
        .request::<MeshGrantGet>(&MeshGrantGetParams::new("nobody"))
        .await
        .map_err(rpc_error)
        .unwrap_err();
    assert_eq!(
        [agent_set.code, agent_unlink.code, stranger.code],
        [
            ErrorCode::CapabilityRequired.code(),
            ErrorCode::CapabilityRequired.code(),
            ErrorCode::MachineNotLinked.code(),
        ]
    );

    machines.here.stop().await;
    let unlinked_there = machines.there.unlink(&here.name).await;
    let listed = machines.there.list().await;
    machines.here.restart().await;
    let told = machines
        .here
        .wait_for("here refused by there", |machine| {
            matches!(machine.state, LinkState::Unlinked { .. })
        })
        .await;
    let one_side = machines
        .link(&machines.link_code().await)
        .await
        .map_err(|error| error.code);
    let unlinked_here = machines.here.unlink(&told.name).await;
    let both_sides = machines.link(&machines.link_code().await).await;
    assert_eq!(
        (
            unlinked_there,
            listed,
            one_side,
            unlinked_here,
            both_sides.map(|linked| linked.identity.id).ok(),
        ),
        (
            true,
            Vec::new(),
            Err(ErrorCode::LinkFailed.code()),
            true,
            Some(machines.there.identity().id),
        )
    );
}

/// `rho/mesh/grant/update` with params written as JSON, as a client built
/// against another rho-protocol writes them.
struct RawGrantUpdate;

impl Method for RawGrantUpdate {
    const NAME: &'static str = MESH_GRANT_UPDATE;
    type Params = serde_json::Value;
    type Result = MeshGrantResponse;
}

// Covers: `rho/mesh/grant/update` changes only the parts it names. A
// client that knows no `folders`, writing its own JSON, lowers the mode,
// and the folders the grant keeps stay; two updates of different parts
// sent at once on two connections both stick (the lock they apply under
// is `token_store`'s, tested there); a part the daemon does not know is
// refused rather than dropped; and only a person's connection may update,
// naming the machine by id or name.
// Owner: daemon mesh grants.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_grant_update_changes_only_what_it_names() {
    let machines = Machines::start().await;
    machines.link(&machines.link_code().await).await.unwrap();
    let here = machines.here.identity();
    let there = &machines.there;
    let update = |machine: &str| MeshGrantUpdateParams::new(machine);
    let limited = there
        .client
        .request::<MeshGrantUpdate>(&update(here.id.as_str()).with_folders(
            LinkGrantFolders::Only {
                folders: vec![there.sandbox.workspace.join(".")],
            },
        ))
        .await
        .unwrap()
        .grant;
    let older = there
        .client
        .request::<RawGrantUpdate>(&serde_json::json!({
            "machine": here.id,
            "max_permission_mode": "plan",
        }))
        .await
        .unwrap()
        .grant;
    let other = there.sandbox.connect().await;
    let no_sessions = update(&here.name).with_sessions(false);
    let auto = update(&here.name).with_max_permission_mode(PermissionMode::Auto);
    let (no_sessions, auto) = tokio::join!(
        there.client.request::<MeshGrantUpdate>(&no_sessions),
        other.request::<MeshGrantUpdate>(&auto),
    );
    no_sessions.unwrap();
    auto.unwrap();
    let both = there
        .client
        .request::<MeshGrantGet>(&MeshGrantGetParams::new(&here.name))
        .await
        .unwrap()
        .grant;
    let unknown = there
        .client
        .request::<RawGrantUpdate>(&serde_json::json!({
            "machine": here.id,
            "no_network": true,
        }))
        .await
        .map_err(rpc_error)
        .unwrap_err();
    let agent = there
        .sandbox
        .connect_as_agent()
        .await
        .request::<MeshGrantUpdate>(&update(&here.name).with_sessions(true))
        .await
        .map_err(rpc_error)
        .unwrap_err();
    let workspace = vec![there.sandbox.workspace.canonicalize().unwrap()];
    assert_eq!(
        (limited, older, both, [unknown.code, agent.code]),
        (
            LinkGrant::default().in_folders(workspace.clone()),
            LinkGrant::default()
                .up_to(PermissionMode::Plan)
                .in_folders(workspace.clone()),
            LinkGrant::default()
                .without_sessions()
                .up_to(PermissionMode::Auto)
                .in_folders(workspace),
            [
                ErrorCode::InvalidParams.code(),
                ErrorCode::CapabilityRequired.code(),
            ],
        )
    );
}

/// Whether a request succeeded, or the code it was refused with.
fn refused<T>(result: Result<T, rho_protocol::ClientError>) -> Result<(), Option<ErrorCode>> {
    result.map(drop).map_err(|error| error.error_code())
}

/// A new session in `cwd`, with `sandbox`'s environment.
fn new_session(cwd: PathBuf, sandbox: &Sandbox) -> SessionNewParams {
    SessionNewParams {
        cwd,
        environment: sandbox.client_environment(),
        agent: None,
        setup: SessionSetup::default(),
        parent: None,
        grant: None,
        worktree: false,
    }
}

// Covers: once linked, the machine with no bridge reaches the other's with
// the token the link gave it, as a linked machine whatever its hello
// claims: an agent calling session control alone, listed among the
// devices there as a connected peer. A session it starts opens in no more
// permissive a mode than its grant allows, in the grant's folders only. A
// start that asks for a mode opens in it only when it is no more
// permissive than the one the session opens in there, as the linked
// machine changes no mode there: one above the grant's mode, or above
// there's own config mode within it, is refused. A session a person there
// raised above the grant's mode, until lowered, or gave a directory
// outside the folders, is out of its reach. A grant without sessions
// refuses its starts, and unlinking closes its connection.
// Owner: daemon mesh linked-machine access, through the bridge.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_linked_machine_controls_sessions_within_its_grant() {
    let machines = Machines::start().await;
    machines.link(&machines.link_code().await).await.unwrap();
    let (here, there) = (machines.here.identity(), &machines.there);
    let workspace = there.sandbox.workspace.canonicalize().unwrap();
    machines
        .grant(
            LinkGrant::default()
                .up_to(PermissionMode::Plan)
                .in_folders(vec![workspace.clone()]),
        )
        .await;
    let (peer, closed) =
        connect_over_bridge(&machines.address, &machines.here.dial_token(), "victim").await;
    let status = refused(peer.request::<Status>(&StatusParams {}).await);
    let pair = refused(
        peer.request::<DevicePair>(&DevicePairParams::unnamed())
            .await,
    );
    let jobs = refused(peer.request::<JobList>(&JobListParams {}).await);
    let outside = refused(
        peer.request::<SessionNew>(&new_session(std::env::temp_dir(), &there.sandbox))
            .await,
    );
    let asked_above = refused(
        peer.request::<SessionNewQueried>(
            &SessionNewQuery::from(new_session(workspace.clone(), &there.sandbox))
                .permission_mode(PermissionMode::Bypass),
        )
        .await,
    );
    let opened = peer
        .request::<SessionNew>(&new_session(workspace.clone(), &there.sandbox))
        .await
        .unwrap();
    let listed = there
        .client
        .request::<DeviceList>(&DeviceListParams::default())
        .await
        .unwrap();
    let not_for_linked = Err(Some(ErrorCode::NotForLinkedMachines));
    assert_eq!(
        (
            status,
            pair,
            jobs,
            outside,
            asked_above,
            opened.options.permission_mode.current,
        ),
        (
            not_for_linked,
            not_for_linked,
            Ok(()),
            not_for_linked,
            Err(Some(ErrorCode::InvalidParams)),
            PermissionMode::Plan,
        )
    );
    assert_eq!(
        listed
            .devices
            .into_iter()
            .filter(|device| device.kind == Some(DeviceKind::Peer))
            .map(|device| (device.name, device.connected))
            .collect::<Vec<_>>(),
        [(here.name.clone(), true)]
    );

    let set_mode = |session: &SessionId, mode| SessionConfigureParams {
        session: session.clone(),
        change: SessionChange::PermissionMode { mode },
    };
    let configure = |params| async move {
        there
            .client
            .request::<SessionConfigure>(&params)
            .await
            .unwrap();
    };
    configure(set_mode(&opened.session, PermissionMode::Supervised)).await;
    let raised = there.sandbox.prompt(&peer, &opened.session).await;
    configure(set_mode(&opened.session, PermissionMode::Plan)).await;
    let lowered = there.sandbox.prompt(&peer, &opened.session).await;
    // A person's session in the folders, reaching a directory outside them.
    let mut reaching_out = new_session(workspace.clone(), &there.sandbox);
    reaching_out.setup.additional_directories = vec![std::env::temp_dir()];
    let reaching_out = there
        .client
        .request::<SessionNew>(&reaching_out)
        .await
        .unwrap()
        .session;
    configure(set_mode(&reaching_out, PermissionMode::Plan)).await;
    let reaching_out = there.sandbox.prompt(&peer, &reaching_out).await;
    // Under a grant up to Auto, there's sessions open in its config's
    // Supervised.
    there.sandbox.set_permission_mode("supervised");
    machines
        .grant(
            LinkGrant::default()
                .up_to(PermissionMode::Auto)
                .in_folders(vec![workspace.clone()]),
        )
        .await;
    let mut asked = Vec::new();
    for mode in [PermissionMode::AllowEdits, PermissionMode::Plan] {
        let query = SessionNewQuery::from(new_session(workspace.clone(), &there.sandbox))
            .permission_mode(mode);
        asked.push(
            peer.request::<SessionNewQueried>(&query)
                .await
                .map(|opened| opened.options.permission_mode.current)
                .map_err(|error| error.error_code()),
        );
    }
    machines
        .grant(LinkGrant::default().without_sessions())
        .await;
    let without_sessions = refused(
        peer.request::<SessionNew>(&new_session(workspace, &there.sandbox))
            .await,
    );
    assert_eq!(
        (raised, lowered, reaching_out, asked, without_sessions),
        (
            not_for_linked,
            Ok(()),
            not_for_linked,
            vec![
                Err(Some(ErrorCode::InvalidParams)),
                Ok(PermissionMode::Plan)
            ],
            not_for_linked
        )
    );

    assert!(there.unlink(&here.name).await);
    assert_eq!(closed.await.unwrap(), Some(CloseCode::Policy));
}

// Covers: a session a linked machine asked to open in worktrees of its own,
// in a mode it may not open in, is refused only once it opened, and leaves
// none of them, and no job. Otherwise each try leaves a checkout of every
// repository on the other machine. Before that, one that names a repository
// outside the folders its caller reaches there, through a link in one, makes
// none.
// Owner: daemon session open (its worktrees), refused after the open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_mode_leaves_nothing_of_the_session_a_linked_machine_asked_for() {
    let machines = Machines::start().await;
    machines.link(&machines.link_code().await).await.unwrap();
    let there = &machines.there.sandbox;
    there.set_permission_mode("supervised");
    machines
        .grant(LinkGrant::default().up_to(PermissionMode::Auto))
        .await;
    let workspace = there.workspace.canonicalize().unwrap();
    let repositories = ["api", "web"].map(|name| workspace.join(name));
    for repository in &repositories {
        std::fs::create_dir(repository).unwrap();
        init_repo(repository);
    }
    let (peer, _closed) =
        connect_over_bridge(&machines.address, &machines.here.dial_token(), "peer").await;
    let mut params = new_session(workspace, there);
    params.worktree = true;
    let mut query = SessionNewQuery::from(params).permission_mode(PermissionMode::AllowEdits);
    query.worktree_repos = vec!["api".to_owned(), "web".to_owned()];

    let link = repositories[0].join("web");
    std::os::unix::fs::symlink(&repositories[1], &link).unwrap();
    let mut outside = query.clone();
    outside.params.cwd = repositories[0].clone();
    outside.params.grant = Some(rho_protocol::SessionGrant {
        depth: 1,
        access: rho_protocol::GrantAccess::Write,
        workspaces: rho_protocol::GrantWorkspaces::Only(vec![repositories[0].clone()]),
        origin: None,
        max_permission_mode: None,
    });
    outside.worktree_repos = vec![link.to_str().unwrap().to_owned()];

    let outside = refused(peer.request::<SessionNewQueried>(&outside).await);
    let before = there.isolated.rho_home().join("worktrees").exists();
    let asked = refused(peer.request::<SessionNewQueried>(&query).await);

    // The root is there only once a worktree was made in it.
    let home = there.isolated.rho_home();
    let left = ["worktrees", "daemon/jobs"].map(|folder| {
        std::fs::read_dir(home.join(folder))
            .map(Iterator::count)
            .ok()
    });
    let branches = repositories.map(|at| git(&at, &["branch", "--format=%(refname:short)"]));
    assert_eq!(
        (outside, before, asked, left, branches),
        (
            Err(Some(ErrorCode::InvalidParams)),
            false,
            Err(Some(ErrorCode::InvalidParams)),
            [Some(0), Some(0)],
            ["main", "main"].map(str::to_owned)
        ),
        "log:\n{}",
        there.isolated.daemon_log()
    );
}

// Covers: once linked, the machine that knows the other's bridge dials it
// and keeps one link up, over which each machine times a ping on its own
// connection to the other: `here` on the bridge's `/ws` it opened, and
// `there`, which can't dial `here`, on the reverse channel `here` opened
// at its `/peer`. Each lists the other online, saying who opened it. A
// grant `there` lowers reaches `here`'s mirror over `there`'s connection.
// When `here`'s daemon stops, it says goodbye first, which `there` answers
// in time, and `there` lists it stopped rather than unreachable; once it
// starts again, it dials, and the two are online again. When it dies
// without a word, `there` lists it unreachable. Neither daemon checks a
// goodbye ([`AwayCheck::Never`]), so a check never races the stop.
// Owner: daemon mesh link supervisor, through two real daemons and a
// bridge.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_is_kept_up_both_ways_and_dialed_again() {
    let mut machines = Machines::start().await;
    machines.link(&machines.link_code().await).await.unwrap();
    let on_here = machines.here.wait_for("here online", online).await;
    let on_there = machines.there.wait_for("there online", online).await;
    assert_eq!(
        (on_here.opened_by, on_there.opened_by),
        (Some(LinkOpener::ThisMachine), Some(LinkOpener::Peer))
    );

    let lowered = LinkGrant::default().up_to(PermissionMode::AllowEdits);
    machines.grant(lowered.clone()).await;
    let mirrored = machines
        .here
        .wait_for("here's mirror of the lowered grant", |machine| {
            machine.may_there.as_ref() == Some(&lowered)
        })
        .await;
    assert!(mirrored.may_there_reported_at >= Some(mirrored.linked_at));

    machines.here.stop().await;
    machines
        .there
        .wait_for("here stopped", |machine| {
            matches!(
                machine.state,
                LinkState::Asleep {
                    reason: AwayReason::Stopping,
                    ..
                }
            )
        })
        .await;
    assert_eq!(
        machines.here.goodbye(),
        [
            format!("{:?}", [&on_here.name]),
            "[]".to_owned(),
            "[]".to_owned()
        ]
    );
    machines.here.restart().await;
    machines.here.wait_for("here online again", online).await;
    machines.there.wait_for("there online again", online).await;

    // A daemon that dies says nothing: the goodbye before the restart is
    // forgotten with the connection it came on.
    let pid = machines
        .here
        .client
        .request::<Status>(&StatusParams {})
        .await
        .unwrap()
        .pid;
    super::kill(pid);
    machines
        .there
        .wait_for("here unreachable", |machine| {
            matches!(machine.state, LinkState::Unreachable { .. })
        })
        .await;
}

// Covers: when `here` says it is going to sleep, `there` lists it asleep at
// once, though their connection is still up, and online again once `here`
// still answers on it, as after a goodbye that reached `there` late, over
// another connection than theirs. `there` asks at once
// ([`AwayCheck::AtOnce`]), and the relay holds its ping back until the
// test has read the goodbye's mark, so that read can't race the check.
// Owner: daemon mesh link supervisor, through two real daemons and a
// bridge.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goodbye_shows_asleep_until_the_machine_still_answers() {
    let machines = Machines::start_checking(AwayCheck::AtOnce).await;
    let relay = Relay::to(&machines.address).await;
    machines.link_through(&relay).await;
    machines.here.wait_for("here online", online).await;
    machines.there.wait_for("there online", online).await;

    relay.set(Flow::Hold);
    // As `here`'s daemon does once its machine is about to sleep, over a
    // second connection with its link's token, which `there` takes as
    // `here`'s, as it is.
    let (as_here, _) =
        connect_over_bridge(&machines.address, &machines.here.dial_token(), "here").await;
    as_here
        .request::<MeshAway>(&MeshAwayParams::new(AwayReason::Sleep))
        .await
        .unwrap();
    let [going] = machines.there.list().await.try_into().unwrap();
    relay.set(Flow::Pass);
    assert!(
        matches!(
            going.state,
            LinkState::Asleep {
                reason: AwayReason::Sleep,
                ..
            }
        ),
        "{going:?}"
    );
    machines
        .there
        .wait_for(
            "here online again after a goodbye it did not follow",
            online,
        )
        .await;
}

// Covers: a goodbye whose answer is lost, as to a network that went down
// as the machine went to sleep just after the goodbye left, is logged as
// unanswered by that machine, not as unheard, and the far machine, which
// heard it, lists the machine stopped.
// Owner: daemon mesh link supervisor, through two real daemons and a
// bridge.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goodbye_whose_answer_is_lost_is_logged_unanswered() {
    let machines = Machines::start().await;
    let relay = Relay::to(&machines.address).await;
    machines.link_through(&relay).await;
    let on_here = machines.here.wait_for("here online", online).await;
    machines.there.wait_for("there online", online).await;

    relay.set(Flow::Drop);
    machines.here.stop().await;
    machines
        .there
        .wait_for("here stopped", |machine| {
            matches!(
                machine.state,
                LinkState::Asleep {
                    reason: AwayReason::Stopping,
                    ..
                }
            )
        })
        .await;
    assert_eq!(
        machines.here.goodbye(),
        [
            "[]".to_owned(),
            "[]".to_owned(),
            format!("{:?}", [&on_here.name])
        ]
    );
}
