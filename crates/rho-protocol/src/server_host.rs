//! Host calls, which work on the daemon's machine for a person's frontend
//! ([`crate::methods::HOST_INFO`] and the streams they open): the
//! [`HostService`] that answers them, who made each ([`Caller`]), and
//! decoding and running them for [`crate::server_calls`], behind one of its
//! variants.

use std::{
    future::Future,
    sync::{Arc, Mutex},
};

use serde_json::Value;

use crate::methods::*;
use crate::{
    host_streams::{HostStreamWriter, HostStreams, StreamPacing},
    login_relay::LoginStream,
    server_bot::BotService,
    server_codec::{decode_params, encode_result, unsupported},
    server_control::ControlService,
    server_device::{DeviceCall, DeviceService},
    server_host_forge::{ForgeCall, ForgeService},
    server_host_fs::{FsCall, FsService},
    server_host_git::{GitCall, GitService},
    server_host_shell::{ShellCall, ShellService},
    server_in_flight::SlowClose,
    server_linked::LinkedService,
    server_mcp_status::McpStatusService,
    server_mesh::MeshService,
    server_triggers::TriggerService,
    server_worktrees::WorktreeService,
    ConnectionId, DaemonIdentity, ErrorCode, RpcError,
};

/// Who made a host call: the connection, which owns the streams the call
/// opens ([`Self::open_stream`]), and the client its hello named, for the
/// daemon's log.
#[derive(Clone, Debug)]
pub struct Caller {
    pub connection: ConnectionId,
    pub client: ClientInfo,
    streams: HostStreams,
    /// The streams this call opened, which close if it fails: the client
    /// never learns their ids, so nothing else would.
    opened: Arc<Mutex<Vec<HostStreamId>>>,
    /// Whose bridge token opened the connection, as its hello said; `None`
    /// for a connection that did not come through the bridge.
    bridged: Option<Bridged>,
    pub(crate) bridge_generation: Option<String>,
    pub(crate) frontend: bool,
    /// The role its hello declared; `None` for a caller a service's own
    /// tests made.
    pub(crate) role: Option<ClientRole>,
}

/// Whose bridge token opened a [`Caller`]'s connection: one or the other,
/// never both.
#[derive(Clone, Debug)]
enum Bridged {
    /// A paired device, by its token's name ([`Caller::bridge_device`]).
    Device(String),
    /// A linked machine ([`Caller::bridge_peer`]).
    Peer(DaemonIdentity),
}

impl Caller {
    /// A call from `connection`, whose hello named `client`, which holds no
    /// stream yet. [`crate::serve_connection`] makes the callers of the
    /// connections it serves; a service's own tests make theirs.
    pub fn new(connection: ConnectionId, client: ClientInfo) -> Self {
        Self::with_streams(connection, client, HostStreams::default())
    }

    pub(crate) fn with_streams(
        connection: ConnectionId,
        client: ClientInfo,
        streams: HostStreams,
    ) -> Self {
        Self {
            connection,
            client,
            streams,
            opened: Arc::default(),
            bridged: None,
            frontend: false,
            role: None,
            bridge_generation: None,
        }
    }

    /// The caller, on a connection the bridge opened for the device whose
    /// token is named `device`, in place of any linked machine.
    pub fn from_bridge_device(self, device: impl Into<String>) -> Self {
        Self {
            bridged: Some(Bridged::Device(device.into())),
            bridge_generation: None,
            ..self
        }
    }

    /// Opaque generation of the credential the bridge authenticated. Absent on older bridges.
    pub fn bridge_generation(&self) -> Option<&str> {
        self.bridge_device().and(self.bridge_generation.as_deref())
    }

