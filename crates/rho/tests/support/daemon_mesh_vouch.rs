//! Vouching for a device across a link (`rho/device/vouch`,
//! `rho/mesh/device/mint`), through two real daemons in sandboxed homes,
//! each with a real `rho daemon serve --http` on loopback: a client paired
//! with one machine pairs with the other through it, redeeming the other's
//! code at the other's bridge itself, and each rule a vouch is held to
//! refuses it with its typed reason.

use pretty_assertions::assert_eq;

use rho_protocol::{
    methods::{
        DaemonNetworkApply, DeviceList, DevicePair, DeviceVouch, MeshAcceptVouched, MeshDeviceMint,
        MeshGrantUpdate, MeshLink, MeshLinkCode, MeshList,
    },
    AnyPairing, Client, CodePairing, DaemonIdentity, DaemonNetworkApplyParams, DeviceClientId,
    DeviceListParams, DevicePairParams, DeviceVouchParams, ErrorCode, LinkedMachine,
    MeshAcceptVouchedParams, MeshDeviceMintParams, MeshGrantUpdateParams, MeshLinkCodeParams,
    MeshLinkParams, MeshListParams, PairRequest, PairResponse, PermissionMode, VouchRefusal,
};
use rho_providers::credentials::{CredentialStore, FileCredentialStore};

use super::{
    auth::rpc_error,
    devices::{connect_over_bridge, serve_bridge},
    sessions::Sandbox,
};

/// One machine: a daemon with a frontend connected directly, as over ssh,
/// and a bridge on loopback.
struct Machine {
    sandbox: Sandbox,
    client: Client,
    /// Where its bridge listens.
    address: String,
    bridge: tokio::process::Child,
}

impl Machine {
    async fn start() -> Self {
        let sandbox = Sandbox::new();
        let client = sandbox.start_daemon("fixed").await;
        let (bridge, address) = serve_bridge(&sandbox).await;
        Self {
            sandbox,
            client,
            address,
            bridge,
        }
    }

    fn identity(&self) -> DaemonIdentity {
        self.client
            .daemon_identity()
            .expect("the daemon names itself")
            .clone()
    }

    /// Waits until the machine lists `machine` online and reporting what
    /// `vouch_accepted` says.
    async fn wait_for_vouches(&self, machine: &DaemonIdentity, vouch_accepted: bool) {
        self.sandbox
            .poll_until("the linked machine to report its vouches", async || {
                let listed = self
                    .client
                    .request::<MeshList>(&MeshListParams::default())
                    .await
                    .unwrap();
                listed.machines.into_iter().find(|listed: &LinkedMachine| {
                    listed.identity.id == machine.id
                        && listed.vouch_accepted == Some(vouch_accepted)
                })
            })
            .await;
    }

    /// How many pairing codes the machine keeps unredeemed.
    fn codes_kept(&self) -> usize {
        let store = FileCredentialStore::with_rho_home(self.sandbox.isolated.rho_home()).unwrap();
        store
            .get_secret_fresh("daemon-pairing-codes")
            .unwrap()
            .map_or(0, |codes| {
                let codes: serde_json::Value = serde_json::from_str(&codes).unwrap();
                codes["codes"].as_array().map_or(0, Vec::len)
            })
    }
}

/// A client: its id, and how it reaches bridges.
struct App {
    id: DeviceClientId,
    http: reqwest::Client,
}

impl App {
    fn new(id: &str) -> Self {
        rho_providers::ensure_rustls_ring_provider();
        Self {
            id: DeviceClientId::new(id).unwrap(),
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
        }
    }

    /// Redeems `pairing`, sending this client's id: the bridge's answer.
    async fn redeem(&self, pairing: &CodePairing) -> reqwest::Response {
        self.http
            .post(pairing.redeem_url())
            .json(&PairRequest::new(&pairing.code, "Laptop").with_client_id(self.id.clone()))
            .send()
            .await
            .unwrap()
    }

    /// Pairs with `machine` by `pairing` and connects through its bridge:
    /// the connection, and the device's name there.
    async fn pair(&self, machine: &Machine, pairing: &CodePairing) -> (Client, String) {
        let paired: PairResponse = self.redeem(pairing).await.json().await.unwrap();
        let (client, _) = connect_over_bridge(&machine.address, &paired.token, "").await;
        (client, paired.name)
    }

    /// Vouching for this client to `machine`.
    fn vouch(&self, machine: &DaemonIdentity) -> DeviceVouchParams {
        DeviceVouchParams::new(machine.id.as_str(), self.id.clone())
    }
}

