//! How a daemon connection routes each request: the handshake and the
//! protocol's own answers in place, the rest to the [`Service`].

use serde_json::Value;

use crate::methods::*;
use crate::{
    declared::{hello_protocol, Declared},
    host_streams::HostStreams,
    server::Service,
    server_calls::ServiceCall,
    server_codec::{decode_params, encode, encode_result},
    server_host::Caller,
    server_settings::WatchRequest,
    server_streams::{AttachRequest, StreamRequest},
    BuildSkew, ConnectionId, ErrorCode, RpcError, VersionFix, VersionMismatch, PROTOCOL_VERSION,
};

/// Handshake state of one connection.
pub(crate) enum Connection {
    /// Connection `this`, whose host calls will open `streams`.
    AwaitingHello {
        this: ConnectionId,
        streams: HostStreams,
    },
    /// Its hello was accepted, declaring this, from this caller.
    Ready(Declared, Caller),
}

/// Where one request's answer comes from.
pub(crate) enum Route {
    /// The protocol accepted the handshake from `client` and answers it in
    /// place, once the service heard of it.
    Hello { response: Value, client: ClientInfo },
    /// The service answers it, in its own task, for this caller. Boxed for
    /// `clippy::large_enum_variant`: a call can carry a session's setup.
    Call(Box<ServiceCall>, Caller),
    /// A request the service answers in its own task, after which the
    /// connection keeps sending: an attach or observe, a login, a watched
    /// read, a job list, or a browser watch.
    Stream(StreamRequest),
    /// `rho/session/detach`: the connection stops that session's forwarder
    /// and answers in place.
    Detach(SessionDetachParams),
}

impl Connection {
    /// Answers the handshake, protocol errors, and detaches in place, and
    /// hands attaches and the other service methods on.
    ///
    /// A hello from an incompatible client is refused, which leaves the
    /// connection awaiting one. A refused newer client is told what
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
        match (&*self, method) {
            (Self::AwaitingHello { this, streams }, HELLO) => {
                // The version is read first and alone, so a client of
                // another version hears that, not that the rest of its
                // hello is one this daemon cannot read.
                let client = hello_protocol(params.as_ref())?;
                if let Some(mismatch) = VersionMismatch::between(PROTOCOL_VERSION, client) {
                    let mismatch = match mismatch.fix {
                        VersionFix::RestartDaemon => VersionMismatch {
                            restart: Some(service.refused_newer(client)),
                            ..mismatch
                        },
                        VersionFix::UpdateClient => mismatch,
                    };
                    return Err(
                        RpcError::new(ErrorCode::VersionMismatch, mismatch.to_string())
                            .with_data(encode(&mismatch)?),
                    );
                }
                let hello = decode_params::<Hello>(params)?;
                let build = hello.build.clone();
                let (declared, client) = Declared::accept(hello)?;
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
                let response = encode_result::<HelloAnswered>(&HelloAnswer::new(
                    response,
                    service.features(),
                ))?;
                let caller = Caller::with_streams(*this, client.clone(), streams.clone());
                *self = Self::Ready(declared, caller);
                Ok(Route::Hello { response, client })
            }
            (Self::AwaitingHello { .. }, method) => Err(RpcError::new(
                ErrorCode::HandshakeRequired,
                format!("send {HELLO} before {method}"),
            )),
            (Self::Ready(..), HELLO) => Err(RpcError::new(
                ErrorCode::InvalidRequest,
                format!("{HELLO} was already accepted on this connection"),
            )),
            (Self::Ready(declared, caller), method) => {
                declared.permit(method)?;
                match method {
                    SESSION_ATTACH => {
                        let query = decode_params::<SessionAttachQueried>(params)?;
                        declared.permit_setup(&query.params.setup)?;
                        Ok(Route::Stream(StreamRequest::Attach(AttachRequest::Attach(
                            Box::new(query),
                        ))))
                    }
                    SESSION_OBSERVE => {
                        decode_params::<SessionObserveQueried>(params).map(|query| {
                            Route::Stream(StreamRequest::Attach(AttachRequest::Observe(query)))
                        })
                    }
                    SESSION_DETACH => decode_params::<SessionDetach>(params).map(Route::Detach),
                    AUTH_LOGIN => decode_params::<AuthLogin>(params)
                        .map(|params| Route::Stream(StreamRequest::Login(params))),
                    CONFIG_GET => decode_params::<ConfigGet>(params).map(|params| {
                        Route::Stream(StreamRequest::Watch(WatchRequest::Config(params)))
                    }),
                    MODEL_LIST => decode_params::<ModelListMethod>(params).map(|params| {
                        Route::Stream(StreamRequest::Watch(WatchRequest::Models(params)))
                    }),
                    JOB_LIST => decode_params::<JobListQueried>(params)
                        .map(|query| Route::Stream(StreamRequest::Jobs(query))),
                    BROWSER_WATCH => decode_params::<BrowserWatch>(params)
                        .map(|params| Route::Stream(StreamRequest::BrowserWatch(params))),
                    method => {
                        let call = ServiceCall::decode(method, params)?;
                        match &call {
                            ServiceCall::NewSession(SessionNewQuery {
                                params: SessionNewParams { setup, .. },
                                ..
                            })
                            | ServiceCall::ForkSession(SessionForkParams { setup, .. }) => {
                                declared.permit_setup(setup)?;
                            }
                            _ => {}
                        }
                        Ok(Route::Call(Box::new(call), caller.for_call()))
                    }
                }
            }
        }
    }
}
