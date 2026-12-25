//! `rho/mesh/*`: the machines linked with this one (`docs/mesh.md`).
//! Minting a link code, linking with another machine by its code, listing
//! and unlinking the links, reading and changing what each may do here,
//! having this machine listen for them, and renaming it.
//!
//! The links are kept beside the bridge's tokens, in the credential store
//! the bridge last recorded it reads ([`bridge_store::open_recorded`]), so
//! the bridge tells a linked machine's token from a device's and they
//! outlive a stopped bridge. A machine on which no bridge has started yet
//! keeps them in the daemon's own store, the one a bridge set up later
//! reads by default. A link code is minted where a running bridge redeems
//! it, as a device's code is. Linking a machine already linked is refused
//! before anything is sent: a person unlinks it first.
//!
//! Each call that changes a link is logged with who made it, never with a
//! code or token, and a failure is logged with why.
//!
//! A linked machine's own session calls here are held to its grant in
//! [`linked`]. The link kept up with each ([`Links`]) shows in the list,
//! carries an unlink and a changed grant to the other side, and brings
//! the other side's word of its own, and the notices each owes the
//! other's sessions (`rho/mesh/notices`, see `sessions::remote_notices`).
//! Vouching for a device to a linked machine, and minting a code for one a
//! linked machine vouches for, are in [`vouch`]; linking a new machine
//! with every machine one is linked with, in [`join`]; removing a machine
//! from every machine, in [`remove`]; revoking a device everywhere, and on
//! a linked machine's word, in [`revoke`]; passing on the settings a
//! person shares, in [`shared`].
//! An unlink on either side, or a token the other side refuses, tells the
//! sessions here that nothing more will be heard of theirs there.

mod join;
mod linked;
mod remove;
pub(super) mod revoke;
mod shared;
pub(super) mod vouch;
mod vouching;

use std::sync::{Arc, Weak};

use futures_util::future::BoxFuture;
use rho_protocol::{
    methods::SharedExchange, Caller, DaemonIdentity, ErrorCode, LinkedMachine, ListenRefusal,
    MeshAcceptVouchedParams, MeshAcceptVouchedResponse, MeshAwayParams, MeshAwayResponse,
    MeshDeviceMintParams, MeshDeviceRevokeParams, MeshDeviceRevokeResponse, MeshGrantGetParams,
    MeshGrantReportParams, MeshGrantReportResponse, MeshGrantResponse, MeshGrantSetParams,
    MeshGrantUpdateParams, MeshLinkAllParams, MeshLinkAllResponse, MeshLinkCodeParams,
    MeshLinkCodeResponse, MeshLinkMintParams, MeshLinkParams, MeshLinkResponse, MeshListParams,
    MeshListResponse, MeshListenParams, MeshListenResponse, MeshNoticesParams, MeshNoticesResponse,
    MeshPingParams, MeshPingResponse, MeshRemoveEverywhereParams, MeshRemoveEverywhereResponse,
    MeshRenameParams, MeshRenameResponse, MeshService, MeshUnlinkParams, MeshUnlinkPeerParams,
    MeshUnlinkResponse, MeshUnlinkedParams, MeshUnlinkedResponse, MeshVouchLinkParams,
    MeshVouchLinkResponse, RpcError, SessionAddress, SessionId, VouchedPairing,
};
use rho_providers::credentials::CredentialStore;

use super::{
    auth::off_workers,
    bridge_calls::{log_call, log_failure, mint_code},
    jobs::unix_now,
    mcp_secrets::{open_store, store_error},
    service::{Listening, PairingWait},
    sessions::Sessions,
    shared_setup::SharedStore,
};
use crate::{
    app::{
        daemon_http::{
            bridge_store,
            device_pair::{self, Minting, PairRefused},
            listen::ListenFailed,
            reached,
        },
        mcp_server::token_store,
        mesh::{
            children::RemoteChildren,
            expected::ExpectedTurns,
            grants,
            identity::{MachineName, ThisMachine},
            link::{self, reported_grant, LinkFailed, Redeeming},
            outbox::Outbox,
            reach::{ChildModes, HopCount, MeshReach, RemoteHops},
            received::Received,
            store::{AlreadyLinked, LinkRecord, LinkSet, NotLinked, Unlink, Unlinker},
            supervisor::{Gone, Links, LoadLinks, Loaded},
            vouch as vouch_setting,
        },
    },
    credential_store::UntrackedCredentialStore,
    daemon::DaemonPaths,
    permission::PermissionMode,
};