    /// The name of the bridge token whose device opened the caller's
    /// connection: what `rho daemon serve --http` set on the connection's
    /// hello ([`crate::HelloQuery::bridge_device`]). `None` on a connection
    /// that did not come through the bridge, such as one over ssh or from
    /// this machine.
    ///
    /// The bridge sets it, replacing any value its client sent, but the
    /// daemon cannot tell the bridge's connection from another of the same
    /// user's processes, which could name any device: trust it no further
    /// than that user, who can read the bridge's tokens anyway.
    pub fn bridge_device(&self) -> Option<&str> {
        match &self.bridged {
            Some(Bridged::Device(name)) => Some(name),
            Some(Bridged::Peer(_)) | None => None,
        }
    }

    /// The caller, on a connection the bridge opened for the linked machine
    /// `peer`, whose token it holds, in place of any device.
    pub fn from_bridge_peer(self, peer: DaemonIdentity) -> Self {
        Self {
            bridged: Some(Bridged::Peer(peer)),
            ..self
        }
    }

    /// The linked machine whose token opened the caller's connection, by
    /// its daemon's id and the name this machine calls it: what
    /// `rho daemon serve --http` set on the connection's hello
    /// ([`crate::HelloQuery::bridge_peer`]). `None` on any other
    /// connection, a device's included.
    ///
    /// Such a connection may only control sessions
    /// ([`crate::ErrorCode::NotForLinkedMachines`]) and reaches the
    /// daemon's session calls through [`crate::LinkedService`]. It marks a
    /// request that came over a link, so the daemon never forwards one
    /// onto another link. Trusted as [`Self::bridge_device`] is: the bridge
    /// sets it, but any process of the same user could. It narrows what a
    /// connection may do, but for the calls it opens:
    /// [`crate::methods::MESH_DEVICE_MINT`],
    /// [`crate::methods::MESH_VOUCH_LINK`] and
    /// [`crate::methods::MESH_LINK_MINT`], which a daemon answers only for a
    /// linked machine's connection, within its own vouch rules, and
    /// [`crate::methods::MESH_UNLINK_PEER`], which only takes access away.
    pub fn bridge_peer(&self) -> Option<&DaemonIdentity> {
        match &self.bridged {
            Some(Bridged::Peer(peer)) => Some(peer),
            Some(Bridged::Device(_)) | None => None,
        }
    }

    /// Whether the bridge opened the caller's connection, for a device or
    /// a linked machine.
    pub(crate) fn is_bridged(&self) -> bool {
        self.bridged.is_some()
    }

