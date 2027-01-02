//! Linking a new machine with every machine one is linked with
//! (`docs/mesh.md`, "Linking a new machine with all of them"), on each of
//! the three machines it takes.
//!
//! On the new machine, nas, `rho/mesh/link_all` ([`Mesh::link_with_all`]),
//! a person's call: only while nas lets A do all a new link may, nas asks
//! the linked machine the person named, A, with
//! `rho/mesh/vouch_link`, which nas sends for nothing else, then redeems
//! each link code A hands back directly with that code's machine, as
//! `rho/mesh/link` redeems any, so each link is made whole or not at all,
//! with what a new link may do on both sides.
//!
//! On A, `rho/mesh/vouch_link` ([`Mesh::vouch_for_link`]): only nas's own
//! connection asks, and only while A lets nas do all a new link may, so a
//! machine A trusts less than that gets no vouch to the others. A asks each
//! of its other links it lets do all a new link may, at once, with
//! `rho/mesh/link/mint`, each once its link hello names
//! [`rho_protocol::DaemonFeature::JoinOnce`] and within [`TELL_TIMEOUT`],
//! and hands back what each answered. It keeps nothing of the join.
//!
//! On each of those, B, `rho/mesh/link/mint` ([`Mesh::mint_vouched_link`]):
//! only A's own connection asks, and only as B's setting and its grant to A
//! allow, the rule a vouched device is held to ([`vouch_setting::admits`]).
//! B mints an ordinary link code that only nas's daemon id redeems, and
//! none for a machine it is linked with already. B passes no vouch on.

use std::time::Duration;

use futures_util::future::join_all;
use rho_daemon_link::version::this_rho_is_older_than;
use rho_protocol::{
    methods::{MeshLinkMint, MeshVouchLink},
    Caller, ClientError, DaemonIdentity, ErrorCode, JoinOutcome, JoinedMachine, LinkState,
    MeshLinkAllParams, MeshLinkAllResponse, MeshLinkCodeResponse, MeshLinkMintParams,
    MeshLinkParams, MeshVouchLinkParams, MeshVouchLinkResponse, RpcError, VouchRefusal,
    VouchedLink, VouchedLinkOutcome,
};

use super::{
    link_with, load_links, not_linked,
    vouching::{far_reason, no_answer, vouch_peer, vouch_refused, Unasked},
    Mesh,
};
use crate::app::{
    daemon_host::{
        auth::off_workers,
        bridge_calls::{log_failure, mint_code},
    },
    daemon_http::device_pair::Minting,
    mesh::{
        link,
        store::{LinkRecord, NotLinked},
        supervisor::{self, Links, TELL_TIMEOUT},
        vouch as vouch_setting,
    },
};

/// The longest the new machine waits for the machine vouching for it to
/// answer `rho/mesh/vouch_link`.
//
// That machine asks each of its links at once, each for at most
// TELL_TIMEOUT, and its answer crosses one more link, which TELL_TIMEOUT
// bounds as it bounds any call a person waits on over a link.
const VOUCH_LINK_TIMEOUT: Duration = Duration::from_secs(2 * TELL_TIMEOUT.as_secs());

/// The machines a refusal is worded about: the one asked, which refused,
/// the one that asked it, and the new machine vouched for.
struct Names<'a> {
    machine: &'a str,
    asker: &'a str,
    vouched: &'a str,
}

impl Mesh {
    /// Answers `rho/mesh/link_all`, on the machine joining.
    pub(super) async fn link_with_all(
        &self,
        caller: Caller,
        params: MeshLinkAllParams,
    ) -> Result<MeshLinkAllResponse, RpcError> {
        let joined = self.join(params).await;
        if let Some(links) = self.links() {
            links.refresh();
        }
        let joined = log_failure(
            &caller,
            "link with the machines a linked machine is linked with",
            joined,
        )?;
        let linked: Vec<&str> = joined
            .machines
            .iter()
            .filter(|joined| matches!(joined.outcome, JoinOutcome::Linked { .. }))
            .map(|joined| joined.machine.name.as_str())
            .collect();
        tracing::info!(target: "rho_coding_agent::app::daemon_host::mesh::join",
            connection = ?caller.connection,
            client = ?caller.client.name,
            via = %joined.via.name,
            asked = joined.machines.len(),
            ?linked,
            "linked with the machines a linked machine is linked with"
        );
        Ok(joined)
    }

