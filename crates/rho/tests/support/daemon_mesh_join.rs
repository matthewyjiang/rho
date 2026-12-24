//! Linking a new machine with every machine one is linked with
//! (`rho/mesh/link_all`, `rho/mesh/vouch_link`, `rho/mesh/link/mint`), and
//! removing a machine from every machine (`rho/mesh/remove_everywhere`,
//! `rho/mesh/unlink_peer`), through four real daemons in sandboxed homes,
//! each with a real `rho daemon serve --http` on loopback: the new machine
//! redeems each machine's link code at that machine's bridge itself.

use pretty_assertions::assert_eq;

use rho_protocol::{
    methods::{
        MeshGrantUpdate, MeshLink, MeshLinkAll, MeshLinkCode, MeshLinkMint, MeshList,
        MeshRemoveEverywhere, MeshRename,
    },
    Client, DaemonId, DaemonIdentity, JoinOutcome, JoinedMachine, LinkGrant, LinkState,
    LinkedMachine, MeshGrantUpdateParams, MeshLinkAllParams, MeshLinkCodeParams,
    MeshLinkMintParams, MeshLinkParams, MeshListParams, MeshListResponse,
    MeshRemoveEverywhereParams, MeshRemoveEverywhereResponse, MeshRenameParams, PendingRemoval,
    PermissionMode, VouchRefusal,
};
use rho_providers::credentials::{CredentialStore, FileCredentialStore};

use super::{
    auth::rpc_error,
    devices::{serve_bridge_at, serve_restartable_bridge},
    serve_http::HeldAddress,
    sessions::Sandbox,
};

/// One machine: a daemon with a frontend connected directly, as over ssh,
/// and, once it serves one, a bridge on loopback, which outlives a stop of
/// the daemon.
pub(super) struct Machine {
    pub(super) sandbox: Sandbox,
    pub(super) client: Client,
    bridge: Option<tokio::process::Child>,
    /// Where its bridge listens, once it served one; given up last.
    address: Option<HeldAddress>,
}

impl Machine {
    /// A machine with no bridge yet. It has a name of its own: the host's,
    /// which it would go by otherwise, can be long enough to wrap the lines
    /// a test reads.
    pub(super) async fn start() -> Self {
        let sandbox = Sandbox::new();
        let unnamed = sandbox.start_daemon("fixed").await;
        unnamed
            .request::<MeshRename>(&MeshRenameParams::new("machine"))
            .await
            .unwrap();
        // A connection keeps the name its hello gave.
        let client = sandbox.connect().await;
        Self {
            sandbox,
            client,
            bridge: None,
            address: None,
        }
    }

    /// A machine with a bridge.
    pub(super) async fn serving() -> Self {
        let mut machine = Self::start().await;
        machine.serve().await;
        machine
    }

    /// Starts its bridge: machines it links with from now on learn where
    /// it is, and dial it.
    async fn serve(&mut self) {
        let (bridge, address) = serve_restartable_bridge(&self.sandbox).await;
        self.bridge = Some(bridge);
        self.address = Some(address);
    }

    pub(super) fn identity(&self) -> DaemonIdentity {
        self.client
            .daemon_identity()
            .expect("the daemon names itself")
            .clone()
    }

    /// Stops its bridge, as when the machine sleeps: no machine reaches
    /// it, nor it them, as it dials none, learning no bridge of the
    /// machines it linked.
    pub(super) async fn sleep(&mut self) {
        let mut bridge = self.bridge.take().expect("it serves a bridge");
        bridge.kill().await.unwrap();
    }

    /// Starts its bridge again where it listened, as when it wakes.
    pub(super) async fn wake(&mut self) {
        let address = self.address.as_deref().expect("it served a bridge");
        self.bridge = Some(serve_bridge_at(&self.sandbox, address).await.0);
    }

    /// Where its bridge listens.
    pub(super) fn address(&self) -> &str {
        self.address.as_deref().expect("it served a bridge")
    }