/// The daemon's answers to `rho/mesh/*`, and to a linked machine's
/// session calls, which the machine hands out.
#[derive(Default)]
pub(super) struct Mesh {
    /// The daemon, which the daemon's machine sets; none for a machine of
    /// a test, which links nothing and runs no session for a linked one.
    this: Option<ThisDaemon>,
    /// Turns this machine's own listening on, where the daemon has it.
    listening: Option<Arc<Listening>>,
    /// Keeps the daemon where it is while a person links or pairs.
    pairing: Arc<PairingWait>,
}

/// The daemon a [`Mesh`] answers for.
struct ThisDaemon {
    /// The machine, whose identity every link names.
    machine: ThisMachine,
    /// Its sessions, which a linked machine controls within its grant.
    sessions: Arc<Sessions>,
    /// The links it keeps up.
    links: Links,
    /// What it owes each linked machine: notices, and commands, such as
    /// the removals and revokes it has yet to take there.
    outbox: Outbox,
    /// The settings a person shares between machines, as this one holds
    /// them.
    shared: Arc<SharedStore>,
}

/// What vouching for and revoking a device reach the linked machines
/// with: the links this daemon keeps up, and the commands it owes them.
#[derive(Clone)]
pub(super) struct Reach {
    pub(super) links: Links,
    pub(super) outbox: Outbox,
}

impl Mesh {
    /// The mesh of the daemon `this_machine`, whose sessions are
    /// `sessions`, keeping its links up, passing on the settings `shared`
    /// holds over them, and handing session control its reach into them
    /// ([`MeshReach`]).
    /// Hands over, too, what the sessions' jobs owe other machines'
    /// sessions, as a restart left it.
    pub(super) fn of(
        this_machine: ThisMachine,
        sessions: Arc<Sessions>,
        shared: Arc<SharedStore>,
    ) -> Self {
        let state_dir = this_machine.state_dir();
        let outbox = Outbox::load(state_dir);
        let received = Received::load(state_dir);
        let gone: Gone = {
            let sessions = Arc::downgrade(&sessions);
            let shared = Arc::clone(&shared);
            Arc::new(move |machine, by| {
                shared::unlinked(&shared, &machine);
                if let Some(sessions) = sessions.upgrade() {
                    sessions.machine_gone(&machine, by);
                }
            })
        };
        let load: LoadLinks = {
            let state_dir = state_dir.to_path_buf();
            Arc::new(move || {
                Ok(Loaded {
                    links: load_links_kept()?,
                    // Read every few seconds: an unreadable setting is
                    // logged where a vouch it refuses is asked for.
                    vouches_accepted: vouch_setting::stored(&state_dir).unwrap_or(false),
                })
            })
        };
        shared::keep_linked(&shared);
        let links = Links::new(
            this_machine.clone(),
            load,
            outbox.clone(),
            received.clone(),
            gone,
            shared::exchange(Arc::clone(&shared)),
        );
        let children = RemoteChildren::load(state_dir);
        sessions.list_remote_children(children.clone());
        MeshReach {
            this: this_machine.clone(),
            links: links.clone(),
            children,
            hops: Arc::new(ThisSessions(Arc::downgrade(&sessions))),
            child_modes: Arc::new(ThisSessions(Arc::downgrade(&sessions))),
            outbox: outbox.clone(),
            received,
            expected: ExpectedTurns::default(),
        }
        .serve();
        sessions.hand_over_remote();
        Self {
            this: Some(ThisDaemon {
                machine: this_machine,
                sessions,
                links,
                outbox,
                shared,
            }),
            ..Self::default()
        }
    }

