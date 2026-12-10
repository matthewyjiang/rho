//! Revoking a device everywhere (`rho/device/revoke_everywhere`,
//! `rho/device/revokes`, `rho/mesh/device/revoke`), through two real
//! daemons in sandboxed homes, each with a real `rho daemon serve --http`
//! on loopback: a client paired with both is revoked on the machine asked
//! at once, and on the other once it is back, which the first lists as
//! pending until then; one unlinked before it answered stays listed until
//! a person dismisses it; one revoked while the bridge is stopped stays
//! revoked once it is back; a code vouched for it before pairs it no more.

use pretty_assertions::assert_eq;

use rho_protocol::{
    methods::{
        DeviceList, DevicePair, DeviceRevokeEverywhere, DeviceRevokes, DeviceRevokesDismiss,
        DeviceVouch, MeshLink, MeshLinkCode, MeshList, MeshUnlink,
    },
    AnyPairing, AwayReason, Client, ClientError, CodePairing, DaemonId, DaemonIdentity,
    DeviceClientId, DeviceListParams, DevicePairParams, DeviceRevokeEverywhereParams,
    DeviceRevokesDismissParams, DeviceRevokesParams, DeviceVouchParams, LinkState, LinkedMachine,
    MeshLinkCodeParams, MeshLinkParams, MeshListParams, MeshUnlinkParams, PairRequest,
    PairResponse, PendingRevoke, PendingRevokeState, VouchRefusal, VouchedPairing,
};

use super::{
    devices::{connect_over_bridge, serve_bridge, serve_bridge_at},
    sessions::Sandbox,
};

/// One machine: a daemon with a frontend connected directly, as over ssh,
/// and a bridge on loopback, which outlives a stop of the daemon.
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
        let client = Self::start_daemon(&sandbox).await;
        let (bridge, address) = serve_bridge(&sandbox).await;
        Self {
            sandbox,
            client,
            address,
            bridge,
        }
    }

    /// Starts `sandbox`'s daemon, which never checks a goodbye, so a
    /// machine that stopped stays asleep until it is back.
    async fn start_daemon(sandbox: &Sandbox) -> Client {
        let mut daemon = sandbox.rho("fixed");
        daemon.env("RHO_TEST_AWAY_CHECK", "never");
        sandbox.spawn_daemon(daemon, &[]).await.1
    }

    /// Stops its daemon, as `rho daemon stop` does; its bridge stays up.
    async fn stop(&self) {
        let stopped = tokio::process::Command::from(self.sandbox.rho("fixed"))
            .args(["daemon", "stop"])
            .status()
            .await
            .unwrap();
        assert!(stopped.success(), "rho daemon stop");
    }

    /// Starts its daemon again, once it stopped.
    async fn restart(&mut self) {
        self.client = Self::start_daemon(&self.sandbox).await;
    }

    /// Stops its bridge; its daemon stays up.
    async fn stop_bridge(&mut self) {
        self.bridge.kill().await.unwrap();
    }

    /// Starts its bridge again where it listened, once it stopped.
    async fn start_bridge(&mut self) {
        (self.bridge, self.address) = serve_bridge_at(&self.sandbox, &self.address).await;
    }

    fn identity(&self) -> DaemonIdentity {
        self.client
            .daemon_identity()
            .expect("the daemon names itself")
            .clone()
    }

    /// Waits until the machine lists linked machine `machine` as `ready`
    /// says, and answers it as listed.
    async fn wait_for(
        &self,
        what: &str,
        machine: &DaemonId,
        ready: impl Fn(&LinkedMachine) -> bool,
    ) -> LinkedMachine {
        self.sandbox
            .poll_until(what, async || {
                let listed = self
                    .client
                    .request::<MeshList>(&MeshListParams::default())
                    .await
                    .unwrap();
                listed
                    .machines
                    .into_iter()
                    .find(|listed| listed.identity.id == *machine && ready(listed))
            })
            .await
    }

    async fn revokes(&self) -> Vec<PendingRevoke> {
        self.client
            .request::<DeviceRevokes>(&DeviceRevokesParams::default())
            .await
            .unwrap()
            .revokes
    }

    /// Waits until the revokes it lists are as `ready` says.
    async fn wait_for_revokes(
        &self,
        what: &str,
        ready: impl Fn(&[PendingRevoke]) -> bool,
    ) -> Vec<PendingRevoke> {
        self.sandbox
            .poll_until(what, async || {
                let revokes = self.revokes().await;
                ready(&revokes).then_some(revokes)
            })
            .await
    }

    /// A fresh device pairing string from its frontend.
    async fn device_code(&self) -> CodePairing {
        let paired = self
            .client
            .request::<DevicePair>(&DevicePairParams::unnamed())
            .await
            .unwrap();
        code_pairing(&paired.pairing)
    }
}

/// A client: its id, and how it reaches bridges.
struct App {
    id: DeviceClientId,
    http: reqwest::Client,
}

