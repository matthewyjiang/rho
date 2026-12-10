//! Linking a new machine with every machine one is linked with
//! (`docs/mesh.md`, "Linking a new machine with all of them"), on each of
//! the three machines it takes.
//!
//! On the new machine, nas, `rho/mesh/link_all` ([`Mesh::join_all`]), a
//! person's call: nas asks the linked machine the person named, A, with
//! `rho/mesh/vouch_link`, which nas sends for nothing else, then redeems
//! each link code A hands back directly with that code's machine, as
//! `rho/mesh/link` redeems any, so each link is made whole or not at all,
//! with what a new link may do on both sides.
//!
//! On A, `rho/mesh/vouch_link` ([`Mesh::vouch_for_link`]): only nas's own
//! connection asks, and only while A lets nas do all a new link may, so a
//! machine A trusts less than that gets no vouch to the others. A asks each
//! of its other links at once with `rho/mesh/link/mint`, each once its link
//! hello names [`DaemonFeature::JoinOnce`] and within [`TELL_TIMEOUT`], and
//! hands back what each answered. It keeps nothing of the join.
//!
//! On each of those, B, `rho/mesh/link/mint` ([`Mesh::mint_vouched_link`]):
//! only A's own connection asks, and only as B's setting and its grant to A
//! allow, the rule a vouched device is held to ([`vouch_setting::admits`]).
//! B mints an ordinary link code that only nas's daemon id redeems, and
//! none for a machine it is linked with already. B passes no vouch on.

use std::time::Duration;

use futures_util::future::join_all;
use rho_protocol::{
    methods::{MeshLinkMint, MeshVouchLink, MESH_VOUCH_LINK},
    Caller, ClientError, DaemonFeature, DaemonIdentity, ErrorCode, JoinOutcome, JoinedMachine,
    LinkGrant, LinkState, MeshLinkAllParams, MeshLinkAllResponse, MeshLinkCodeResponse,
    MeshLinkMintParams, MeshLinkParams, MeshVouchLinkParams, MeshVouchLinkResponse, RpcError,
    VouchRefusal, VouchedLink, VouchedLinkOutcome,
};