    /// Links with every machine the linked machine `params` names is
    /// linked with, or those of them it names, as each allows.
    async fn join(&self, params: MeshLinkAllParams) -> Result<MeshLinkAllResponse, RpcError> {
        let links = self.kept_links()?;
        let this = self.identity()?;
        let MeshLinkAllParams { machine, only, .. } = params;
        let via = match links.lookup(&machine) {
            Ok(Some(via)) => via,
            Ok(None) => return Err(not_linked(NotLinked(machine))),
            // The links are not read yet, as when the daemon just started.
            Err(_) => {
                let why = VouchRefusal::Unavailable {
                    state: LinkState::Connecting,
                };
                let names = Names {
                    machine: &machine,
                    asker: &this.name,
                    vouched: &this.name,
                };
                return Err(refused(why, &names));
            }
        };
        let names = Names {
            machine: &via.name,
            asker: &this.name,
            vouched: &this.name,
        };
        let stored = off_workers(load_links).await??;
        let via_link = stored.find(via.id.as_str()).map_err(not_linked)?;
        if let Err(why) = rho_daemon_link::machines_client::full_grant(&via_link.may_here) {
            let so = format!(
                "it takes no machine {} vouches for; link with each machine directly",
                via.name
            );
            return Err(vouch_refused(why, lowered(&this.name, &via.name, &so)));
        }
        let link = match vouch_peer(links, &via.id) {
            Ok(link) => link,
            Err(Unasked::NotLinked) => return Err(not_linked(NotLinked(machine))),
            Err(Unasked::Refused(why)) => return Err(refused(why, &names)),
        };
        let asked = match only {
            Some(only) => MeshVouchLinkParams::new().with_only(only),
            None => MeshVouchLinkParams::new(),
        };
        let vouched = match tokio::time::timeout(
            VOUCH_LINK_TIMEOUT,
            link.client.request::<MeshVouchLink>(&asked),
        )
        .await
        {
            Ok(Ok(vouched)) => vouched,
            Ok(Err(ClientError::Rpc { error, .. })) => return Err(far_error(error, &names)),
            Ok(Err(_)) => {
                let state = links.view(&via.id).state;
                return Err(refused(VouchRefusal::Unavailable { state }, &names));
            }
            Err(_) => {
                let message = no_answer(&via.name, VOUCH_LINK_TIMEOUT);
                return Err(vouch_refused(VouchRefusal::NoAnswer, message));
            }
        };
        drop(link);
        let joined = join_all(
            vouched
                .machines
                .into_iter()
                .map(|vouched| self.redeem_vouched(this.clone(), &via, vouched)),
        )
        .await;
        Ok(MeshLinkAllResponse::new(via, joined))
    }

    /// What came of the machine `vouched` names, whose answer `via` handed
    /// this machine, `this`: its link code redeemed with it, or why there
    /// was none.
    async fn redeem_vouched(
        &self,
        this: DaemonIdentity,
        via: &DaemonIdentity,
        vouched: VouchedLink,
    ) -> JoinedMachine {
        let VouchedLink {
            machine, outcome, ..
        } = vouched;
        let outcome = match outcome {
            VouchedLinkOutcome::Minted(code) => self.redeem(this, via, &machine, code).await,
            VouchedLinkOutcome::Refused {
                refusal, message, ..
            } => JoinOutcome::Refused { refusal, message },
            VouchedLinkOutcome::Failed { message, .. } => JoinOutcome::Failed { message },
            _ => JoinOutcome::Failed {
                message: format!(
                    "{} answered for {} in a way this rho doesn't know; update rho here",
                    via.name, machine.name
                ),
            },
        };
        JoinedMachine::new(machine, outcome)
    }

    /// Links this machine, `this`, with `machine` by `code`, which `via`
    /// handed over: only a code that links `machine`.
    async fn redeem(
        &self,
        this: DaemonIdentity,
        via: &DaemonIdentity,
        machine: &DaemonIdentity,
        code: MeshLinkCodeResponse,
    ) -> JoinOutcome {
        if !link::link_target(&code.pairing).is_ok_and(|(_, target)| target == machine.id) {
            return JoinOutcome::Failed {
                message: format!(
                    "{} handed over a code that doesn't link {}; nothing was linked",
                    via.name, machine.name
                ),
            };
        }
        match link_with(this, MeshLinkParams::new(code.pairing)).await {
            Ok(linked) => JoinOutcome::Linked {
                link: Box::new(self.listed(&linked)),
            },
            Err(error) => JoinOutcome::Failed {
                message: error.message,
            },
        }
    }