impl App {
    fn new(id: &str) -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        Self {
            id: DeviceClientId::new(id).unwrap(),
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
        }
    }

    /// Redeems `pairing`, sending this client's id: its token and name.
    async fn pair(&self, pairing: &CodePairing) -> PairResponse {
        self.redeem(pairing).await.json().await.unwrap()
    }

    /// What the bridge answers as it redeems `pairing` for this client.
    async fn redeem(&self, pairing: &CodePairing) -> reqwest::Response {
        self.http
            .post(pairing.redeem_url())
            .json(&PairRequest::new(&pairing.code, "Phone").with_client_id(self.id.clone()))
            .send()
            .await
            .unwrap()
    }

    /// What `address`'s bridge answers a WebSocket upgrade sent with
    /// `token`: `401` once the token is no device's.
    async fn upgrade(&self, address: &str, token: &str) -> u16 {
        self.http
            .get(format!("http://{address}/ws"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    }

    fn revoke(&self) -> DeviceRevokeEverywhereParams {
        DeviceRevokeEverywhereParams::new(self.id.clone())
    }
}

fn code_pairing(pairing: &str) -> CodePairing {
    match pairing.parse::<AnyPairing>() {
        Ok(AnyPairing::Code(pairing)) => pairing,
        other => panic!("a v2 pairing string, not {other:?}"),
    }
}

/// Two linked machines, `a` and `b`, each with a bridge, once each lists
/// the other online.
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
    a.wait_for("b online", &b.identity().id, online).await;
    b.wait_for("a online", &a.identity().id, online).await;
    (a, b)
}

/// What `app`, connected to `a` as `app_on_a`, gets as it asks `a` to
/// vouch for it to `machine`: asked again while the two machines are not
/// connected though linked, as a client does, since a pair just linked
/// may still close a second connection after each listed the other
/// online, likely one both dialed at once, and the link may be listed
/// online as the connection the vouch went over closes.
async fn vouch(
    a: &Machine,
    app_on_a: &Client,
    machine: &DaemonIdentity,
    app: &App,
) -> VouchedPairing {
    let params = DeviceVouchParams::new(machine.id.as_str(), app.id.clone());
    a.sandbox
        .poll_until("a to vouch for the device", async || {
            match app_on_a.request::<DeviceVouch>(&params).await {
                Ok(vouched) => Some(vouched),
                Err(ClientError::Rpc { error, .. })
                    if matches!(
                        VouchRefusal::of(&error),
                        Some(VouchRefusal::Unavailable {
                            state: LinkState::Online { .. }
                                | LinkState::Connecting
                                | LinkState::Unreachable { .. },
                        })
                    ) =>
                {
                    // Shown should the wait run out.
                    eprintln!("asking a to vouch again: {error}");
                    None
                }
                Err(error) => panic!(
                    "vouching failed: {error} ({:?})",
                    match &error {
                        ClientError::Rpc { error, .. } => VouchRefusal::of(error),
                        _ => None,
                    }
                ),
            }
        })
        .await
}

fn online(machine: &LinkedMachine) -> bool {
    matches!(machine.state, LinkState::Online { .. })
}

fn stopped(machine: &LinkedMachine) -> bool {
    matches!(
        machine.state,
        LinkState::Asleep {
            reason: AwayReason::Stopping,
            ..
        }
    )
}

/// What a pending revoke says, without when, which is the clock's: the
/// client, its device here, and each machine it is pending on, with how.
fn pending(
    revoke: &PendingRevoke,
) -> (
    DeviceClientId,
    Option<String>,
    Vec<(DaemonIdentity, &'static str)>,
) {
    let pending_on = revoke
        .pending_on
        .iter()
        .map(|on| {
            let state = match &on.state {
                PendingRevokeState::Waiting {
                    link:
                        LinkState::Asleep {
                            reason: AwayReason::Stopping,
                            ..
                        },
                } => "waits, stopped",
                PendingRevokeState::Unlinked { .. } => "unlinked",
                _ => "other",
            };
            (on.machine.clone(), state)
        })
        .collect();
    (revoke.client_id.clone(), revoke.device.clone(), pending_on)
}

// Covers: a client paired with A by a person and with B through A's vouch
// is listed on A as also on B. Revoking it everywhere on A while B is
// stopped revokes its token on A at once, and A lists the revoke pending
// on B, stopped; once B is back, A sends it, B revokes the client's token
// there, and A lists nothing pending.
// Owner: daemon mesh revoke, through both bridges.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_revoked_everywhere_is_revoked_on_a_stopped_machine_once_it_is_back() {
    let (a, mut b) = linked().await;
    let b_id = b.identity();
    let app = App::new("phone-app");
    let on_a = app.pair(&a.device_code().await).await;
    let (app_on_a, _) = connect_over_bridge(&a.address, &on_a.token, "").await;
    let vouched = vouch(&a, &app_on_a, &b_id, &app).await;
    let on_b = app.pair(&code_pairing(&vouched.pairing)).await;
    let before = [
        app.upgrade(&a.address, &on_a.token).await,
        app.upgrade(&b.address, &on_b.token).await,
    ];
    let also_on = a
        .client
        .request::<DeviceList>(&DeviceListParams::default())
        .await
        .unwrap()
        .devices
        .into_iter()
        .find(|device| device.name == on_a.name)
        .expect("a lists the device")
        .also_on;

    b.stop().await;
    let b_on_a = a.wait_for("b stopped", &b_id.id, stopped).await;
    let revoked = a
        .client
        .request::<DeviceRevokeEverywhere>(&app.revoke())
        .await
        .unwrap();
    let at_a = app.upgrade(&a.address, &on_a.token).await;
    let waiting: Vec<_> = a.revokes().await.iter().map(pending).collect();

    b.restart().await;
    let cleared = a
        .wait_for_revokes("b to revoke the device", <[PendingRevoke]>::is_empty)
        .await;
    let at_b = app.upgrade(&b.address, &on_b.token).await;
    let b_as_a_calls_it = DaemonIdentity::new(b_id.id.clone(), b_on_a.name);
    assert_eq!(
        (
            before.map(|status| status == 401),
            also_on,
            revoked.revoked,
            revoked.machines,
            at_a,
            waiting,
            cleared,
            at_b,
        ),
        (
            [false, false],
            vec![b_id.id.clone()],
            vec![on_a.name.clone()],
            vec![b_as_a_calls_it.clone()],
            401,
            vec![(
                app.id.clone(),
                Some(on_a.name),
                vec![(b_as_a_calls_it, "waits, stopped")]
            )],
            vec![],
            401,
        )
    );
}