fn code_pairing(pairing: &str) -> CodePairing {
    match pairing.parse::<AnyPairing>() {
        Ok(AnyPairing::Code(pairing)) => pairing,
        other => panic!("a v2 pairing string, not {other:?}"),
    }
}

/// Two linked machines, `a` and `b`, each with a bridge, once each lists
/// the other online and taking its vouches.
async fn linked() -> (Machine, Machine) {
    let (a, b) = tokio::join!(Machine::start(), Machine::start());
    let code = b
        .client
        .request::<MeshLinkCode>(&MeshLinkCodeParams::default())
        .await
        .unwrap();
    a.client
        .request::<MeshLink>(&MeshLinkParams::new(code.pairing))
        .await
        .unwrap();
    a.wait_for_vouches(&b.identity(), true).await;
    b.wait_for_vouches(&a.identity(), true).await;
    (a, b)
}

/// The reason a refused request gives, if it is a vouch's.
fn refusal<T>(result: Result<T, rho_protocol::ClientError>) -> Option<VouchRefusal> {
    VouchRefusal::of(&rpc_error(result.err()?))
}

// Covers: a client paired with machine A by a person, sending its id,
// asks A to vouch for it to linked machine B, and gets B's own pairing
// string, naming B and its bridge, which it redeems at B's bridge itself
// for a token that opens B; B lists the device as vouched for by A, with
// the client's id. The code pairs once, and only that client: another
// client, or one sending no id, redeeming one is refused, spending it. A device vouched for to B is not
// vouched for by B, back to A or anywhere: vouches never chain.
// Owner: daemon mesh vouching, through both bridges.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_paired_with_one_machine_pairs_with_a_linked_one_through_it() {
    let (a, b) = linked().await;
    let app = App::new("laptop-ui");
    let at_a = a
        .client
        .request::<DevicePair>(&DevicePairParams::unnamed())
        .await
        .unwrap();
    let (on_a, _) = app.pair(&a, &code_pairing(&at_a.pairing)).await;
    let vouch = async || {
        on_a.request::<DeviceVouch>(&app.vouch(&b.identity()))
            .await
            .unwrap()
    };

    let taken_by_another = App::new("another-ui")
        .redeem(&code_pairing(&vouch().await.pairing))
        .await
        .status()
        .as_u16();
    let unnamed = code_pairing(&vouch().await.pairing);
    let taken_without_id = app
        .http
        .post(unnamed.redeem_url())
        .json(&PairRequest::new(&unnamed.code, "Laptop"))
        .send()
        .await
        .unwrap()
        .status()
        .as_u16();
    let vouched = vouch().await;
    let pairing = code_pairing(&vouched.pairing);
    let (on_b, name_on_b) = app.pair(&b, &pairing).await;
    let again = app.redeem(&pairing).await.status().as_u16();
    let listed_on_b = on_b
        .request::<DeviceList>(&DeviceListParams::default())
        .await
        .unwrap();
    let device_on_b = listed_on_b
        .devices
        .iter()
        .find(|device| device.name == name_on_b)
        .expect("b lists the vouched device");
    let back_to_a = on_b.request::<DeviceVouch>(&app.vouch(&a.identity())).await;
    assert_eq!(
        (
            taken_by_another,
            taken_without_id,
            vouched.machine,
            pairing.url.to_string(),
            again,
            listed_on_b.this_device,
            device_on_b.client_id.clone(),
            device_on_b.vouched_by.clone(),
            refusal(back_to_a),
        ),
        (
            403,
            403,
            b.identity(),
            format!("ws://{}/ws", b.address),
            403,
            Some(name_on_b),
            Some(app.id.clone()),
            Some(a.identity().id),
            Some(VouchRefusal::VouchedDevice {
                vouched_by: a.identity().id
            }),
        )
    );
}