    /// Answers `rho/mesh/vouch_link` for `caller`, which must be a linked
    /// machine's own connection.
    pub(super) async fn vouch_for_link(
        &self,
        caller: Caller,
        params: MeshVouchLinkParams,
    ) -> Result<MeshVouchLinkResponse, RpcError> {
        const WHAT: &str = "vouch for a machine to the machines linked with this one";
        let Some(peer) = caller.bridge_peer().cloned() else {
            let message = format!(
                "only a linked machine's own connection asks {} to vouch for it",
                self.identity()?.name
            );
            let error = vouch_refused(VouchRefusal::NotALink, message);
            return log_failure(&caller, WHAT, Err(error));
        };
        let vouched = log_failure(&caller, WHAT, self.vouch_to_links(&peer, params).await)?;
        let minted: Vec<&str> = vouched
            .machines
            .iter()
            .filter(|vouched| matches!(vouched.outcome, VouchedLinkOutcome::Minted(_)))
            .map(|vouched| vouched.machine.name.as_str())
            .collect();
        tracing::info!(target: "rho_coding_agent::app::daemon_host::mesh::join",
            machine = %peer.name,
            daemon = %peer.id,
            asked = vouched.machines.len(),
            ?minted,
            "vouched for a linked machine to the machines linked with this one"
        );
        Ok(vouched)
    }

    /// Asks each machine linked with this one but `peer`, or those of them
    /// `params` names, for a link code for `peer`, all at once.
    async fn vouch_to_links(
        &self,
        peer: &DaemonIdentity,
        params: MeshVouchLinkParams,
    ) -> Result<MeshVouchLinkResponse, RpcError> {
        let links = self.kept_links()?;
        let this = self.identity()?;
        let stored = off_workers(load_links).await??;
        let link = stored.find(peer.id.as_str()).map_err(not_linked)?;
        if let Err(why) = rho_daemon_link::machines_client::full_grant(&link.may_here) {
            let so = format!(
                "it vouches for it to no machine; link {} with each machine directly",
                peer.name
            );
            return Err(vouch_refused(why, lowered(&this.name, &peer.name, &so)));
        }
        let vouched_for = link.peer.clone();
        let asked = stored
            .kept()
            .filter(|other| other.peer.id != peer.id)
            .filter(|other| {
                params
                    .only
                    .as_ref()
                    .is_none_or(|only| only.contains(&other.peer.id))
            })
            .map(|other| ask_mint(links, &this, other, &vouched_for));
        Ok(MeshVouchLinkResponse::new(join_all(asked).await))
    }

    /// Answers `rho/mesh/link/mint` for `caller`, which must be a linked
    /// machine's own connection.
    pub(super) async fn mint_vouched_link(
        &self,
        caller: Caller,
        params: MeshLinkMintParams,
    ) -> Result<MeshLinkCodeResponse, RpcError> {
        const WHAT: &str = "mint a link code for a machine a linked machine vouched for";
        let Some(peer) = caller.bridge_peer().cloned() else {
            let message = format!(
                "only a linked machine's own connection asks {} for a link code for a machine it vouches for",
                self.identity()?.name
            );
            let error = vouch_refused(VouchRefusal::NotALink, message);
            return log_failure(&caller, WHAT, Err(error));
        };
        let machine = params.machine.clone();
        let minted = log_failure(&caller, WHAT, self.mint_link_for(&peer, params).await)?;
        tracing::info!(target: "rho_coding_agent::app::daemon_host::mesh::join",
            by = %peer.name,
            by_daemon = %peer.id,
            machine = %machine.name,
            daemon = %machine.id,
            "minted a link code for a machine a linked machine vouched for"
        );
        Ok(minted)
    }

    /// Mints a link code for the machine `params` names, which only it
    /// redeems, as linked machine `peer` vouches for it.
    async fn mint_link_for(
        &self,
        peer: &DaemonIdentity,
        params: MeshLinkMintParams,
    ) -> Result<MeshLinkCodeResponse, RpcError> {
        let this = self.this_machine()?.clone();
        let identity = this.identity();
        let MeshLinkMintParams { machine, .. } = params;
        let peer = peer.clone();
        if machine.id == identity.id {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "{} vouched for this machine to itself; nothing was minted",
                    peer.name
                ),
            ));
        }
        off_workers(move || {
            let names = Names {
                machine: &identity.name,
                asker: &peer.name,
                vouched: &machine.name,
            };
            let links = load_links()?;
            let link = links.find(peer.id.as_str()).map_err(not_linked)?;
            vouch_setting::admits(vouch_setting::accepted(this.state_dir()), &link.may_here)
                .map_err(|why| refused(why, &names))?;
            if links.linking(&machine.id).is_err() {
                return Err(refused(VouchRefusal::AlreadyLinked, &names));
            }
            let paired = mint_code(Minting::VouchedLink {
                this: identity.clone(),
                machine: machine.id.clone(),
            })?;
            Ok(MeshLinkCodeResponse::new(
                paired.pairing.to_string(),
                paired.expires_at,
            ))
        })
        .await?
    }
}