    /// Has `rho/mesh/listen` turn `listening` on.
    pub(super) fn listen_with(&mut self, listening: Option<Arc<Listening>>) {
        self.listening = listening;
    }

    /// Notes in `pairing` each call that links or pairs.
    pub(super) fn pairing_noted(&mut self, pairing: Arc<PairingWait>) {
        self.pairing = pairing;
    }

    /// The links this daemon keeps up; none for a test's machine.
    pub(super) fn links(&self) -> Option<&Links> {
        self.this.as_ref().map(|this| &this.links)
    }

    /// The links this daemon keeps up, for a call that needs them.
    fn kept_links(&self) -> Result<&Links, RpcError> {
        self.links().ok_or_else(|| {
            RpcError::new(
                ErrorCode::InternalError,
                "this daemon keeps no links to other machines",
            )
        })
    }

    /// What this daemon owes its linked machines, for a call that adds to
    /// it.
    fn outbox(&self) -> Result<&Outbox, RpcError> {
        self.this.as_ref().map(|this| &this.outbox).ok_or_else(|| {
            RpcError::new(
                ErrorCode::InternalError,
                "this daemon keeps nothing for linked machines",
            )
        })
    }

    /// The settings a person shares, for a linked machine's exchange.
    fn shared(&self) -> Result<&Arc<SharedStore>, RpcError> {
        self.this.as_ref().map(|this| &this.shared).ok_or_else(|| {
            RpcError::new(
                ErrorCode::InternalError,
                "this daemon shares no settings with linked machines",
            )
        })
    }

    /// What vouching for and revoking a device reach linked machines
    /// with; none for a test's machine.
    pub(super) fn reach(&self) -> Option<Reach> {
        self.this.as_ref().map(|this| Reach {
            links: this.links.clone(),
            outbox: this.outbox.clone(),
        })
    }

    /// `link` as `rho/mesh/list` lists it, with whether the two are
    /// connected now.
    fn listed(&self, link: &LinkRecord) -> LinkedMachine {
        let listed = link.listed();
        match self.links() {
            Some(links) => {
                let view = links.view(&link.peer.id);
                listed
                    .with_state(view.state)
                    .with_opened_by(view.opened_by)
                    .with_last_seen(view.last_seen)
                    .with_path(view.path)
            }
            None => listed,
        }
    }

    /// The linked machine whose own connection `caller` is, for the calls
    /// only a linked machine makes.
    fn calling_machine<'a>(
        caller: &'a Caller,
        method: &str,
    ) -> Result<&'a DaemonIdentity, RpcError> {
        caller.bridge_peer().ok_or_else(|| {
            RpcError::new(
                ErrorCode::MachineNotLinked,
                format!("only a linked machine's own connection calls {method}"),
            )
        })
    }

    fn this_machine(&self) -> Result<&ThisMachine, RpcError> {
        self.this.as_ref().map(|this| &this.machine).ok_or_else(|| {
            RpcError::new(
                ErrorCode::InternalError,
                "this daemon has no identity to link with",
            )
        })
    }

    fn identity(&self) -> Result<DaemonIdentity, RpcError> {
        self.this_machine().map(ThisMachine::identity)
    }

    fn sessions(&self) -> Result<Arc<Sessions>, RpcError> {
        self.this
            .as_ref()
            .map(|this| Arc::clone(&this.sessions))
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InternalError,
                    "this daemon runs no sessions for linked machines",
                )
            })
    }

    /// Tells this daemon's sessions that linked machine `machine` is gone,
    /// as `by` unlinked the two (see `sessions::remote_notices`).
    fn machine_gone(&self, machine: &DaemonIdentity, by: Unlinker) {
        if let Some(this) = &self.this {
            this.sessions.machine_gone(machine, by);
        }
    }

    /// Unlinks `machine`, by name or daemon id, on this machine's behalf,
    /// telling it first over the live link, which the unlink then closes:
    /// a machine not told learns the next time it reaches this one, as its
    /// token is refused. A link `keep` says to keep, as read and again as
    /// the unlink is written, stays, untold.
    async fn unlink_here(
        &self,
        machine: &str,
        keep: impl Fn(&LinkRecord) -> bool + Clone + Send + 'static,
    ) -> Result<UnlinkedHere, RpcError> {
        let links = off_workers(load_links).await??;
        if links.record(machine).is_some_and(keep.clone()) {
            return Ok(UnlinkedHere {
                outcome: Unlink::Kept,
                unlinked_there: false,
            });
        }
        let peer_identity = links
            .find(machine)
            .ok()
            .map(|link| DaemonIdentity::new(link.peer.id.clone(), link.name.clone()));
        let unlinked_there = match (&peer_identity, self.links()) {
            (Some(peer), Some(links)) => links.tell_unlinked(&peer.id).await,
            _ => false,
        };
        let unlinking = machine.to_owned();
        let unlinked =
            off_workers(move || update_links(|links| Ok(links.unlink_unless(&unlinking, keep))))
                .await?;
        if let (Some(identity), Ok(Unlink::Removed)) = (&peer_identity, &unlinked) {
            self.machine_gone(identity, Unlinker::ThisMachine);
        }
        if let Some(links) = self.links() {
            links.refresh();
        }
        match unlinked {
            Ok(outcome) => Ok(UnlinkedHere {
                outcome,
                unlinked_there,
            }),
            Err(mut error) => {
                if unlinked_there {
                    error.message = format!(
                        "{}; {machine} forgot this machine already, so unlink it here again",
                        error.message
                    );
                }
                Err(error)
            }
        }
    }
}