    /// Resolves once the caller's connection closes, accepted or not: as a
    /// daemon waits for [`crate::methods::DAEMON_UPDATE_RESULT`] or the
    /// connection that started the update to go.
    pub fn left(&self) -> impl Future<Output = ()> + Send + 'static {
        self.streams.left()
    }

    /// The caller of one more call on the same connection, which has
    /// opened no stream yet.
    pub(crate) fn for_call(&self) -> Self {
        Self {
            bridged: self.bridged.clone(),
            frontend: self.frontend,
            role: self.role,
            bridge_generation: self.bridge_generation.clone(),
            ..Self::with_streams(self.connection, self.client.clone(), self.streams.clone())
        }
    }

    /// Encodes what a call of `M` answered, first closing the streams it
    /// opened if it failed.
    pub(crate) fn answer<M: Method>(
        &self,
        answer: Result<M::Result, RpcError>,
    ) -> Result<Value, RpcError> {
        encode_result::<M>(&self.settle(answer)?)
    }

    /// What a call answered, first closing the streams it opened if it
    /// failed.
    pub(crate) fn settle<T>(&self, answer: Result<T, RpcError>) -> Result<T, RpcError> {
        if answer.is_err() {
            self.close_opened();
        }
        answer
    }

    fn close_opened(&self) {
        let opened = std::mem::take(
            &mut *self
                .opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        for stream in &opened {
            self.streams.close(stream);
        }
    }

    /// Opens a stream on the caller's connection, which a host call names
    /// in its answer and then writes. The connection reads it out to the
    /// client and closes it, at the client's word or when it ends.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::TooManyHostStreams`] when the connection holds
    /// [`HOST_STREAM_LIMIT`] open; [`ErrorCode::InvalidRequest`] once it is
    /// closing.
    /// A call that fails after opening one closes it; the client never
    /// learns its id.
    pub fn open_stream(&self) -> Result<HostStreamWriter, RpcError> {
        self.open_stream_paced(StreamPacing::Bulk)
    }

    /// [`Self::open_stream`], paced as `pacing`: [`StreamPacing::Interactive`]
    /// for what a person watches as it comes, as a shell's output.
    ///
    /// # Errors
    ///
    /// As [`Self::open_stream`].
    pub fn open_stream_paced(&self, pacing: StreamPacing) -> Result<HostStreamWriter, RpcError> {
        let writer = self.streams.open(pacing)?;
        self.opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(writer.id().clone());
        Ok(writer)
    }

    /// Reads a stream of the caller's connection, as `rho/host/stream/read`
    /// does: for a service's own tests of what its streams carry.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidParams`] for a stream the connection has not
    /// open, one the most reads wait on, or one a read waits on unless
    /// this one is queued, or a read from another offset than the one the
    /// stream is at (past it, for a queued read).
    pub async fn read_stream(
        &self,
        params: HostStreamReadParams,
    ) -> Result<HostStreamReadResponse, RpcError> {
        self.streams.read(params).await
    }

    /// Refuses `stream` unless it is one of the caller's connection's open
    /// streams: stream ids repeat across connections, so one a client
    /// names must never reach another connection's.
    pub(crate) fn own_stream(&self, stream: &HostStreamId) -> Result<(), RpcError> {
        if self.streams.is_open(stream) {
            Ok(())
        } else {
            Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!("this connection has no open host stream {stream}"),
            ))
        }
    }

    /// Closes a stream of the caller's connection, if open, as
    /// `rho/host/stream/close` does.
    pub fn close_stream(&self, stream: &HostStreamId) {
        self.streams.close(stream);
    }
}

/// The daemon's answers to host calls, which [`crate::Service::host`]
/// hands out. Each method answers [`ErrorCode::MethodNotFound`] unless
/// overridden, so a daemon that works on no machine implements none.
///
/// The protocol lets only connections that declared
/// [`ClientCapability::Answer`] make host calls, before their params are
/// read. Each call runs in its own task, as a [`crate::Service`] call does,
/// but a shell's input, resizes and foreground, which the connection
/// answers in place ([`crate::ShellService`]).
/// A call that reads more than fits one answer opens a stream with
/// [`Caller::open_stream`], answers with its id, and writes it from a task
/// of its own; the connection answers `rho/host/stream/read` and
/// `rho/host/stream/close` itself.
pub trait HostService: Send + Sync {
    /// Open the exact saved branch for the first authorized read. Send a
    /// receipt only on success; stop when the connection drops the receiver.
    fn export_session(
        &self,
        _caller: Caller,
        _params: SessionExportBeginParams,
    ) -> impl Future<Output = Result<crate::TranscriptStream, RpcError>> + Send {
        unsupported(SESSION_EXPORT_BEGIN)
    }

    /// Hears who asked for `rho/daemon/restart`, just before
    /// [`crate::Service::restart`], so the daemon can log it: a person's
    /// frontend may ask on a connection whose hello was refused for its
    /// version ([`crate::RefusedConnection`]).
    fn restart_asked(&self, caller: &Caller) {
        let _ = caller;
    }

    /// Hears that a connection the daemon's shutdown closes had requests
    /// unanswered a second later: those it gave up on, as they only read,
    /// and those it still waits for. Called at most once per connection, so
    /// the daemon can log what holds its stop. It must return without
    /// waiting.
    fn closing_slowly(&self, slow: SlowClose) {
        let _ = slow;
    }