    /// Stops its daemon, as `rho daemon stop` does. A bridge it serves
    /// starts it again once a machine dials.
    pub(super) async fn stop(&self) {
        let stopped = tokio::process::Command::from(self.sandbox.rho("fixed"))
            .args(["daemon", "stop"])
            .status()
            .await
            .unwrap();
        assert!(stopped.success(), "rho daemon stop");
    }

    /// Starts its daemon again, once it stopped.
    pub(super) async fn restart(&mut self) {
        self.client = self.sandbox.start_daemon("fixed").await;
    }

    async fn list(&self) -> MeshListResponse {
        self.client
            .request::<MeshList>(&MeshListParams::default())
            .await
            .unwrap()
    }

    /// The machines it is linked with, by daemon id, in order.
    async fn linked(&self) -> Vec<DaemonId> {
        let mut linked: Vec<DaemonId> = self
            .list()
            .await
            .machines
            .into_iter()
            .map(|machine| machine.identity.id)
            .collect();
        linked.sort();
        linked
    }

    /// Its link to `machine`, as it lists it.
    async fn link_to(&self, machine: &DaemonIdentity) -> LinkedMachine {
        self.list()
            .await
            .machines
            .into_iter()
            .find(|listed| listed.identity.id == machine.id)
            .expect("the machine is linked")
    }

    /// Waits until it lists `machine` online and reporting whether it
    /// takes this one's vouches: the link carries calls both ways.
    async fn wait_online(&self, machine: &DaemonIdentity) {
        self.sandbox
            .poll_until("the linked machine to come online", async || {
                let listed = self.list().await;
                listed.machines.into_iter().find(|listed| {
                    listed.identity.id == machine.id
                        && matches!(listed.state, LinkState::Online { .. })
                        && listed.vouch_accepted.is_some()
                })
            })
            .await;
    }

    /// Removes `machine` from every machine, as a person would here.
    async fn remove(&self, machine: &DaemonIdentity) -> MeshRemoveEverywhereResponse {
        self.client
            .request::<MeshRemoveEverywhere>(&MeshRemoveEverywhereParams::new(machine.id.as_str()))
            .await
            .unwrap()
    }