/// What [`Mesh::unlink_here`] did.
struct UnlinkedHere {
    /// Whether the link was removed, kept as the caller said, or not there.
    outcome: Unlink,
    /// It heard over the live link, and forgot this machine too.
    unlinked_there: bool,
}

impl MeshService for Mesh {
    async fn link_code(
        &self,
        caller: Caller,
        _: MeshLinkCodeParams,
    ) -> Result<MeshLinkCodeResponse, RpcError> {
        self.pairing.pairs(&caller);
        let this = self.identity()?;
        let minted = off_workers(move || {
            let paired = mint_code(Minting::Link(this))?;
            Ok(MeshLinkCodeResponse::new(
                paired.pairing.to_string(),
                paired.expires_at,
            ))
        })
        .await?;
        let minted = log_failure(&caller, "mint a link code", minted)?;
        log_call(&caller, "minted a link code");
        Ok(minted)
    }

    async fn link(
        &self,
        caller: Caller,
        params: MeshLinkParams,
    ) -> Result<MeshLinkResponse, RpcError> {
        self.pairing.pairs(&caller);
        let linked = link_with(self.identity()?, params)
            .await
            .map(|link| MeshLinkResponse::new(self.listed(&link)));
        if let Some(links) = self.links() {
            links.refresh();
        }
        let linked = log_failure(&caller, "link a machine", linked)?;
        tracing::info!(
            connection = ?caller.connection,
            client = ?caller.client.name,
            machine = %linked.machine.name,
            daemon = %linked.machine.identity.id,
            "linked a machine"
        );
        Ok(linked)
    }

    async fn list(&self, caller: Caller, _: MeshListParams) -> Result<MeshListResponse, RpcError> {
        self.pairing.lists(&caller);
        let this = self.identity()?;
        let state_dir = self.this_machine()?.state_dir().to_path_buf();
        let (links, url, vouches) = off_workers(move || {
            let url = match device_pair::bridge_url() {
                Ok(url) => Some(url),
                Err(PairRefused::NoBridge(_)) => None,
                Err(PairRefused::Failed(error)) => {
                    tracing::warn!(
                        error = %format!("{error:#}"),
                        "could not read where the bridge's record has it listen"
                    );
                    None
                }
            };
            let vouches = vouch_setting::accepted(&state_dir);
            Ok::<_, RpcError>((load_links()?, url, vouches))
        })
        .await??;
        let mut machines: Vec<LinkedMachine> = links.kept().map(|link| self.listed(link)).collect();
        machines.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(MeshListResponse::new(this, machines)
            .with_url(url.map(|url| url.to_string()))
            .with_vouch_accepted(vouches)
            .with_removals(self.pending_removals()))
    }