// Covers: a revoke owed to a machine that is unlinked before it answered
// is never dropped: A lists it unlinked, not pending, until a person
// dismisses it, and a dismiss while it is still owed changes nothing.
// Owner: daemon mesh revoke.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revoke_owed_to_a_machine_unlinked_before_it_answered_stays_until_dismissed() {
    let (a, b) = linked().await;
    let b_id = b.identity();
    let app = App::new("phone-app");
    let on_a = app.pair(&a.device_code().await).await;
    b.stop().await;
    let b_on_a = a.wait_for("b stopped", &b_id.id, stopped).await;
    a.client
        .request::<DeviceRevokeEverywhere>(&app.revoke())
        .await
        .unwrap();
    let dismiss = DeviceRevokesDismissParams::new(app.id.clone(), b_id.id.clone());
    let dismissed_while_owed = a
        .client
        .request::<DeviceRevokesDismiss>(&dismiss)
        .await
        .unwrap()
        .dismissed;

    let unlinked = a
        .client
        .request::<MeshUnlink>(&MeshUnlinkParams::new(b_on_a.name.as_str()))
        .await
        .unwrap()
        .unlinked;
    let stranded: Vec<_> = a
        .wait_for_revokes("the revoke marked unlinked", |revokes| {
            revokes
                .iter()
                .flat_map(|revoke| &revoke.pending_on)
                .all(|on| matches!(on.state, PendingRevokeState::Unlinked { .. }))
        })
        .await
        .iter()
        .map(pending)
        .collect();
    let dismissed = a
        .client
        .request::<DeviceRevokesDismiss>(&dismiss)
        .await
        .unwrap()
        .dismissed;
    assert_eq!(
        (
            dismissed_while_owed,
            unlinked,
            stranded,
            dismissed,
            a.revokes().await
        ),
        (
            false,
            true,
            vec![(
                app.id.clone(),
                Some(on_a.name),
                vec![(DaemonIdentity::new(b_id.id, b_on_a.name), "unlinked")]
            )],
            true,
            vec![]
        )
    );
}

// Covers: revoking a device everywhere while this machine's bridge is
// stopped revokes it in the store that bridge read its tokens from, so
// the device's token is refused once the bridge is back.
// Owner: daemon mesh revoke, through the bridge's store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_revoked_everywhere_while_the_bridge_is_stopped_stays_revoked() {
    let mut a = Machine::start().await;
    let app = App::new("phone-app");
    let on_a = app.pair(&a.device_code().await).await;
    a.stop_bridge().await;
    let revoked = a
        .client
        .request::<DeviceRevokeEverywhere>(&app.revoke())
        .await
        .unwrap()
        .revoked;
    a.start_bridge().await;
    assert_eq!(
        (revoked, app.upgrade(&a.address, &on_a.token).await),
        (vec![on_a.name], 401)
    );
}

// Covers: a code a machine vouched for a client to another, not yet
// redeemed, pairs the device there neither as vouched nor as a device
// paired directly once the client is revoked everywhere.
// Owner: daemon mesh revoke, through the other machine's bridge.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_code_vouched_before_a_revoke_everywhere_pairs_the_device_no_more() {
    let (a, b) = linked().await;
    let app = App::new("phone-app");
    let on_a = app.pair(&a.device_code().await).await;
    let (app_on_a, _) = connect_over_bridge(&a.address, &on_a.token, "").await;
    let vouched = vouch(&a, &app_on_a, &b.identity(), &app).await;
    a.client
        .request::<DeviceRevokeEverywhere>(&app.revoke())
        .await
        .unwrap();
    a.wait_for_revokes("b to revoke the device", <[PendingRevoke]>::is_empty)
        .await;

    let redeemed = app.redeem(&code_pairing(&vouched.pairing)).await;
    assert_eq!(redeemed.status().as_u16(), 403);
}
