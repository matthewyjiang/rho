//! How a daemon connection routes each request: the handshake and the
//! protocol's own answers in place, the rest to the [`Service`].

use serde::Deserialize as _;
use serde_json::Value;

use crate::methods::*;
use crate::{
    compression_switch::Switch,
    declared::{hello_protocol, Declared, Opener},
    host_streams::HostStreams,
    server::Service,
    server_calls::ServiceCall,
    server_codec::{decode_params, encode},
    server_compression::{self, Compressing, SLOTS},
    server_host::Caller,
    server_settings::WatchRequest,
    server_streams::{AttachRequest, StreamRequest},
    server_upload::UploadCall,
    BuildSkew, CompressionDeclined, ConnectionId, ErrorCode, RefusedConnection, RpcError,
    VersionFix, VersionMismatch, VersionRefusal, PROTOCOL_VERSION,
};

/// One connection, `this`, whose host calls open `streams`, and where its
/// handshake stands.
pub(crate) struct Connection {
    this: ConnectionId,
    streams: HostStreams,
    state: Handshake,
    limits_environment: Option<ClientEnvironment>,
    /// What its accepted hello said ([`HelloQuery::hooks_setting`]).
    knows_hooks_setting: bool,
}

/// Where a connection's handshake stands.
enum Handshake {
    AwaitingHello,
    /// Its hello was refused for its version, the daemon being the older
    /// side, and came from this caller, a person's frontend that declared
    /// `answer`: it may update or restart the daemon before another hello
    /// ([`REFUSED_METHODS`]).
    Refused(Caller),
    /// Its hello was accepted, declaring this, from this caller.
    Ready(Declared, Caller),
}

/// What a [`Handshake::Refused`] connection serves besides another hello: updating
/// and restarting the daemon, checking for an update, and the streams the
/// update opens. Each is made, as every host call is, only by a person's
/// frontend that declared `answer`, and each speaks a shape that only ever
/// gains optional fields,
/// since the two sides' protocols differ: the schema lists them
/// (`x-rho-refused-methods`), and `scripts/check_protocol_compat.py` holds
/// them to that with the handshake.
pub(crate) const REFUSED_METHODS: [&str; 6] = [
    DAEMON_RESTART,
    DAEMON_UPDATE,
    DAEMON_UPDATE_CHECK,
    DAEMON_UPDATE_RESULT,
    HOST_STREAM_CLOSE,
    HOST_STREAM_READ,
];

/// Where one request's answer comes from.
pub(crate) enum Route {
    /// The protocol accepted the handshake from `client` and answers it in
    /// place, once the service heard of it, compressing what follows when
    /// it holds a slot to, or telling the service why it declined. With
    /// `host_reader`, the caller whose hello asked for the daemon's
    /// machine, the answer carries it once the host read it. Boxed for
    /// `clippy::large_enum_variant`.
    Hello {
        answer: Box<HelloAnswer>,
        host_reader: Option<Caller>,
        client: ClientInfo,
        compression: Result<Option<Compressing>, CompressionDeclined>,
        /// The connection's caller, when its hello named a bridge device.
        bridged: Option<Caller>,
    },
    /// The service answers it for this caller, in its own task or as its
    /// [`crate::server_read::Schedule`] says. Boxed for
    /// `clippy::large_enum_variant`: a call can carry a session's setup.
    Call(Box<ServiceCall>, Caller),
    /// A request the service answers in its own task, after which the
    /// connection keeps sending: an attach or observe, a login, a watched
    /// read, a job list, or a browser watch.
    Stream(StreamRequest),
    Export(Result<crate::server_export::ExportCall, RpcError>, Caller),
    Upload(UploadCall, Value, Caller),
    /// `rho/session/detach`: the connection stops that session's forwarder
    /// and answers in place.
    Detach(SessionDetachParams),
}

impl Connection {
    /// Connection `this`, awaiting its hello, whose host calls will open
    /// `streams`.
    pub(crate) fn new(this: ConnectionId, streams: HostStreams) -> Self {
        Self {
            this,
            streams,
            state: Handshake::AwaitingHello,
            limits_environment: None,
            knows_hooks_setting: false,
        }
    }