    async fn unlink(
        &self,
        caller: Caller,
        params: MeshUnlinkParams,
    ) -> Result<MeshUnlinkResponse, RpcError> {
        let machine = params.machine;
        let UnlinkedHere {
            outcome,
            unlinked_there,
        } = log_failure(
            &caller,
            "unlink a machine",
            self.unlink_here(&machine, |_| false).await,
        )?;
        // `|_| false` keeps no link.
        let unlinked = match outcome {
            Unlink::Removed => true,
            Unlink::Kept | Unlink::NotLinked => false,
        };
        tracing::info!(
            connection = ?caller.connection,
            client = ?caller.client.name,
            machine = %machine,
            unlinked,
            unlinked_there,
            "unlinked a machine"
        );
        Ok(if unlinked {
            MeshUnlinkResponse::unlinked().with_unlinked_there(unlinked_there)
        } else {
            MeshUnlinkResponse::was_not_linked()
        })
    }

    async fn grant_get(
        &self,
        _: Caller,
        params: MeshGrantGetParams,
    ) -> Result<MeshGrantResponse, RpcError> {
        let links = off_workers(load_links).await??;
        let link = links.find(&params.machine).map_err(not_linked)?;
        Ok(MeshGrantResponse::new(link.may_here.clone()))
    }

    async fn grant_set(
        &self,
        caller: Caller,
        params: MeshGrantSetParams,
    ) -> Result<MeshGrantResponse, RpcError> {
        self.grant_update(caller, params.into()).await
    }

    async fn grant_update(
        &self,
        caller: Caller,
        params: MeshGrantUpdateParams,
    ) -> Result<MeshGrantResponse, RpcError> {
        let updated = off_workers(move || {
            let machine = params.machine.clone();
            let refused =
                |why| RpcError::new(ErrorCode::InvalidParams, format!("{machine}: {why}"));
            let update = grants::checked(params).map_err(refused)?;
            // Read and written under the links' lock, so two updates of
            // different parts both stick.
            update_links(|links| {
                Ok(links
                    .grant_mut(update.machine())
                    .map_err(not_linked)
                    .and_then(|grant| {
                        *grant = update.applied_to(grant).map_err(refused)?;
                        Ok(grant.clone())
                    }))
            })?
        })
        .await?;
        let grant = log_failure(&caller, "change what a machine may do here", updated)?;
        log_call(&caller, "changed what a linked machine may do here");
        // The links report it over the live link once they read it, so the
        // other side's copy shows the change; a machine apart hears it when
        // the two next connect.
        if let Some(links) = self.links() {
            links.refresh();
        }
        Ok(MeshGrantResponse::new(grant))
    }

    async fn listen(
        &self,
        caller: Caller,
        params: MeshListenParams,
    ) -> Result<MeshListenResponse, RpcError> {
        let this = self.identity()?;
        self.pairing.pairs(&caller);
        let listening = self.listening.as_ref().ok_or_else(|| {
            RpcError::new(ErrorCode::InternalError, "this daemon listens nowhere")
        })?;
        let listening = listening
            .listen(params)
            .await
            .map_err(|failed| match failed {
                ListenFailed::Refused(refusal) => cannot_listen(&refusal, &this.name),
                ListenFailed::Failed(error) => store_error(error),
            });
        let listening = log_failure(&caller, "accept connections from other machines", listening)?;
        if listening.started {
            log_call(&caller, "turned listening on for other machines");
        }
        Ok(listening)
    }