    /// Waits until the removals it lists are `removals`.
    async fn wait_removals(&self, removals: Vec<PendingRemoval>) {
        self.sandbox
            .poll_until("the removals pending to be as expected", async || {
                (self.list().await.removals == removals).then_some(())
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

/// Links `here` with `there`, by a link code `there` mints, once each lists
/// the other online. Only `here` dials, as `there` learns no bridge of it:
/// `here` serves none yet. With one dialer, the connection the two list
/// online is the one they keep, where two dialing at once may swap one
/// for the other just after.
pub(super) async fn link(here: &Machine, there: &Machine) {
    let code = there
        .client
        .request::<MeshLinkCode>(&MeshLinkCodeParams::default())
        .await
        .unwrap();
    here.client
        .request::<MeshLink>(&MeshLinkParams::new(code.pairing))
        .await
        .unwrap();
    here.wait_online(&there.identity()).await;
    there.wait_online(&here.identity()).await;
}

/// What came of `joined`: the id of the machine linked, or the refusal.
fn outcome(joined: &JoinedMachine) -> (DaemonId, Result<DaemonId, VouchRefusal>) {
    let outcome = match &joined.outcome {
        JoinOutcome::Linked { link } => Ok(link.identity.id.clone()),
        JoinOutcome::Refused { refusal, .. } => Err(refusal.clone()),
        other => panic!("not linked nor refused: {other:?}"),
    };
    (joined.machine.id.clone(), outcome)
}

// Covers: a new machine, nas, linked with workstation alone, links with
// every machine workstation is linked with in one call: mac, which accepts
// workstation's vouch, mints a link code only nas redeems, and nas redeems
// it at mac's bridge, so the two hold an ordinary link with what a new link
// may do on both sides; lab, whose grant to workstation someone lowered,
// is reported as refusing the vouch, and mints nothing. A link code is
// minted only for a linked machine's own connection. Removing nas from
// every machine on workstation unlinks it there and shows the removal
// pending on mac while mac sleeps; linking nas with workstation again
// before mac wakes takes the removal back, so mac keeps its link with
// nas, and a removal not taken back reaches mac once it wakes.
// Owner: daemon mesh join, through every bridge.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_machine_links_with_all_of_one_machines_links_and_is_removed_from_all() {
    let (mut workstation, mut mac, lab, nas) = tokio::join!(
        Machine::start(),
        Machine::serving(),
        Machine::serving(),
        Machine::start()
    );
    link(&workstation, &mac).await;
    link(&workstation, &lab).await;
    workstation.serve().await;
    link(&nas, &workstation).await;
    let (workstation_id, mac_id, lab_id, nas_id) = (
        workstation.identity(),
        mac.identity(),
        lab.identity(),
        nas.identity(),
    );
    let lower = MeshGrantUpdateParams::new(workstation_id.id.as_str())
        .with_max_permission_mode(PermissionMode::Auto);
    lab.client.request::<MeshGrantUpdate>(&lower).await.unwrap();

    let joined = nas
        .client
        .request::<MeshLinkAll>(&MeshLinkAllParams::new(workstation_id.id.as_str()))
        .await
        .unwrap();
    let mut outcomes: Vec<_> = joined.machines.iter().map(outcome).collect();
    outcomes.sort_by(|left, right| left.0.cmp(&right.0));
    let mut expected = vec![
        (mac_id.id.clone(), Ok(mac_id.id.clone())),
        (lab_id.id.clone(), Err(VouchRefusal::GrantLowered)),
    ];
    expected.sort_by(|left, right| left.0.cmp(&right.0));
    let mut linked_with_nas = vec![workstation_id.id.clone(), mac_id.id.clone()];
    linked_with_nas.sort();
    let forwarded = mac
        .client
        .request::<MeshLinkMint>(&MeshLinkMintParams::new(nas_id.clone()))
        .await
        .map_err(rpc_error)
        .unwrap_err();
    assert_eq!(
        (
            joined.via.id,
            outcomes,
            nas.linked().await,
            nas.link_to(&mac_id).await.may_here,
            mac.link_to(&nas_id).await.may_here,
            lab.codes_kept(),
            VouchRefusal::of(&forwarded),
        ),
        (
            workstation_id.id.clone(),
            expected,
            linked_with_nas,
            LinkGrant::default(),
            LinkGrant::default(),
            0,
            Some(VouchRefusal::NotALink),
        )
    );

    // Taken back: workstation links nas again while mac sleeps, so mac,
    // once awake, keeps its link with nas.
    mac.sleep().await;
    let pending_on_mac = vec![PendingRemoval::new(nas_id.clone(), vec![mac_id.id.clone()])];
    workstation.remove(&nas_id).await;
    workstation.wait_removals(pending_on_mac.clone()).await;
    link(&nas, &workstation).await;
    workstation.wait_removals(Vec::new()).await;
    mac.wake().await;
    mac.wait_online(&workstation_id).await;
    workstation.wait_online(&mac_id).await;
    let kept_on_mac = mac.linked().await;

    mac.sleep().await;
    let removed = workstation.remove(&nas_id).await;
    let mut told: Vec<DaemonId> = removed.told.iter().map(|told| told.id.clone()).collect();
    told.sort();
    let mut expected_told = vec![mac_id.id.clone(), lab_id.id.clone()];
    expected_told.sort();
    // lab answers at once, being linked with nothing to unlink; mac sleeps.
    workstation.wait_removals(pending_on_mac).await;
    let left_on_workstation = workstation.linked().await;
    mac.wake().await;
    workstation.wait_removals(Vec::new()).await;
    let mut linked_with_mac = vec![workstation_id.id.clone(), nas_id.id.clone()];
    linked_with_mac.sort();
    assert_eq!(
        (
            kept_on_mac,
            removed.removed,
            removed.unlinked_there,
            told,
            left_on_workstation.contains(&nas_id.id),
            mac.linked().await,
        ),
        (
            linked_with_mac,
            nas_id,
            true,
            expected_told,
            false,
            vec![workstation_id.id]
        )
    );
}