    /// Answers `rho/host/info`: what the machine is. A hello that asks for
    /// it ([`crate::methods::HelloQuery::host_info`]) waits for it in the
    /// connection's read loop, so it should answer as fast as that call
    /// would.
    fn host_info(
        &self,
        caller: Caller,
        params: HostInfoParams,
    ) -> impl Future<Output = Result<HostInfo, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(HOST_INFO)
    }

    /// What answers `rho/host/upload/*`. Closed unless explicitly provided.
    fn uploads(&self) -> &impl crate::UploadService {
        &NoHost
    }

    /// What answers `rho/fs/*`. A host that keeps this answers each with
    /// [`ErrorCode::MethodNotFound`].
    fn fs(&self) -> &impl FsService {
        &NoHost
    }

    /// What answers `rho/git/*`. A host that keeps this answers each with
    /// [`ErrorCode::MethodNotFound`].
    fn git(&self) -> &impl GitService {
        &NoHost
    }

    /// Answers `rho/daemon/update`: start updating rho on the machine,
    /// writing the updater's output to a stream it opens and names.
    fn update(
        &self,
        caller: Caller,
        params: DaemonUpdateParams,
    ) -> impl Future<Output = Result<DaemonUpdateResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DAEMON_UPDATE)
    }

    /// Answers `rho/daemon/update/result`: what the update `caller` started
    /// did, once it is over. Only after this answer, or once the connection
    /// that started it closes ([`Caller::left`]), may the daemon move onto
    /// the new rho, as the update's params said.
    fn update_result(
        &self,
        caller: Caller,
        params: DaemonUpdateResultParams,
    ) -> impl Future<Output = Result<DaemonUpdateResult, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DAEMON_UPDATE_RESULT)
    }

    /// Answers `rho/daemon/update/check`: whether a newer rho is available
    /// on the machine, and how it would install, installing nothing.
    fn update_check(
        &self,
        caller: Caller,
        params: DaemonUpdateCheckParams,
    ) -> impl Future<Output = Result<DaemonUpdateCheck, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DAEMON_UPDATE_CHECK)
    }

    /// Answers `rho/daemon/service/on`: once rho's own service on the
    /// machine is installed and on.
    fn service_on(
        &self,
        caller: Caller,
        params: DaemonServiceOnParams,
    ) -> impl Future<Output = Result<DaemonServiceOnResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DAEMON_SERVICE_ON)
    }

    /// Answers `rho/daemon/service/off`: once it is off, with the daemon
    /// and its sessions still running.
    fn service_off(
        &self,
        caller: Caller,
        params: DaemonServiceOffParams,
    ) -> impl Future<Output = Result<DaemonServiceOffResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DAEMON_SERVICE_OFF)
    }

    /// Answers `rho/daemon/service/seen`: once it is noted.
    fn service_seen(
        &self,
        caller: Caller,
        params: DaemonServiceSeenParams,
    ) -> impl Future<Output = Result<DaemonServiceSeenResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DAEMON_SERVICE_SEEN)
    }

    /// Answers `rho/daemon/network/apply`: once the daemon listens where its
    /// listen record says, or could not.
    fn network_apply(
        &self,
        caller: Caller,
        params: DaemonNetworkApplyParams,
    ) -> impl Future<Output = Result<DaemonNetworkApplyResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DAEMON_NETWORK_APPLY)
    }

    /// Answers `rho/runtime/install`: once the program `params`' runtime
    /// runs is installed on the machine and runs, or why it is not. The
    /// install goes on when `caller`'s connection ends.
    fn install_runtime(
        &self,
        caller: Caller,
        params: RuntimeInstallParams,
    ) -> impl Future<Output = Result<RuntimeInstallResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(RUNTIME_INSTALL)
    }

    /// Answers `rho/runtime/sign_in_status`: whether the agent of `params`'
    /// runtime is signed in, once its own check said.
    fn runtime_sign_in_status(
        &self,
        caller: Caller,
        params: RuntimeSignInStatusParams,
    ) -> impl Future<Output = Result<RuntimeSignInStatusResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(RUNTIME_SIGN_IN_STATUS)
    }

    /// Handles `rho/runtime/login`: start the sign-in of the agent of
    /// `params`' runtime in a task the host owns, which sends its prompts
    /// and end through the [`crate::LoginRelay`] whose
    /// [`crate::LoginStream`] this returns, as [`crate::Service::login`]
    /// does. `rho/auth/login_cancel` stops it.
    fn login_runtime(
        &self,
        caller: Caller,
        params: RuntimeLoginParams,
    ) -> impl Future<Output = Result<(RuntimeLoginResponse, LoginStream), RpcError>> + Send {
        let _ = (caller, params);
        unsupported(RUNTIME_LOGIN)
    }

    /// Handles `rho/runtime/login_code`: hand a login the code the person
    /// pasted, without waiting for how it goes. Never log the code.
    fn runtime_login_code(
        &self,
        caller: Caller,
        params: RuntimeLoginCodeParams,
    ) -> impl Future<Output = Result<RuntimeLoginCodeResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(RUNTIME_LOGIN_CODE)
    }

    /// What answers `rho/forge/*`. A host that keeps this answers each with
    /// [`ErrorCode::MethodNotFound`].
    fn forge(&self) -> &impl ForgeService {
        &NoHost
    }

    /// What answers `rho/host/shell/*`. A host that keeps this answers each
    /// with [`ErrorCode::MethodNotFound`].
    fn shell(&self) -> &impl ShellService {
        &NoHost
    }

    /// What answers `rho/device/*`, the devices paired with the daemon's
    /// WebSocket bridge. A host that keeps this answers each with
    /// [`ErrorCode::MethodNotFound`].
    fn devices(&self) -> &impl DeviceService {
        &NoHost
    }

    /// What answers `rho/mesh/*`, the machines linked with the daemon's.
    /// Not host calls, though they come from here: see
    /// [`crate::MeshService`]. A host that keeps this answers each with
    /// [`ErrorCode::MethodNotFound`].
    fn mesh(&self) -> &impl MeshService {
        &NoHost
    }

    /// What answers the session calls of a connection a linked machine
    /// opened ([`Caller::bridge_peer`]), holding them to what this machine
    /// lets it do. A host that keeps this refuses each with
    /// [`ErrorCode::NotForLinkedMachines`].
    fn linked(&self) -> &impl LinkedService {
        &NoHost
    }

    /// What answers `rho/session_control/act` for a front end on this
    /// machine: see [`crate::ControlService`]. A host that keeps this
    /// answers it with [`ErrorCode::MethodNotFound`].
    fn control(&self) -> &impl ControlService {
        &NoHost
    }

    /// Answers [`GUEST_CREATE`] for a person's frontend. Requires [`DaemonFeature::GuestHost`].
    fn guest_create(
        &self,
        caller: Caller,
        params: GuestCreateParams,
    ) -> impl Future<Output = Result<GuestCreateResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(GUEST_CREATE)
    }

    /// Answers [`GUEST_STATUS`] for a person's frontend. Requires [`DaemonFeature::GuestHost`].
    fn guest_status(
        &self,
        caller: Caller,
        params: GuestStatusParams,
    ) -> impl Future<Output = Result<GuestStatusResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(GUEST_STATUS)
    }

    /// Answers [`GUEST_REVOKE`] for a person's frontend. Requires [`DaemonFeature::GuestHost`].
    fn guest_revoke(
        &self,
        caller: Caller,
        params: GuestRevokeParams,
    ) -> impl Future<Output = Result<GuestRevokeResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(GUEST_REVOKE)
    }

    /// Answers [`GUEST_INSTALL`] for a person's frontend, once the pack is
    /// there and readable, or could not be installed
    /// ([`ErrorCode::HostCallFailed`]). Requires
    /// [`DaemonFeature::GuestPackInstall`].
    fn guest_install(
        &self,
        caller: Caller,
        params: GuestInstallParams,
    ) -> impl Future<Output = Result<GuestInstallResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(GUEST_INSTALL)
    }

    /// What answers `rho/mcp/get`: see [`crate::McpStatusService`]. A host
    /// that keeps this answers it with [`ErrorCode::MethodNotFound`].
    fn mcp_status(&self) -> &impl McpStatusService {
        &NoHost
    }

    /// What answers `rho/worktree/list` and `rho/worktree/delete`: see
    /// [`crate::WorktreeService`]. A host that keeps this answers each with
    /// [`ErrorCode::MethodNotFound`].
    fn worktrees(&self) -> &impl WorktreeService {
        &NoHost
    }

    /// What answers `rho/triggers/*`: see [`crate::TriggerService`]. A host
    /// that keeps this answers each with [`ErrorCode::MethodNotFound`].
    fn triggers(&self) -> &impl TriggerService {
        &NoHost
    }

    /// What answers `rho/bot/*`: see [`crate::BotService`]. A host that
    /// keeps this answers each with [`ErrorCode::MethodNotFound`].
    fn bot(&self) -> &impl BotService {
        &NoHost
    }
}

