//! The `rho/mesh/*` calls, which link this daemon with the other rho
//! daemons of the same person: the [`MeshService`] that answers them, which
//! [`crate::HostService::mesh`] hands out, and decoding and running them
//! for [`crate::server_calls`], behind one of its variants.
//!
//! They are not host calls ([`crate::server_host::HostCall`]): listing and
//! reading a grant need no capability, and some are made by the linked
//! machines themselves, whose connections are agents'. Those that
//! act for a person need [`ClientCapability::Answer`], as
//! [`crate::declared`] gates each by name.

use std::future::Future;

use serde_json::Value;

use crate::methods::*;
use crate::{
    server_codec::{decode_params, unsupported, Encoded},
    server_host::Caller,
    ErrorCode, RpcError,
};

/// The daemon's answers to `rho/mesh/*`. Each method answers
/// [`ErrorCode::MethodNotFound`] unless overridden. An implementor logs who
/// made each call that changes a link ([`Caller`]) and never logs a secret
/// it hands out or receives.
pub trait MeshService: Send + Sync {
    /// Answers `rho/mesh/link_code`: mints a one-time code that links
    /// another machine with this one, and answers the pairing string that
    /// holds it.
    fn link_code(
        &self,
        caller: Caller,
        params: MeshLinkCodeParams,
    ) -> impl Future<Output = Result<MeshLinkCodeResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_LINK_CODE)
    }

    /// Answers `rho/mesh/link`: links this machine with the one whose link
    /// code the params' pairing string holds.
    fn link(
        &self,
        caller: Caller,
        params: MeshLinkParams,
    ) -> impl Future<Output = Result<MeshLinkResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_LINK)
    }

    /// Answers `rho/mesh/list`: this machine and every machine linked with
    /// it.
    fn list(
        &self,
        caller: Caller,
        params: MeshListParams,
    ) -> impl Future<Output = Result<MeshListResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_LIST)
    }

    /// Answers `rho/mesh/unlink`: forgets a linked machine and revokes the
    /// token it reaches this one with.
    fn unlink(
        &self,
        caller: Caller,
        params: MeshUnlinkParams,
    ) -> impl Future<Output = Result<MeshUnlinkResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_UNLINK)
    }

    /// Answers `rho/mesh/grant/get`: what a linked machine may do here.
    fn grant_get(
        &self,
        caller: Caller,
        params: MeshGrantGetParams,
    ) -> impl Future<Output = Result<MeshGrantResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_GRANT_GET)
    }

    /// Answers `rho/mesh/grant/set`: changes what a linked machine may do
    /// here.
    fn grant_set(
        &self,
        caller: Caller,
        params: MeshGrantSetParams,
    ) -> impl Future<Output = Result<MeshGrantResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_GRANT_SET)
    }

    /// Answers `rho/mesh/grant/update`: changes the parts of what a linked
    /// machine may do here that the params name, leaving the rest as kept.
    fn grant_update(
        &self,
        caller: Caller,
        params: MeshGrantUpdateParams,
    ) -> impl Future<Output = Result<MeshGrantResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_GRANT_UPDATE)
    }

    /// Answers `rho/mesh/listen`: turns this machine's bridge on unless it
    /// listens already, and answers where it listens.
    fn listen(
        &self,
        caller: Caller,
        params: MeshListenParams,
    ) -> impl Future<Output = Result<MeshListenResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_LISTEN)
    }

    /// Answers `rho/mesh/rename`: renames this machine.
    fn rename(
        &self,
        caller: Caller,
        params: MeshRenameParams,
    ) -> impl Future<Output = Result<MeshRenameResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_RENAME)
    }

    /// Answers `rho/mesh/ping` at once.
    fn ping(
        &self,
        caller: Caller,
        params: MeshPingParams,
    ) -> impl Future<Output = Result<MeshPingResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_PING)
    }

    /// Answers `rho/mesh/unlinked`: the linked machine that opened the
    /// caller's connection ([`Caller::bridge_peer`]) unlinked this one, so
    /// this one forgets it too. Refuses any other connection.
    fn unlinked(
        &self,
        caller: Caller,
        params: MeshUnlinkedParams,
    ) -> impl Future<Output = Result<MeshUnlinkedResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_UNLINKED)
    }

    /// Answers `rho/mesh/grant/report`: keeps what the linked machine that
    /// opened the caller's connection ([`Caller::bridge_peer`]) lets this
    /// one do there. Refuses any other connection.
    fn grant_report(
        &self,
        caller: Caller,
        params: MeshGrantReportParams,
    ) -> impl Future<Output = Result<MeshGrantReportResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_GRANT_REPORT)
    }

    /// Answers `rho/mesh/away`: the linked machine that opened the caller's
    /// connection ([`Caller::bridge_peer`]) is going away, so this one shows
    /// it asleep, as [`crate::methods::MESH_AWAY`] says. Refuses any other
    /// connection.
    fn away(
        &self,
        caller: Caller,
        params: MeshAwayParams,
    ) -> impl Future<Output = Result<MeshAwayResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_AWAY)
    }

    /// Answers `rho/mesh/notices`: keeps the notices the linked machine
    /// that opened the caller's connection ([`Caller::bridge_peer`]) sends
    /// of its sessions, for sessions here, before it answers how far it
    /// took them. Refuses any other connection.
    fn notices(
        &self,
        caller: Caller,
        params: MeshNoticesParams,
    ) -> impl Future<Output = Result<MeshNoticesResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_NOTICES)
    }

    /// Answers `rho/mesh/device/mint`: mints a one-time code that pairs a
    /// device the linked machine that opened the caller's connection
    /// ([`Caller::bridge_peer`]) vouches for, as this machine's rules allow
    /// (see [`crate::methods::MESH_DEVICE_MINT`]), refusing each other with
    /// [`ErrorCode::VouchRefused`]. Mints only here, never on another
    /// machine.
    fn device_mint(
        &self,
        caller: Caller,
        params: MeshDeviceMintParams,
    ) -> impl Future<Output = Result<VouchedPairing, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_DEVICE_MINT)
    }

    /// Answers `rho/mesh/accept_vouched`: turns on or off whether this
    /// machine accepts devices vouched for by the machines linked with it.
    fn accept_vouched(
        &self,
        caller: Caller,
        params: MeshAcceptVouchedParams,
    ) -> impl Future<Output = Result<MeshAcceptVouchedResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_ACCEPT_VOUCHED)
    }

    /// Answers `rho/mesh/link_all`: links this machine with every machine
    /// the linked machine the params name is linked with, as each allows,
    /// asking that machine with `rho/mesh/vouch_link` and redeeming each
    /// link code it hands back directly with its machine, and answers what
    /// came of each.
    fn link_all(
        &self,
        caller: Caller,
        params: MeshLinkAllParams,
    ) -> impl Future<Output = Result<MeshLinkAllResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_LINK_ALL)
    }

    /// Answers `rho/mesh/vouch_link`: asks each machine linked with this one
    /// but the one that opened the caller's connection
    /// ([`Caller::bridge_peer`]) for a link code for it, with
    /// `rho/mesh/link/mint`, and answers what each said.
    fn vouch_link(
        &self,
        caller: Caller,
        params: MeshVouchLinkParams,
    ) -> impl Future<Output = Result<MeshVouchLinkResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_VOUCH_LINK)
    }

    /// Answers `rho/mesh/link/mint`: mints a one-time link code for the
    /// machine the linked machine that opened the caller's connection
    /// vouches for, as this machine's rules for vouches allow, refusing
    /// each other with [`ErrorCode::VouchRefused`]. Mints only here, never
    /// on another machine.
    fn link_mint(
        &self,
        caller: Caller,
        params: MeshLinkMintParams,
    ) -> impl Future<Output = Result<MeshLinkCodeResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_LINK_MINT)
    }

    /// Answers `rho/mesh/remove_everywhere`: unlinks a machine here and has
    /// every machine linked with this one unlink it too, with
    /// `rho/mesh/unlink_peer`, once each is reached.
    fn remove_everywhere(
        &self,
        caller: Caller,
        params: MeshRemoveEverywhereParams,
    ) -> impl Future<Output = Result<MeshRemoveEverywhereResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_REMOVE_EVERYWHERE)
    }

    /// Answers `rho/mesh/unlink_peer`: unlinks the machine the params name,
    /// which the linked machine that opened the caller's connection removed
    /// from every machine.
    fn unlink_peer(
        &self,
        caller: Caller,
        params: MeshUnlinkPeerParams,
    ) -> impl Future<Output = Result<MeshUnlinkedResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_UNLINK_PEER)
    }

    /// Answers `rho/mesh/device/revoke`: revokes every device of the client
    /// the params name here, as the linked machine that opened the
    /// caller's connection ([`Caller::bridge_peer`]) asks, whichever
    /// machine that is: taking access away only narrows what a device may
    /// do. Any other connection is refused.
    fn device_revoke(
        &self,
        caller: Caller,
        params: MeshDeviceRevokeParams,
    ) -> impl Future<Output = Result<MeshDeviceRevokeResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(MESH_DEVICE_REVOKE)
    }

    /// Answers `rho/mesh/shared/exchange`: takes the shared settings the
    /// linked machine that opened the caller's connection
    /// ([`Caller::bridge_peer`]) offers, as this machine's rules allow, and
    /// answers those it lacks. Refuses any other connection.
    fn shared_exchange(
        &self,
        caller: Caller,
        offered: SharedExchange,
    ) -> impl Future<Output = Result<SharedExchange, RpcError>> + Send {
        let _ = (caller, offered);
        unsupported(MESH_SHARED_EXCHANGE)
    }
}