    async fn rename(
        &self,
        caller: Caller,
        params: MeshRenameParams,
    ) -> Result<MeshRenameResponse, RpcError> {
        let this_machine = self.this_machine()?.clone();
        let renamed = match MachineName::parse(&params.name) {
            Ok(name) => off_workers(move || this_machine.rename(name))
                .await?
                .map_err(|error| RpcError::new(ErrorCode::InternalError, format!("{error:#}"))),
            Err(why) => Err(RpcError::new(ErrorCode::InvalidParams, why)),
        };
        let renamed = log_failure(&caller, "rename this machine", renamed)?;
        log_call(&caller, "renamed this machine");
        Ok(MeshRenameResponse::new(renamed))
    }

    async fn ping(&self, _: Caller, _: MeshPingParams) -> Result<MeshPingResponse, RpcError> {
        Ok(MeshPingResponse::default())
    }

    async fn unlinked(
        &self,
        caller: Caller,
        _: MeshUnlinkedParams,
    ) -> Result<MeshUnlinkedResponse, RpcError> {
        let peer = Self::calling_machine(&caller, rho_protocol::methods::MESH_UNLINKED)?.clone();
        let forgetting = peer.id.clone();
        let linked =
            off_workers(move || load_links().map(|links| links.find(forgetting.as_str()).is_ok()))
                .await?;
        // Told before the store forgets it, so the supervisor's next read of
        // the links, which tells this machine unlinked any machine it finds
        // gone, finds it told already.
        if log_failure(&caller, "read the links", linked)? {
            self.machine_gone(&peer, Unlinker::Peer);
        }
        let forgetting = peer.id.clone();
        let unlinked =
            off_workers(move || update_links(|links| Ok(links.unlink(forgetting.as_str()))))
                .await?;
        let unlinked = log_failure(&caller, "forget a machine that unlinked this one", unlinked)?;
        // Not refreshed now: closing the link that carries this answer
        // could cut it off. The next read of the links, within STORE_POLL,
        // closes it, as the bridge refuses its token by then.
        tracing::info!(
            machine = %peer.name,
            daemon = %peer.id,
            unlinked,
            "a linked machine unlinked this one; forgot it too"
        );
        Ok(MeshUnlinkedResponse::new(unlinked))
    }

    async fn grant_report(
        &self,
        caller: Caller,
        params: MeshGrantReportParams,
    ) -> Result<MeshGrantReportResponse, RpcError> {
        let peer =
            Self::calling_machine(&caller, rho_protocol::methods::MESH_GRANT_REPORT)?.clone();
        let reported = reported_grant(params.grant);
        let vouch_accepted = params.vouch_accepted;
        let id = peer.id.clone();
        let kept = off_workers(move || {
            update_links(|links| Ok(links.reported(&id, reported, vouch_accepted, unix_now())))?
                .map_err(not_linked)
        })
        .await?;
        log_failure(&caller, "keep what a linked machine reported", kept)?;
        tracing::debug!(machine = %peer.name, daemon = %peer.id, "a linked machine reported what this one may do there");
        Ok(MeshGrantReportResponse::default())
    }

    async fn away(
        &self,
        caller: Caller,
        params: MeshAwayParams,
    ) -> Result<MeshAwayResponse, RpcError> {
        let peer = Self::calling_machine(&caller, rho_protocol::methods::MESH_AWAY)?;
        tracing::info!(machine = %peer.name, daemon = %peer.id, reason = ?params.reason, "a linked machine is going away");
        if let Some(links) = self.links() {
            links.note_away(&peer.id, params.reason);
        }
        Ok(MeshAwayResponse::default())
    }

    async fn notices(
        &self,
        caller: Caller,
        params: MeshNoticesParams,
    ) -> Result<MeshNoticesResponse, RpcError> {
        let peer = Self::calling_machine(&caller, rho_protocol::methods::MESH_NOTICES)?.clone();
        let sessions = self.sessions()?;
        // A machine forgotten as it unlinked this one keeps its connection
        // until the next read of the links; its sessions are told no more.
        let taken = off_workers(move || {
            load_links()?.find(peer.id.as_str()).map_err(not_linked)?;
            sessions.receive_notices(&peer, params.notices)
        })
        .await?;
        log_failure(&caller, "keep a linked machine's notices", taken).map(MeshNoticesResponse::new)
    }