    /// Answers the handshake, protocol errors, and detaches in place, and
    /// hands attaches and the other service methods on.
    ///
    /// A hello from an incompatible client is refused, which leaves the
    /// connection awaiting one, or, from a person's frontend that declared
    /// `answer` to an older daemon, refused: it may then update or restart
    /// the daemon ([`REFUSED_METHODS`]). A refused newer client is told what
    /// restarting this daemon would cost, from [`Service::refused_newer`],
    /// and so is an accepted client of another build than `info`'s, from
    /// [`Service::skewed`]. A hello declaring a capability its role may not
    /// is refused too, and a method that needs a capability the hello did
    /// not declare is refused before its params are read, so the service
    /// never hears it ([`Declared`]).
    pub(crate) fn route(
        &mut self,
        method: &str,
        params: Option<Value>,
        info: &DaemonInfo,
        service: &impl Service,
    ) -> Result<Route, RpcError> {
        if method == HELLO && !matches!(self.state, Handshake::Ready(..)) {
            return self.hello(params, info, service);
        }
        match (&self.state, method) {
            (Handshake::Refused(caller), method) if REFUSED_METHODS.contains(&method) => {
                let call = ServiceCall::decode(method, params)?;
                Ok(Route::Call(Box::new(call), caller.for_call()))
            }
            (Handshake::AwaitingHello | Handshake::Refused(_), method) => Err(RpcError::new(
                ErrorCode::HandshakeRequired,
                format!("send {HELLO} before {method}"),
            )),
            (Handshake::Ready(..), HELLO) => Err(RpcError::new(
                ErrorCode::InvalidRequest,
                format!("{HELLO} was already accepted on this connection"),
            )),
            (Handshake::Ready(declared, caller), method) => {
                declared.permit(method)?;
                if let Some(call) = UploadCall::for_method(method) {
                    return Ok(Route::Upload(
                        call,
                        params.unwrap_or_default(),
                        caller.for_call(),
                    ));
                }
                match method {
                    SESSION_EXPORT_BEGIN | SESSION_EXPORT_READ | SESSION_EXPORT_CLOSE => {
                        declared.permit(SESSION_OBSERVE)?;
                        let call = crate::server_export::ExportCall::decode(method, params);
                        Ok(Route::Export(call, caller.for_call()))
                    }
                    SESSION_ATTACH => {
                        let mut query = decode_params::<SessionAttachQueried>(params)?;
                        if self.knows_hooks_setting {
                            let environment = &mut query.params.environment;
                            *environment = std::mem::take(environment).knowing_hooks_setting();
                        }
                        declared.permit_setup(&query.params.setup)?;
                        let request = AttachRequest::Attach(Box::new(query));
                        Ok(Route::Stream(StreamRequest::Attach(
                            request,
                            caller.for_call(),
                        )))
                    }
                    SESSION_OBSERVE => {
                        decode_params::<SessionObserveQueried>(params).map(|query| {
                            let request = AttachRequest::Observe(query);
                            Route::Stream(StreamRequest::Attach(request, caller.for_call()))
                        })
                    }
                    SESSION_DETACH => decode_params::<SessionDetach>(params).map(Route::Detach),
                    PROVIDER_SETUP => decode_params::<ProviderSetup>(params).map(|params| {
                        Route::Stream(StreamRequest::ProviderSetup(Box::new(params)))
                    }),
                    AUTH_LOGIN => decode_params::<AuthLogin>(params)
                        .map(|params| Route::Stream(StreamRequest::Login(params))),
                    MCP_LOGIN => decode_params::<McpLogin>(params)
                        .map(|params| Route::Stream(StreamRequest::McpLogin(params))),
                    RUNTIME_LOGIN => decode_params::<RuntimeLogin>(params).map(|params| {
                        Route::Stream(StreamRequest::RuntimeLogin(params, caller.for_call()))
                    }),
                    SHARED_GET => decode_params::<SharedGet>(params).map(|params| {
                        Route::Stream(StreamRequest::Watch(WatchRequest::Shared(params)))
                    }),
                    CONFIG_GET => decode_params::<ConfigGet>(params).map(|params| {
                        Route::Stream(StreamRequest::Watch(WatchRequest::Config(params)))
                    }),
                    MODEL_LIST => decode_params::<ModelListMethod>(params).map(|params| {
                        if caller.bridge_device().is_none() && declared.permit(LIMITS_READ).is_ok()
                        {
                            self.limits_environment =
                                service.limits_environment(&params.environment);
                        }
                        Route::Stream(StreamRequest::Watch(WatchRequest::Models(params)))
                    }),
                    TRIGGERS_LIST => decode_params::<TriggersList>(params)
                        .map(|params| Route::Stream(StreamRequest::Triggers(params))),
                    BOT_GET => decode_params::<BotGet>(params)
                        .map(|params| Route::Stream(StreamRequest::Bot(params))),
                    USAGE_HISTORY_READ => {
                        declared.permit(SESSION_NEW)?;
                        declared.permit(SESSION_PROMPT)?;
                        let params = params.filter(|value| value["period"].is_string());
                        let query = decode_params::<UsageHistoryRead>(params).map_err(|_| {
                            RpcError::new(ErrorCode::InvalidParams, "invalid usage history request")
                        })?;
                        Ok(Route::Call(
                            Box::new(ServiceCall::ReadUsageHistory(query)),
                            caller.for_call(),
                        ))
                    }
                    LIMITS_READ => {
                        if caller.bridge_device().is_some() {
                            declared.permit(MODEL_LIST)?;
                            declared.permit(SESSION_NEW)?;
                            declared.permit(SESSION_PROMPT)?;
                        }
                        let mut query = decode_params::<LimitsRead>(params).map_err(|_| {
                            RpcError::new(ErrorCode::InvalidParams, "invalid limits request")
                        })?;
                        if caller.bridge_device().is_some() && query.include_direct {
                            query.include_direct = declared.permit(HOST_SHELL_OPEN).is_ok()
                                && declared.permit(SESSION_ANSWER).is_ok();
                        }
                        let models = match query.scope {
                            LimitsScope::Models => self.limits_environment.clone(),
                            LimitsScope::Stored | LimitsScope::Unknown => None,
                        };
                        Ok(Route::Call(
                            Box::new(ServiceCall::ReadLimits(query, models)),
                            caller.for_call(),
                        ))
                    }
                    JOB_LIST => decode_params::<JobListQueried>(params)
                        .map(|query| Route::Stream(StreamRequest::Jobs(query, caller.for_call()))),
                    BROWSER_WATCH => decode_params::<BrowserWatch>(params)
                        .map(|params| Route::Stream(StreamRequest::BrowserWatch(params))),
                    method => {
                        let mut call = ServiceCall::decode(method, params)?;
                        if self.knows_hooks_setting {
                            call.know_hooks_setting();
                        }
                        match &call {
                            ServiceCall::ConfigureSession(params) => {
                                declared.permit_change(&params.change)?
                            }
                            ServiceCall::NewSession(query) => {
                                declared.permit_setup(&query.params.setup)?
                            }
                            ServiceCall::ForkSession(params) => {
                                declared.permit_setup(&params.setup)?
                            }
                            ServiceCall::ListProviders(params) if params.setup => {
                                declared.permit(PROVIDER_SETUP)?
                            }
                            ServiceCall::ListRuntimes(params) => {
                                declared.permit_runtime_list(params)?
                            }
                            _ => {}
                        }
                        Ok(Route::Call(Box::new(call), caller.for_call()))
                    }
                }
            }
        }
    }