/// A `rho/mesh/*` call whose params decoded.
pub(crate) enum MeshCall {
    LinkCode(MeshLinkCodeParams),
    Link(MeshLinkParams),
    List(MeshListParams),
    Unlink(MeshUnlinkParams),
    GrantGet(MeshGrantGetParams),
    GrantSet(MeshGrantSetParams),
    GrantUpdate(MeshGrantUpdateParams),
    Listen(MeshListenParams),
    Rename(MeshRenameParams),
    Ping(MeshPingParams),
    Unlinked(MeshUnlinkedParams),
    GrantReport(MeshGrantReportParams),
    Away(MeshAwayParams),
    Notices(MeshNoticesParams),
    DeviceMint(MeshDeviceMintParams),
    AcceptVouched(MeshAcceptVouchedParams),
    LinkAll(MeshLinkAllParams),
    VouchLink(MeshVouchLinkParams),
    LinkMint(MeshLinkMintParams),
    RemoveEverywhere(MeshRemoveEverywhereParams),
    UnlinkPeer(MeshUnlinkPeerParams),
    DeviceRevoke(MeshDeviceRevokeParams),
    SharedExchange(SharedExchange),
}

impl MeshCall {
    /// Every method named under it is a mesh call.
    pub(crate) const PREFIX: &str = "rho/mesh/";