use super::{link_with, load_links, not_linked, Mesh};
use crate::app::{
    daemon_host::{
        auth::off_workers,
        bridge_calls::{log_failure, mint_code},
    },
    daemon_http::device_pair::Minting,
    mesh::{
        link,
        store::NotLinked,
        supervisor::{self, LinkUnavailable, Links, TELL_TIMEOUT},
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

/// The machines a refusal is worded about: the one that made no link
/// code, the one that vouched, and the one vouched for.
struct Names<'a> {
    machine: &'a str,
    via: &'a str,
    vouched: &'a str,
}

impl Mesh {
    /// Answers `rho/mesh/link_all`, on the machine joining.
    pub(super) async fn join_all(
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
        tracing::info!(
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
        let links = self.links().ok_or_else(no_links)?;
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
                    via: &this.name,
                    vouched: &this.name,
                };
                return Err(refused(why, &names));
            }
        };
        let names = Names {
            machine: &via.name,
            via: &this.name,
            vouched: &this.name,
        };
        let unavailable = || {
            let state = links.view(&via.id).state;
            refused(VouchRefusal::Unavailable { state }, &names)
        };
        let link = match links.link(&via.id) {
            Ok(link) => link,
            Err(LinkUnavailable::NotLinked(_)) => return Err(not_linked(NotLinked(machine))),
            Err(_) => return Err(unavailable()),
        };
        if !link
            .client
            .daemon_features()
            .contains(&DaemonFeature::JoinOnce)
        {
            return Err(refused(VouchRefusal::NeedsUpdate, &names));
        }
        let asked = MeshVouchLinkParams::new(only);
        let vouched = match tokio::time::timeout(
            VOUCH_LINK_TIMEOUT,
            link.client.request::<MeshVouchLink>(&asked),
        )
        .await
        {
            Ok(Ok(vouched)) => vouched,
            Ok(Err(ClientError::Rpc { error, .. })) => return Err(far_error(error, &names)),
            Ok(Err(_)) => return Err(unavailable()),
            Err(_) => {
                let message = format!(
                    "{} did not answer within {} seconds; ask again once it is online",
                    via.name,
                    VOUCH_LINK_TIMEOUT.as_secs()
                );
                return Err(refusal(VouchRefusal::NoAnswer, message));
            }
        };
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
        let peer = Self::calling_machine(&caller, MESH_VOUCH_LINK)?.clone();
        let vouched = log_failure(
            &caller,
            "vouch for a machine to the machines linked with this one",
            self.vouch_link(&peer, params).await,
        )?;
        let minted: Vec<&str> = vouched
            .machines
            .iter()
            .filter(|vouched| matches!(vouched.outcome, VouchedLinkOutcome::Minted(_)))
            .map(|vouched| vouched.machine.name.as_str())
            .collect();
        tracing::info!(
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
    async fn vouch_link(
        &self,
        peer: &DaemonIdentity,
        params: MeshVouchLinkParams,
    ) -> Result<MeshVouchLinkResponse, RpcError> {
        let links = self.links().ok_or_else(no_links)?;
        let this = self.identity()?;
        let stored = off_workers(load_links).await??;
        let link = stored.find(peer.id.as_str()).map_err(not_linked)?;
        if link.may_here != LinkGrant::default() {
            return Err(refusal(
                VouchRefusal::GrantLowered,
                format!(
                    "{} lets {} do less than a new link may, so it vouches for it to no machine; link {} with each machine directly",
                    this.name, peer.name, peer.name
                ),
            ));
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
            .map(|other| ask_mint(links, &this, other.peer.clone(), &vouched_for));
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
        let this = self.this_machine()?.clone();
        let identity = this.identity();
        let MeshLinkMintParams { machine, .. } = params;
        let Some(peer) = caller.bridge_peer().cloned() else {
            let names = Names {
                machine: &identity.name,
                via: "a linked machine",
                vouched: &machine.name,
            };
            return log_failure(&caller, WHAT, Err(refused(VouchRefusal::NotALink, &names)));
        };
        if machine.id == identity.id {
            let error = RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "{} vouched for this machine to itself; nothing was minted",
                    peer.name
                ),
            );
            return log_failure(&caller, WHAT, Err(error));
        }
        let (vouched_by, vouched_for) = (peer.id.clone(), machine.clone());
        let via = peer.name.clone();
        let minted = off_workers(move || {
            let names = Names {
                machine: &identity.name,
                via: &via,
                vouched: &vouched_for.name,
            };
            let links = load_links()?;
            let link = links.find(vouched_by.as_str()).map_err(not_linked)?;
            vouch_setting::admits(vouch_setting::accepted(this.state_dir()), &link.may_here)
                .map_err(|why| refused(why, &names))?;
            if links.linking(&vouched_for.id).is_err() {
                return Err(refused(VouchRefusal::AlreadyLinked, &names));
            }
            let paired = mint_code(Minting::VouchedLink {
                this: identity.clone(),
                machine: vouched_for.id.clone(),
            })?;
            Ok(MeshLinkCodeResponse::new(
                paired.pairing.to_string(),
                paired.expires_at,
            ))
        })
        .await?;
        let minted = log_failure(&caller, WHAT, minted)?;
        tracing::info!(
            by = %peer.name,
            by_daemon = %peer.id,
            machine = %machine.name,
            daemon = %machine.id,
            "minted a link code for a machine a linked machine vouched for"
        );
        Ok(minted)
    }
}