    /// Answers a hello: accepts it, leaving the connection ready, or
    /// refuses it, leaving the connection awaiting another, or refused when
    /// the daemon is the older side and a person's frontend declaring
    /// `answer` sent it.
    fn hello(
        &mut self,
        params: Option<Value>,
        info: &DaemonInfo,
        service: &impl Service,
    ) -> Result<Route, RpcError> {
        // A hello it does not accept leaves it awaiting another, whatever an
        // earlier one allowed.
        self.state = Handshake::AwaitingHello;
        // The version is read first and alone, so a client of another
        // version hears that, not that the rest of its hello is one this
        // daemon cannot read.
        let client = hello_protocol(params.as_ref())?;
        if let Some(mismatch) = VersionMismatch::between(PROTOCOL_VERSION, client) {
            // Only restarting or updating the daemon helps a client newer
            // than it.
            let (restart, refused) = match mismatch.fix {
                VersionFix::RestartDaemon => (
                    Some(service.refused_newer(client)),
                    refused_frontend(params.as_ref()),
                ),
                VersionFix::UpdateClient => (None, None),
            };
            let connection = refused.map(|client| {
                let caller = Caller::with_streams(self.this, client, self.streams.clone());
                self.state = Handshake::Refused(caller);
                let features = service.features();
                RefusedConnection::new(features.contains(&DaemonFeature::DaemonUpdate), true)
                    .with_update_check(features.contains(&DaemonFeature::DaemonUpdateCheck))
            });
            let mismatch = VersionRefusal::new(
                VersionMismatch {
                    restart,
                    ..mismatch
                },
                connection,
            );
            return Err(
                RpcError::new(ErrorCode::VersionMismatch, mismatch.to_string())
                    .with_data(encode(&mismatch)?),
            );
        }
        let offer = server_compression::offer(params.as_ref());
        // Read leniently, as the offer is: only `true` asks.
        let wants_host_info = params
            .as_ref()
            .and_then(|params| params.get("host_info"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // Read leniently as well: only `true` says so.
        let knows_hooks_setting = params
            .as_ref()
            .and_then(|params| params.get("hooks_setting"))
            == Some(&Value::Bool(true));
        // Read leniently too: a value that is not a string names nothing.
        let generation = params
            .as_ref()
            .and_then(|p| p.get("bridge_generation"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let bridge_device = params
            .as_ref()
            .and_then(|params| params.get("bridge_device"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        // Read strictly: one the daemon cannot read must not leave the
        // connection a client's, which may do more. `null` names none, as
        // the schema allows.
        let bridge_peer = params
            .as_ref()
            .and_then(|params| params.get("bridge_peer"))
            .filter(|peer| !peer.is_null())
            .map(|peer| {
                DaemonIdentity::deserialize(peer).map_err(|error| {
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        format!("the hello's bridge_peer is not a linked machine: {error}"),
                    )
                })
            })
            .transpose()?;
        let opener = match (&bridge_peer, &bridge_device) {
            (Some(_), _) => Opener::LinkedMachine,
            (None, Some(_)) => Opener::Device,
            (None, None) => Opener::Client,
        };
        let hello = decode_params::<Hello>(params)?;
        let build = hello.build.clone();
        let (declared, client) = Declared::accept(hello, opener)?;
        let skew = build
            .filter(|build| *build != info.build)
            .map(|build| BuildSkew {
                restart: service.skewed(&client, &build),
            });
        let response = HelloResponse {
            protocol: PROTOCOL_VERSION,
            daemon: info.clone(),
            skew,
        };
        // Only to a connection that may make `rho/host/info` itself.
        let reads_host = wants_host_info && declared.permit(HOST_INFO).is_ok();
        let mut answer = HelloAnswer::new(response, service.features());
        answer.identity = service.identity();
        let compression = server_compression::choose(&offer, Switch::from_env(), &SLOTS);
        if let Ok(Some(_)) = compression {
            answer = answer.with_compression(Compression::Zstd);
        }
        let mut caller = Caller::with_streams(self.this, client.clone(), self.streams.clone());
        caller.frontend = declared.permit(HOST_INFO).is_ok();
        caller.role = Some(declared.role());
        // A linked machine's connection is no device's, whatever the hello
        // also says.
        match (bridge_peer, bridge_device) {
            (Some(peer), _) => caller = caller.from_bridge_peer(peer),
            (None, Some(device)) => {
                caller = caller.from_bridge_device(device);
                caller.bridge_generation = generation;
            }
            (None, None) => {}
        }
        let host_reader = reads_host.then(|| caller.for_call());
        let bridged = caller.is_bridged().then(|| caller.for_call());
        self.knows_hooks_setting = knows_hooks_setting;
        self.state = Handshake::Ready(declared, caller);
        Ok(Route::Hello {
            answer: Box::new(answer),
            host_reader,
            client,
            compression,
            bridged,
        })
    }
}

impl ServiceCall {
    /// Marks the environment of a call that opens or prompts a session, or
    /// lists the hooks one would load, as from a client that knows the
    /// daemon's hooks setting ([`HelloQuery::hooks_setting`]).
    fn know_hooks_setting(&mut self) {
        let environment = match self {
            Self::NewSession(query) => &mut query.params.environment,
            Self::ForkSession(params) => &mut params.environment,
            Self::PromptSession(query) => &mut query.params.environment,
            Self::ControlAct(params) => &mut params.environment,
            Self::ListHooks(params) => &mut params.environment,
            Self::Status
            | Self::Stop
            | Self::Restart
            | Self::Replace(_)
            | Self::PromptSent(_)
            | Self::CancelSession(_)
            | Self::SteerSession(_)
            | Self::UnsteerSession(_)
            | Self::AnswerSession(_)
            | Self::AnswerQuestion(_)
            | Self::AnswerQuestionByAgent(_)
            | Self::HoldSession(_)
            | Self::SurfaceAction(_)
            | Self::ConfigureSession(_)
            | Self::InheritStartedSessions(_)
            | Self::SessionMcp(_)
            | Self::SessionMcpCatalog(_)
            | Self::SessionMcpResource(_)
            | Self::SessionMcpComplete(_)
            | Self::SessionMcpReload(_)
            | Self::SessionProcesses(_)
            | Self::ListSessionBackground
            | Self::SessionBackgroundStop(_)
            | Self::SessionBackgroundHold(_)
            | Self::SessionBackgroundEnded(_)
            | Self::ListSessionPullRequests(_)
            | Self::ShowSessionPullRequest(_)
            | Self::LinkSessionPullRequest(_)
            | Self::UnlinkSessionPullRequest(_)
            | Self::InspectSession(_)
            | Self::ReportSession(_)
            | Self::SessionTree(_)
            | Self::SessionHistory(_)
            | Self::SessionToolOutput(_)
            | Self::PreviewSessionRewind(_)
            | Self::RewindSession(_)
            | Self::ReloadSessionHooks(_)
            | Self::RefreshSessionCommands(_)
            | Self::ListSessions(_)
            | Self::ListSessionsDetailed(_)
            | Self::ListOwnedSessions(_)
            | Self::SearchSessions(_)
            | Self::SessionEvidence(_)
            | Self::RenameSession(_)
            | Self::MarkSession(_)
            | Self::PlaceSession(_)
            | Self::SeeSession(_)
            | Self::DeleteSession(_)
            | Self::PruneWorktrees(_)
            | Self::ListWorktrees(_)
            | Self::DeleteWorktrees(_)
            | Self::Triggers(_)
            | Self::Bot(_)
            | Self::ListRuntimes(_)
            | Self::ReadLimits(_, _)
            | Self::ReadUsageHistory(_)
            | Self::ListProviders(_)
            | Self::MonitorGet(_)
            | Self::MonitorValidate(_)
            | Self::MonitorEnable(_)
            | Self::GetCliProxyApi(_)
            | Self::SetCliProxyApi(_)
            | Self::SaveAuthKey(_)
            | Self::LogoutAuth(_)
            | Self::ListAuths(_)
            | Self::ListMcpServers(_)
            | Self::GetMcpStatus(_)
            | Self::GetMcpConfig(_)
            | Self::SetMcpConfig(_)
            | Self::SetMcpSecret(_)
            | Self::GetMcpSecretStatus(_)
            | Self::DeleteMcpSecret(_)
            | Self::ProbeMcpServer(_)
            | Self::ReadHooksFile(_)
            | Self::WriteHooksFile(_)
            | Self::GetHooksConfig(_)
            | Self::SetHooksConfig(_)
            | Self::SetHooksTrust(_)
            | Self::ListAgents(_)
            | Self::SetAgentModel(_)
            | Self::ReadAgentFile(_)
            | Self::WriteAgentFile(_)
            | Self::DeleteAgentFile(_)
            | Self::ListExtensions(_)
            | Self::PrepareExtension(_)
            | Self::ApplyExtension(_)
            | Self::SetExtensionEnabled(_)
            | Self::SetExtensionSetting(_)
            | Self::ListPlugins(_)
            | Self::InstallPlugin(_)
            | Self::UpdatePlugins(_)
            | Self::SetPluginEnabled(_)
            | Self::RemovePlugin(_)
            | Self::CancelLogin(_)
            | Self::CompleteMcpLogin(_)
            | Self::ChooseStore(_)
            | Self::ConfigSchema
            | Self::RegisterConfig(_)
            | Self::SetConfig(_)
            | Self::GetConfigTable(_)
            | Self::SetConfigTable(_)
            | Self::RefreshModels(_)
            | Self::GlobalFiles(_)
            | Self::Skills(_)
            | Self::SharedStart(_)
            | Self::SharedStop(_)
            | Self::SharedSet(_)
            | Self::SharedOnlyHere(_)
            | Self::SharedFollow(_)
            | Self::Sync(_)
            | Self::Queue(_)
            | Self::Browser(_)
            | Self::Mesh(_)
            | Self::Host(_) => return,
        };
        *environment = std::mem::take(environment).knowing_hooks_setting();
    }
}

/// The client of a hello refused for its version when it came from a
/// person's frontend that declared `answer`, as far as a hello of another
/// version reads: its role, capabilities and client, each read alone.
/// `None` for any other, an agent's above all, which may not update or
/// restart the daemon.
fn refused_frontend(params: Option<&Value>) -> Option<ClientInfo> {
    let params = params?;
    let frontend = params.get("role")? == &Value::from("frontend");
    let answers = params
        .get("capabilities")?
        .as_array()?
        .contains(&Value::from("answer"));
    let client = serde_json::from_value(params.get("client")?.clone()).ok()?;
    (frontend && answers).then_some(client)
}