/// What [`crate::Service::host`] hands out unless overridden: a service
/// that works on no machine.
pub(crate) struct NoHost;

impl HostService for NoHost {}

impl FsService for NoHost {}

impl crate::UploadService for NoHost {}

impl GitService for NoHost {}

impl ForgeService for NoHost {}

impl ShellService for NoHost {}

impl DeviceService for NoHost {}

impl MeshService for NoHost {}

impl LinkedService for NoHost {}

impl ControlService for NoHost {}

impl McpStatusService for NoHost {}

impl WorktreeService for NoHost {}

impl TriggerService for NoHost {}

impl BotService for NoHost {}

/// A host call whose params decoded.
pub(crate) enum HostCall {
    GuestCreate(GuestCreateParams),
    GuestStatus(GuestStatusParams),
    GuestRevoke(GuestRevokeParams),
    GuestInstall(GuestInstallParams),
    Info(HostInfoParams),
    Read(HostStreamReadParams),
    Close(HostStreamCloseParams),
    Update(DaemonUpdateParams),
    UpdateResult(DaemonUpdateResultParams),
    UpdateCheck(DaemonUpdateCheckParams),
    ServiceOn(DaemonServiceOnParams),
    ServiceOff(DaemonServiceOffParams),
    ServiceSeen(DaemonServiceSeenParams),
    NetworkApply(DaemonNetworkApplyParams),
    InstallRuntime(RuntimeInstallParams),
    RuntimeSignInStatus(RuntimeSignInStatusParams),
    RuntimeLoginCode(RuntimeLoginCodeParams),
    Fs(FsCall),
    Git(GitCall),
    Forge(ForgeCall),
    Shell(ShellCall),
    Device(DeviceCall),
}