/// Asks linked machine `other` over `links` for a link code for
/// `vouched_for`, which this machine, `this`, vouches for: its answer.
async fn ask_mint(
    links: &Links,
    this: &DaemonIdentity,
    other: DaemonIdentity,
    vouched_for: &DaemonIdentity,
) -> VouchedLink {
    let names = Names {
        machine: &other.name,
        via: &this.name,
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
    let outcome = match links.link(&other.id) {
        Err(_) => unavailable(),
        Ok(link)
            if !link
                .client
                .daemon_features()
                .contains(&DaemonFeature::JoinOnce) =>
        {
            refused_for(VouchRefusal::NeedsUpdate)
        }
        Ok(link) => {
            let asked = MeshLinkMintParams::new(vouched_for.clone());
            match supervisor::ask::<MeshLinkMint>(&link.client, &asked).await {
                None => refused_for(VouchRefusal::NoAnswer),
                Some(Ok(code)) => VouchedLinkOutcome::Minted(code),
                Some(Err(ClientError::Rpc { error, .. })) => match VouchRefusal::of(&error) {
                    // A reason a later rho there gives keeps its own words.
                    Some(VouchRefusal::Unknown) | None
                        if matches!(
                            error.error_code(),
                            Some(ErrorCode::NotForLinkedMachines | ErrorCode::MethodNotFound)
                        ) =>
                    {
                        refused_for(VouchRefusal::NeedsUpdate)
                    }
                    Some(VouchRefusal::Unknown) | None => VouchedLinkOutcome::Failed {
                        message: format!("{}: {}", other.name, error.message),
                    },
                    Some(why) => refused_for(why),
                },
                Some(Err(_)) => unavailable(),
            }
        }
    };
    VouchedLink::new(other, outcome)
}

/// What the machine vouching for this one refusing `rho/mesh/vouch_link`
/// with `error` tells the person here: its own refusal, in its words, or
/// update rho there when it does not know the call.
fn far_error(error: RpcError, names: &Names<'_>) -> RpcError {
    if VouchRefusal::of(&error).is_some() {
        return error;
    }
    match error.error_code() {
        Some(ErrorCode::NotForLinkedMachines | ErrorCode::MethodNotFound) => {
            refused(VouchRefusal::NeedsUpdate, names)
        }
        _ => RpcError {
            message: format!("{}: {}", names.machine, error.message),
            ..error
        },
    }
}

fn no_links() -> RpcError {
    RpcError::new(
        ErrorCode::InternalError,
        "this daemon keeps no links to link machines over",
    )
}

/// [`ErrorCode::VouchRefused`] for `why`, worded for `names`.
fn refused(why: VouchRefusal, names: &Names<'_>) -> RpcError {
    let message = worded(&why, names);
    refusal(why, message)
}

/// [`ErrorCode::VouchRefused`] for `why`, saying `message`.
fn refusal(why: VouchRefusal, message: String) -> RpcError {
    let error = RpcError::new(ErrorCode::VouchRefused, message);
    match serde_json::to_value(&why) {
        Ok(data) => error.with_data(data),
        Err(_) => error,
    }
}

/// What a person does about `why`, which `names.machine` made no link code
/// for: link directly, update rho there, or ask again once it is online.
fn worded(why: &VouchRefusal, names: &Names<'_>) -> String {
    let Names {
        machine,
        via,
        vouched,
    } = names;
    match why {
        VouchRefusal::NotAccepted => format!(
            "{machine} doesn't accept machines vouched for by linked machines; link {vouched} with {machine} directly"
        ),
        VouchRefusal::GrantLowered => format!(
            "{machine} lets {via} do less than a new link may, so it takes no machine {via} vouches for; link {vouched} with {machine} directly"
        ),
        VouchRefusal::AlreadyLinked => format!("{machine} is linked with {vouched} already"),
        VouchRefusal::NotALink => format!(
            "only a linked machine's own connection asks {machine} for a link code for a machine it vouches for"
        ),
        VouchRefusal::NeedsUpdate => format!(
            "{machine}'s rho doesn't link machines another machine vouches for; update rho on {machine}"
        ),
        VouchRefusal::Unavailable { state } => match state {
            LinkState::Asleep { .. } => format!("{machine} is asleep; ask again once it wakes"),
            LinkState::NeedsUpdate { .. } => {
                format!("{machine}'s rho can't keep a link with {via}; update rho on {machine}")
            }
            LinkState::Unlinked { .. } => format!("{machine} unlinked {via}"),
            _ => format!("{machine} is not connected with {via} now; ask again once it is online"),
        },
        VouchRefusal::NoAnswer => format!(
            "{machine} did not answer within {} seconds; ask again once it is online",
            TELL_TIMEOUT.as_secs()
        ),
        _ => format!("{machine} made no link code for {vouched}"),
    }
}