    async fn device_mint(
        &self,
        caller: Caller,
        params: MeshDeviceMintParams,
    ) -> Result<VouchedPairing, RpcError> {
        self.pairing.pairs(&caller);
        self.mint_vouched(caller, params).await
    }

    async fn accept_vouched(
        &self,
        caller: Caller,
        params: MeshAcceptVouchedParams,
    ) -> Result<MeshAcceptVouchedResponse, RpcError> {
        self.set_accept_vouched(caller, params).await
    }

    async fn link_all(
        &self,
        caller: Caller,
        params: MeshLinkAllParams,
    ) -> Result<MeshLinkAllResponse, RpcError> {
        self.pairing.pairs(&caller);
        self.link_with_all(caller, params).await
    }

    async fn vouch_link(
        &self,
        caller: Caller,
        params: MeshVouchLinkParams,
    ) -> Result<MeshVouchLinkResponse, RpcError> {
        self.pairing.pairs(&caller);
        self.vouch_for_link(caller, params).await
    }

    async fn link_mint(
        &self,
        caller: Caller,
        params: MeshLinkMintParams,
    ) -> Result<MeshLinkCodeResponse, RpcError> {
        self.pairing.pairs(&caller);
        self.mint_vouched_link(caller, params).await
    }

    async fn remove_everywhere(
        &self,
        caller: Caller,
        params: MeshRemoveEverywhereParams,
    ) -> Result<MeshRemoveEverywhereResponse, RpcError> {
        self.remove_from_all(caller, params).await
    }

    async fn unlink_peer(
        &self,
        caller: Caller,
        params: MeshUnlinkPeerParams,
    ) -> Result<MeshUnlinkedResponse, RpcError> {
        self.unlink_for_peer(caller, params).await
    }

    async fn device_revoke(
        &self,
        caller: Caller,
        params: MeshDeviceRevokeParams,
    ) -> Result<MeshDeviceRevokeResponse, RpcError> {
        self.revoke_for_peer(caller, params).await
    }

    async fn shared_exchange(
        &self,
        caller: Caller,
        offered: SharedExchange,
    ) -> Result<SharedExchange, RpcError> {
        self.exchange_with_peer(caller, offered).await
    }
}

/// The daemon's sessions, as session control asks them about a call to
/// another machine.
struct ThisSessions(Weak<Sessions>);

impl RemoteHops for ThisSessions {
    fn check(&self, from: &SessionId, to: &SessionAddress) -> Result<Option<HopCount>, String> {
        let Some(sessions) = self.0.upgrade() else {
            return Ok(None);
        };
        let Ok(from) = rho_sdk::SessionId::from_string(from.as_str()) else {
            return Ok(None);
        };
        let hop = sessions
            .remote_hop(&from, to)
            .map_err(|refused| refused.message)?;
        Ok(hop.map(|hop| -> HopCount { Box::new(move || sessions.count_remote_hop(&hop)) }))
    }
}

impl ChildModes for ThisSessions {
    fn chosen<'a>(
        &'a self,
        starter: &'a SessionId,
    ) -> BoxFuture<'a, Result<Option<PermissionMode>, String>> {
        Box::pin(async move {
            let sessions = self.0.upgrade().ok_or("the rho daemon is stopping")?;
            sessions
                .linked_child_mode(starter)
                .await
                .map_err(|error| error.message)
        })
    }
}