// Covers: while machine A isn't accepting connections, or accepts them only
// on loopback, as for an MCP client there, an app on A's socket gets no
// code, and B isn't asked to mint one.
// Owner: daemon mesh vouching, before the linked machine mints.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_socket_vouch_requires_a_machine_others_reach_before_minting() {
    let (mut a, b) = linked().await;
    a.bridge.kill().await.unwrap();
    let app = App::new("laptop-ui");
    let vouch = async || {
        a.client
            .request::<DeviceVouch>(&app.vouch(&b.identity()))
            .await
            .unwrap_err()
    };
    let not_running = vouch().await.error_code();
    std::fs::write(
        a.sandbox.isolated.rho_home().join("daemon/network.json"),
        r#"{"version": 2, "addresses": [{"address": "127.0.0.1:0", "serves": "both"}]}"#,
    )
    .unwrap();
    let network = a
        .client
        .request::<DaemonNetworkApply>(&DaemonNetworkApplyParams::default())
        .await
        .unwrap()
        .network;
    assert!(network.addresses[0].listening, "{network:?}");
    let on_loopback = refusal(Err::<(), _>(vouch().await));
    assert_eq!(
        (not_running, on_loopback, b.codes_kept()),
        (
            Some(ErrorCode::BridgeNotSetUp),
            Some(VouchRefusal::NotReachable),
            0
        )
    );
}

// Covers: each rule a vouch is held to refuses it with its typed reason,
// and the machine vouched to mints nothing for a refused one: a client id
// no device paired with A sent, through A's bridge; for the same id on
// A's socket, B's setting turned off, which only a
// person may do and A then lists; B's grant to A lowered, which A then
// lists; and a mint asked of B by a connection other than a linked
// machine's own, as one forwarded would be. Turning the setting back on
// and the grant back up lets the vouch through again, and a code minted
// then pairs nothing once B turns the setting off before it is redeemed.
// Owner: daemon mesh vouching rules.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_vouch_is_refused_as_each_rule_says() {
    let (a, b) = linked().await;
    let (a_id, b_id) = (a.identity(), b.identity());
    let app = App::new("laptop-ui");
    let at_a = a
        .client
        .request::<DevicePair>(&DevicePairParams::unnamed())
        .await
        .unwrap();
    let (on_a, _) = app.pair(&a, &code_pairing(&at_a.pairing)).await;
    let stranger = App::new("stranger");
    let unknown = on_a.request::<DeviceVouch>(&stranger.vouch(&b_id)).await;

    let agent_off = b
        .sandbox
        .connect_as_agent()
        .await
        .request::<MeshAcceptVouched>(&MeshAcceptVouchedParams::new(false))
        .await
        .map_err(rpc_error)
        .unwrap_err()
        .code;
    b.client
        .request::<MeshAcceptVouched>(&MeshAcceptVouchedParams::new(false))
        .await
        .unwrap();
    a.wait_for_vouches(&b_id, false).await;
    let setting_off = a
        .client
        .request::<DeviceVouch>(&stranger.vouch(&b_id))
        .await;
    b.client
        .request::<MeshAcceptVouched>(&MeshAcceptVouchedParams::new(true))
        .await
        .unwrap();
    a.wait_for_vouches(&b_id, true).await;

    let lower =
        MeshGrantUpdateParams::new(a_id.id.as_str()).with_max_permission_mode(PermissionMode::Auto);
    b.client.request::<MeshGrantUpdate>(&lower).await.unwrap();
    a.wait_for_vouches(&b_id, false).await;
    let lowered = a
        .client
        .request::<DeviceVouch>(&stranger.vouch(&b_id))
        .await;

    let forwarded = b
        .client
        .request::<MeshDeviceMint>(&MeshDeviceMintParams::new(app.id.clone(), "Laptop"))
        .await;
    let minted_for_none = b.codes_kept();

    let raise = MeshGrantUpdateParams::new(a_id.id.as_str())
        .with_max_permission_mode(PermissionMode::Bypass);
    b.client.request::<MeshGrantUpdate>(&raise).await.unwrap();
    a.wait_for_vouches(&b_id, true).await;
    let through = a
        .client
        .request::<DeviceVouch>(&stranger.vouch(&b_id))
        .await
        .unwrap();
    b.client
        .request::<MeshAcceptVouched>(&MeshAcceptVouchedParams::new(false))
        .await
        .unwrap();
    let withdrawn = stranger
        .redeem(&code_pairing(&through.pairing))
        .await
        .status()
        .as_u16();
    assert_eq!(
        (
            refusal(unknown),
            agent_off,
            refusal(setting_off),
            refusal(lowered),
            refusal(forwarded),
            minted_for_none,
            through.machine,
            withdrawn,
        ),
        (
            Some(VouchRefusal::UnknownClient),
            ErrorCode::CapabilityRequired.code(),
            Some(VouchRefusal::NotAccepted),
            Some(VouchRefusal::GrantLowered),
            Some(VouchRefusal::NotALink),
            0,
            b_id,
            403,
        )
    );
}