impl HostCall {
    /// Every method named under it is a call of the host core.
    pub(crate) const PREFIX: &str = "rho/host/";

    /// The host calls named outside a host prefix.
    const ELSEWHERE: [&str; 10] = [
        DAEMON_NETWORK_APPLY,
        DAEMON_SERVICE_ON,
        DAEMON_SERVICE_OFF,
        DAEMON_SERVICE_SEEN,
        DAEMON_UPDATE,
        DAEMON_UPDATE_RESULT,
        DAEMON_UPDATE_CHECK,
        RUNTIME_INSTALL,
        RUNTIME_SIGN_IN_STATUS,
        RUNTIME_LOGIN_CODE,
    ];

    /// Whether `method` is a host call, of any area, by its prefix, or one
    /// of [`Self::ELSEWHERE`]: the one test both dispatch and the `answer`
    /// gate read, so no method named under an area's prefix can be served
    /// ungated.
    pub(crate) fn handles(method: &str) -> bool {
        Self::ELSEWHERE.contains(&method)
            || [
                Self::PREFIX,
                FsCall::PREFIX,
                GitCall::PREFIX,
                ForgeCall::PREFIX,
                DeviceCall::PREFIX,
            ]
            .iter()
            .any(|prefix| method.starts_with(prefix))
    }