    /// Decodes a request for a method named under [`Self::PREFIX`], or
    /// refuses one this crate does not know.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            MESH_LINK_CODE => decode_params::<MeshLinkCode>(params).map(Self::LinkCode),
            MESH_LINK => decode_params::<MeshLink>(params).map(Self::Link),
            MESH_LIST => decode_params::<MeshList>(params).map(Self::List),
            MESH_UNLINK => decode_params::<MeshUnlink>(params).map(Self::Unlink),
            MESH_GRANT_GET => decode_params::<MeshGrantGet>(params).map(Self::GrantGet),
            MESH_GRANT_SET => decode_params::<MeshGrantSet>(params).map(Self::GrantSet),
            MESH_GRANT_UPDATE => decode_params::<MeshGrantUpdate>(params).map(Self::GrantUpdate),
            MESH_LISTEN => decode_params::<MeshListen>(params).map(Self::Listen),
            MESH_RENAME => decode_params::<MeshRename>(params).map(Self::Rename),
            MESH_PING => decode_params::<MeshPing>(params).map(Self::Ping),
            MESH_UNLINKED => decode_params::<MeshUnlinked>(params).map(Self::Unlinked),
            MESH_GRANT_REPORT => decode_params::<MeshGrantReport>(params).map(Self::GrantReport),
            MESH_AWAY => decode_params::<MeshAway>(params).map(Self::Away),
            MESH_NOTICES => decode_params::<MeshNotices>(params).map(Self::Notices),
            MESH_DEVICE_MINT => decode_params::<MeshDeviceMint>(params).map(Self::DeviceMint),
            MESH_ACCEPT_VOUCHED => {
                decode_params::<MeshAcceptVouched>(params).map(Self::AcceptVouched)
            }
            MESH_LINK_ALL => decode_params::<MeshLinkAll>(params).map(Self::LinkAll),
            MESH_VOUCH_LINK => decode_params::<MeshVouchLink>(params).map(Self::VouchLink),
            MESH_LINK_MINT => decode_params::<MeshLinkMint>(params).map(Self::LinkMint),
            MESH_REMOVE_EVERYWHERE => {
                decode_params::<MeshRemoveEverywhere>(params).map(Self::RemoveEverywhere)
            }
            MESH_UNLINK_PEER => decode_params::<MeshUnlinkPeer>(params).map(Self::UnlinkPeer),
            MESH_DEVICE_REVOKE => decode_params::<MeshDeviceRevoke>(params).map(Self::DeviceRevoke),
            MESH_SHARED_EXCHANGE => {
                decode_params::<MeshSharedExchange>(params).map(Self::SharedExchange)
            }
            method => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown method {method}"),
            )),
        }
    }

    /// Runs the call, which `caller` made, returning its answer.
    pub(crate) async fn run(
        self,
        mesh: &impl MeshService,
        caller: Caller,
    ) -> Result<Encoded, RpcError> {
        let call = caller.clone();
        match self {
            Self::LinkCode(params) => {
                call.answer::<MeshLinkCode>(mesh.link_code(caller, params).await)
            }
            Self::Link(params) => call.answer::<MeshLink>(mesh.link(caller, params).await),
            Self::List(params) => call.answer::<MeshList>(mesh.list(caller, params).await),
            Self::Unlink(params) => call.answer::<MeshUnlink>(mesh.unlink(caller, params).await),
            Self::GrantGet(params) => {
                call.answer::<MeshGrantGet>(mesh.grant_get(caller, params).await)
            }
            Self::GrantSet(params) => {
                call.answer::<MeshGrantSet>(mesh.grant_set(caller, params).await)
            }
            Self::GrantUpdate(params) => {
                call.answer::<MeshGrantUpdate>(mesh.grant_update(caller, params).await)
            }
            Self::Listen(params) => call.answer::<MeshListen>(mesh.listen(caller, params).await),
            Self::Rename(params) => call.answer::<MeshRename>(mesh.rename(caller, params).await),
            Self::Ping(params) => call.answer::<MeshPing>(mesh.ping(caller, params).await),
            Self::Unlinked(params) => {
                call.answer::<MeshUnlinked>(mesh.unlinked(caller, params).await)
            }
            Self::GrantReport(params) => {
                call.answer::<MeshGrantReport>(mesh.grant_report(caller, params).await)
            }
            Self::Away(params) => call.answer::<MeshAway>(mesh.away(caller, params).await),
            Self::Notices(params) => call.answer::<MeshNotices>(mesh.notices(caller, params).await),
            Self::DeviceMint(params) => {
                call.answer::<MeshDeviceMint>(mesh.device_mint(caller, params).await)
            }
            Self::AcceptVouched(params) => {
                call.answer::<MeshAcceptVouched>(mesh.accept_vouched(caller, params).await)
            }
            Self::LinkAll(params) => {
                call.answer::<MeshLinkAll>(mesh.link_all(caller, params).await)
            }
            Self::VouchLink(params) => {
                call.answer::<MeshVouchLink>(mesh.vouch_link(caller, params).await)
            }
            Self::LinkMint(params) => {
                call.answer::<MeshLinkMint>(mesh.link_mint(caller, params).await)
            }
            Self::RemoveEverywhere(params) => {
                call.answer::<MeshRemoveEverywhere>(mesh.remove_everywhere(caller, params).await)
            }
            Self::UnlinkPeer(params) => {
                call.answer::<MeshUnlinkPeer>(mesh.unlink_peer(caller, params).await)
            }
            Self::DeviceRevoke(params) => {
                call.answer::<MeshDeviceRevoke>(mesh.device_revoke(caller, params).await)
            }
            Self::SharedExchange(offered) => {
                call.answer::<MeshSharedExchange>(mesh.shared_exchange(caller, offered).await)
            }
        }
    }
}