/// Asks linked machine `other` over `links` for a link code for
/// `vouched_for`, which this machine, `this`, vouches for: its answer. One
/// this machine lets do less than a new link may is not asked, so a vouch
/// never hands a machine more than this one gives it.
async fn ask_mint(
    links: &Links,
    this: &DaemonIdentity,
    link: &LinkRecord,
    vouched_for: &DaemonIdentity,
) -> VouchedLink {
    let other = link.peer.clone();
    if let Err(why) = rho_daemon_link::machines_client::full_grant(&link.may_here) {
        let so = format!(
            "it vouches for no machine to it; link {} with {} directly",
            vouched_for.name, other.name
        );
        let outcome = VouchedLinkOutcome::Refused {
            refusal: why,
            message: lowered(&this.name, &other.name, &so),
        };
        return VouchedLink::new(other, outcome);
    }
    let names = Names {
        machine: &other.name,
        asker: &this.name,
        vouched: &vouched_for.name,
    };
    let refused_for = |why: VouchRefusal| VouchedLinkOutcome::Refused {
        message: worded(&why, &names),
        refusal: why,
    };
    let unavailable = || {
        refused_for(VouchRefusal::Unavailable {
            state: links.view(&other.id).state,
        })
    };
    let outcome = match vouch_peer(links, &other.id) {
        Err(Unasked::NotLinked) => unavailable(),
        Err(Unasked::Refused(why)) => refused_for(why),
        Ok(link) => {
            let asked = MeshLinkMintParams::new(vouched_for.clone());
            match supervisor::ask::<MeshLinkMint>(&link.client, &asked).await {
                None => refused_for(VouchRefusal::NoAnswer),
                Some(Ok(code)) => VouchedLinkOutcome::Minted(code),
                Some(Err(ClientError::Rpc { error, .. })) => match far_reason(&error) {
                    // A reason only a later rho there gives keeps its own
                    // words.
                    Some(VouchRefusal::Unknown) => VouchedLinkOutcome::Refused {
                        refusal: VouchRefusal::Unknown,
                        message: format!("{}: {}", other.name, error.message),
                    },
                    Some(why) => refused_for(why),
                    None => VouchedLinkOutcome::Failed {
                        message: format!("{}: {}", other.name, error.message),
                    },
                },
                Some(Err(_)) => unavailable(),
            }
        }
    };
    VouchedLink::new(other, outcome)
}

/// What the machine vouching for this one refusing `rho/mesh/vouch_link`
/// with `error` tells the person here: its own refusal, which it worded
/// for this machine already, or update rho there when it does not know the
/// call.
fn far_error(error: RpcError, names: &Names<'_>) -> RpcError {
    if VouchRefusal::of(&error).is_some() {
        return error;
    }
    match far_reason(&error) {
        Some(why) => refused(why, names),
        None => RpcError {
            message: format!("{}: {}", names.machine, error.message),
            ..error
        },
    }
}

/// That this machine, `this`, lets `other` do less than a new link may,
/// so `so`.
fn lowered(this: &str, other: &str, so: &str) -> String {
    format!("{this} lets {other} do less than a new link may, so {so}")
}

/// [`rho_protocol::ErrorCode::VouchRefused`] for `why`, worded for `names`.
fn refused(why: VouchRefusal, names: &Names<'_>) -> RpcError {
    let message = worded(&why, names);
    vouch_refused(why, message)
}

/// What a person does about `why`, which `names.machine` made no link code
/// for: link directly, update rho there, or retry once it is online.
fn worded(why: &VouchRefusal, names: &Names<'_>) -> String {
    let Names {
        machine,
        asker,
        vouched,
    } = names;
    match why {
        VouchRefusal::NotAccepted => format!(
            "{machine} doesn't accept machines vouched for by linked machines; link {vouched} with {machine} directly"
        ),
        VouchRefusal::GrantLowered => format!(
            "{machine} restricts {asker}'s access; link {vouched} with {machine} directly"
        ),
        VouchRefusal::AlreadyLinked => format!("{machine} is linked with {vouched} already"),
        VouchRefusal::NeedsUpdate => format!(
            "{machine}'s rho doesn't link machines another machine vouches for; update rho on {machine}"
        ),
        VouchRefusal::Unavailable { state } => match state {
            LinkState::Asleep { .. } => format!("{machine} is asleep; retry once it wakes"),
            // `asker` is this machine: only the one asking words this.
            LinkState::NeedsUpdate { version } if this_rho_is_older_than(version) => {
                format!("{asker}'s rho can't keep a link with {machine}; update rho on {asker}")
            }
            LinkState::NeedsUpdate { .. } => {
                format!("{machine}'s rho can't keep a link with {asker}; update rho on {machine}")
            }
            LinkState::Unlinked { .. } => format!("{machine} unlinked {asker}"),
            _ => format!(
                "{machine} is not connected with {asker} now; retry once it is online"
            ),
        },
        VouchRefusal::NoAnswer => no_answer(machine, TELL_TIMEOUT),
        _ => format!("{machine} made no link code for {vouched}"),
    }
}