/// [`ErrorCode::CannotListen`] for `refusal`, saying what a person on this
/// machine, `this`, does about it.
fn cannot_listen(refusal: &ListenRefusal, this: &str) -> RpcError {
    let prompt = match refusal {
        ListenRefusal::NoOverlayAddress { why } => format!(
            "connect {this} to Tailscale or NetBird ({why}), or run `rho daemon bridge setup --http <address>`"
        ),
        ListenRefusal::PortTaken { address } => format!(
            "another program listens on {address}, where {this}'s bridge would; stop it, or set the bridge up on another port with `rho daemon bridge setup --http <address>`"
        ),
        ListenRefusal::SavedByHand { path } => format!(
            "{this}'s bridge service, {path}, was saved by hand, so rho leaves it alone; move it aside"
        ),
        ListenRefusal::SetUpByEarlierRho { path } => format!(
            "{this}'s bridge service, {path}, was set up by an earlier rho, which did not record where it listens, or holds a record this rho can't read, so rho leaves it alone; run `rho daemon bridge setup` there again, with the flags you set it up with"
        ),
        ListenRefusal::AddressGone { address } => reached::no_longer_has(this, address),
        ListenRefusal::NotStarted { why } => format!("{this} can't accept connections: {why}"),
        _ => format!("{this} can't listen for other machines"),
    };
    let error = RpcError::new(ErrorCode::CannotListen, prompt);
    match serde_json::to_value(refusal) {
        Ok(data) => error.with_data(data),
        Err(_) => error,
    }
}

/// Links this machine, `this`, with the machine whose link code `params`
/// holds, and keeps the link: the link, as [`Mesh::link`] answers it.
async fn link_with(this: DaemonIdentity, params: MeshLinkParams) -> Result<LinkRecord, RpcError> {
    let (pairing, expected) = link::link_target(&params.pairing).map_err(link_error)?;
    if expected == this.id {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "that string links this machine with itself; redeem it on another machine",
        ));
    }
    let linking = expected.clone();
    let url = off_workers(move || {
        load_links()?.linking(&linking).map_err(already_linked)?;
        // Where this machine's own bridge is, if it has one.
        Ok::<_, RpcError>(device_pair::bridge_url().ok())
    })
    .await??;
    let linked = link::redeem(&pairing, &expected, Redeeming { this, url })
        .await
        .map_err(link_error)?;
    off_workers(move || update_links(|links| Ok(links.linked(linked, unix_now()))))
        .await??
        .map_err(already_linked)
}

fn link_error(failed: LinkFailed) -> RpcError {
    match failed {
        LinkFailed::NotALinkString(why) => RpcError::new(ErrorCode::InvalidParams, why),
        LinkFailed::FarSide(why) => RpcError::new(ErrorCode::LinkFailed, why),
        outdated @ LinkFailed::Outdated(_) => {
            RpcError::new(ErrorCode::MachineNeedsUpdate, outdated.to_string())
        }
        LinkFailed::Here(error) => RpcError::new(ErrorCode::InternalError, format!("{error:#}")),
    }
}

pub(super) fn not_linked(not: NotLinked) -> RpcError {
    RpcError::new(ErrorCode::MachineNotLinked, not.to_string())
}

fn already_linked(already: AlreadyLinked) -> RpcError {
    RpcError::new(
        ErrorCode::LinkFailed,
        format!(
            "this machine already lists {:?}; run `rho machines` to check the link",
            already.name
        ),
    )
}

/// The links, as the store they are kept in holds them, for the links kept
/// up ([`Links`]).
fn load_links_kept() -> anyhow::Result<LinkSet> {
    load_links().map_err(|error| anyhow::Error::msg(error.message))
}

/// The links, as the store they are kept in holds them.
pub(super) fn load_links() -> Result<LinkSet, RpcError> {
    token_store::load(open_link_store()?.as_ref()).map_err(store_error)
}

/// Changes the links in the store they are kept in, as `change` says.
fn update_links<T>(change: impl FnOnce(&mut LinkSet) -> anyhow::Result<T>) -> Result<T, RpcError> {
    token_store::update_in(open_link_store()?.as_ref(), change).map_err(store_error)
}

/// The store the links are kept in: the one the bridge last recorded, or
/// the daemon's own while no bridge has.
fn open_link_store() -> Result<Arc<dyn CredentialStore>, RpcError> {
    let paths = DaemonPaths::of_this_process().map_err(store_error)?;
    match bridge_store::open_recorded(&paths.home).map_err(store_error)? {
        Some(store) => Ok(store),
        None => {
            open_store()?;
            Ok(Arc::new(UntrackedCredentialStore))
        }
    }
}