    /// Whether the connection answers the call in place, before it reads
    /// the next request: a shell's input and resizes, which must reach the
    /// shell in the order they came, and its foreground; none waits.
    pub(crate) fn in_place(&self) -> bool {
        match self {
            Self::Shell(call) => call.in_place(),
            Self::Info(_)
            | Self::Read(_)
            | Self::Close(_)
            | Self::GuestCreate(_)
            | Self::GuestStatus(_)
            | Self::GuestRevoke(_)
            | Self::GuestInstall(_)
            | Self::Update(_)
            | Self::UpdateResult(_)
            | Self::UpdateCheck(_)
            | Self::ServiceOn(_)
            | Self::ServiceOff(_)
            | Self::ServiceSeen(_)
            | Self::NetworkApply(_)
            | Self::InstallRuntime(_)
            | Self::RuntimeSignInStatus(_)
            | Self::RuntimeLoginCode(_)
            | Self::Fs(_)
            | Self::Git(_)
            | Self::Forge(_)
            | Self::Device(_) => false,
        }
    }

    /// Decodes a request for a method [`Self::handles`], or refuses another.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            GUEST_CREATE => decode_params::<GuestCreate>(params).map(Self::GuestCreate),
            GUEST_STATUS => decode_params::<GuestStatus>(params).map(Self::GuestStatus),
            GUEST_REVOKE => decode_params::<GuestRevoke>(params).map(Self::GuestRevoke),
            GUEST_INSTALL => decode_params::<GuestInstall>(params).map(Self::GuestInstall),
            HOST_INFO => decode_params::<HostInfoMethod>(params).map(Self::Info),
            HOST_STREAM_READ => decode_params::<HostStreamRead>(params).map(Self::Read),
            HOST_STREAM_CLOSE => decode_params::<HostStreamClose>(params).map(Self::Close),
            DAEMON_UPDATE => match decode_params::<DaemonUpdateMethod>(params)? {
                DaemonUpdateParams {
                    restart: UpdateRestart::Unknown,
                    ..
                } => Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "this daemon knows no such `restart`; send `when_idle` or `now`",
                )),
                params => Ok(Self::Update(params)),
            },
            DAEMON_UPDATE_RESULT => {
                decode_params::<DaemonUpdateResultMethod>(params).map(Self::UpdateResult)
            }
            DAEMON_UPDATE_CHECK => {
                decode_params::<DaemonUpdateCheckMethod>(params).map(Self::UpdateCheck)
            }
            DAEMON_SERVICE_ON => decode_params::<DaemonServiceOn>(params).map(Self::ServiceOn),
            DAEMON_SERVICE_OFF => decode_params::<DaemonServiceOff>(params).map(Self::ServiceOff),
            DAEMON_SERVICE_SEEN => {
                decode_params::<DaemonServiceSeen>(params).map(Self::ServiceSeen)
            }
            DAEMON_NETWORK_APPLY => {
                decode_params::<DaemonNetworkApply>(params).map(Self::NetworkApply)
            }
            RUNTIME_INSTALL => {
                decode_params::<RuntimeInstallMethod>(params).map(Self::InstallRuntime)
            }
            RUNTIME_SIGN_IN_STATUS => {
                decode_params::<RuntimeSignInStatus>(params).map(Self::RuntimeSignInStatus)
            }
            RUNTIME_LOGIN_CODE => {
                decode_params::<RuntimeLoginCode>(params)
                    .map(Self::RuntimeLoginCode)
                    // The decoder's own message quotes a value of the wrong
                    // type, which may be the code.
                    .map_err(|_| {
                        RpcError::new(
                            ErrorCode::InvalidParams,
                            "`login` and `code` must be strings",
                        )
                    })
            }
            method if method.starts_with(FsCall::PREFIX) => {
                FsCall::decode(method, params).map(Self::Fs)
            }
            method if method.starts_with(GitCall::PREFIX) => {
                GitCall::decode(method, params).map(Self::Git)
            }
            method if method.starts_with(ForgeCall::PREFIX) => {
                ForgeCall::decode(method, params).map(Self::Forge)
            }
            method if method.starts_with(ShellCall::PREFIX) => {
                ShellCall::decode(method, params).map(Self::Shell)
            }
            method if method.starts_with(DeviceCall::PREFIX) => {
                DeviceCall::decode(method, params).map(Self::Device)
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
        host: &impl HostService,
        caller: Caller,
    ) -> Result<Value, RpcError> {
        match self {
            Self::GuestCreate(params) => {
                encode_result::<GuestCreate>(&host.guest_create(caller, params).await?)
            }
            Self::GuestStatus(params) => {
                encode_result::<GuestStatus>(&host.guest_status(caller, params).await?)
            }
            Self::GuestRevoke(params) => {
                encode_result::<GuestRevoke>(&host.guest_revoke(caller, params).await?)
            }
            Self::GuestInstall(params) => {
                encode_result::<GuestInstall>(&host.guest_install(caller, params).await?)
            }
            Self::Info(params) => {
                let call = caller.clone();
                call.answer::<HostInfoMethod>(host.host_info(caller, params).await)
            }
            Self::Update(params) => {
                let call = caller.clone();
                call.answer::<DaemonUpdateMethod>(host.update(caller, params).await)
            }
            Self::UpdateResult(params) => encode_result::<DaemonUpdateResultMethod>(
                &host.update_result(caller, params).await?,
            ),
            Self::UpdateCheck(params) => {
                encode_result::<DaemonUpdateCheckMethod>(&host.update_check(caller, params).await?)
            }
            Self::ServiceOn(params) => {
                encode_result::<DaemonServiceOn>(&host.service_on(caller, params).await?)
            }
            Self::ServiceOff(params) => {
                encode_result::<DaemonServiceOff>(&host.service_off(caller, params).await?)
            }
            Self::ServiceSeen(params) => {
                encode_result::<DaemonServiceSeen>(&host.service_seen(caller, params).await?)
            }
            Self::NetworkApply(params) => {
                encode_result::<DaemonNetworkApply>(&host.network_apply(caller, params).await?)
            }
            Self::InstallRuntime(params) => {
                encode_result::<RuntimeInstallMethod>(&host.install_runtime(caller, params).await?)
            }
            Self::RuntimeSignInStatus(params) => encode_result::<RuntimeSignInStatus>(
                &host.runtime_sign_in_status(caller, params).await?,
            ),
            Self::RuntimeLoginCode(params) => {
                encode_result::<RuntimeLoginCode>(&host.runtime_login_code(caller, params).await?)
            }
            Self::Fs(call) => call.run(host.fs(), caller).await,
            Self::Git(call) => call.run(host.git(), caller).await,
            Self::Forge(call) => call.run(host.forge(), caller).await,
            Self::Shell(call) => call.run(host.shell(), caller).await,
            Self::Device(call) => call.run(host.devices(), caller).await,
            Self::Read(params) => {
                encode_result::<HostStreamRead>(&caller.read_stream(params).await?)
            }
            Self::Close(HostStreamCloseParams { stream }) => {
                caller.close_stream(&stream);
                encode_result::<HostStreamClose>(&HostStreamCloseResponse {})
            }
        }
    }
}
