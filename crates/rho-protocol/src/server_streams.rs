//! Requests that answer and then keep sending: an attach or observe, whose
//! session's events follow its response, a login, whose prompt and end
//! do, a watched setting or model list, whose changes do, a job list,
//! whose changes do when it follows them, the trigger list and the bot, whose
//! changes do, and a browser watch, whose frames do. [`crate::server`] hands each its responder and the
//! connection's forwarders.

use std::sync::Arc;

use crate::{
    forward::Forwarders,
    jsonrpc::RpcError,
    login_relay::LoginStream,
    methods::{
        AuthLogin, AuthLoginParams, BotGet, BotGetParams, BrowserWatch, BrowserWatchParams,
        DaemonFeature, JobList, JobListParams, LoginId, McpLogin, McpLoginParams, ProviderSetup,
        ProviderSetupParams, ProviderSetupResponse, RuntimeLogin, RuntimeLoginParams,
        SessionAttachQueried, SessionAttachQuery, SessionId, SessionObserveQuery, TriggersList,
        TriggersListParams,
    },
    server::Service,
    server_bot::BotService as _,
    server_codec::encode_result,
    server_host::{Caller, HostService as _},
    server_linked::{not_found, LinkedService as _},
    server_outbox::Responder,
    server_settings::{self, WatchRequest},
    server_triggers::TriggerService as _,
    ErrorCode, JobKind, JobSummary,
};

/// A request the service answers in its own task, after which the
/// connection keeps sending.
pub(crate) enum StreamRequest {
    /// `rho/session/attach` or `rho/session/observe`: then the session's
    /// events.
    Attach(AttachRequest, Caller),
    /// `rho/auth/login`: then the login's prompt and end.
    Login(AuthLoginParams),
    ProviderSetup(Box<ProviderSetupParams>),
    /// `rho/mcp/login`: then the login's prompt and end, as a provider's.
    McpLogin(McpLoginParams),
    /// `rho/runtime/login`, from this caller: then the login's prompts and
    /// end, as a provider's.
    RuntimeLogin(RuntimeLoginParams, Caller),
    /// `rho/config/get` or `rho/model/list`: then the state's changes.
    Watch(WatchRequest),
    /// `rho/job/list`, from this caller: then, if it follows the list, the
    /// jobs' changes.
    Jobs(JobListParams, Caller),
    /// `rho/triggers/list`: then the list's changes.
    Triggers(TriggersListParams),
    /// `rho/bot/get`: then the bot's changes.
    Bot(BotGetParams),
    /// `rho/browser/watch`: then the tab's frames.
    BrowserWatch(BrowserWatchParams),
}

/// Answers `request` through `responder`, then forwards what follows it
/// through `forwarders`.
pub(crate) async fn serve<Svc: Service + 'static>(
    host: &Arc<Svc>,
    request: StreamRequest,
    responder: Responder,
    forwarders: &Arc<Forwarders>,
) {
    let service = host.as_ref();
    match request {
        StreamRequest::Attach(request, caller) => {
            let linked = service.host().linked();
            if caller.bridge_peer().is_some() && !linked.shows(request.session()).await {
                return responder.send(Err(not_found(request.session())));
            }
            attach(service, request, responder, forwarders).await;
        }
        StreamRequest::Login(params) => login(service, params, responder, forwarders).await,
        StreamRequest::ProviderSetup(params) => {
            provider_setup(service, *params, responder, forwarders).await;
        }
        StreamRequest::McpLogin(params) => {
            mcp_login(service, params, responder, forwarders).await;
        }
        StreamRequest::RuntimeLogin(params, caller) => {
            runtime_login(service, params, caller, responder, forwarders).await;
        }
        StreamRequest::Watch(request) => {
            server_settings::watch(service, request, responder, forwarders).await;
        }
        StreamRequest::Jobs(query, caller) if caller.bridge_peer().is_some() && query.follow => {
            let Some(watch) = service.watch_jobs().await else {
                return responder.send(Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "this daemon cannot follow jobs",
                )));
            };
            let machine = caller.bridge_peer().expect("linked caller").id.clone();
            let service = Arc::clone(host);
            let visible = move |job: &JobSummary| {
                job.kind == JobKind::Session
                    && job.session.is_some()
                    && match (&job.parent_address, &job.started_by_machine) {
                        (Some(parent), None) => parent.machine == machine,
                        (None, Some(starter)) => starter.machine == machine,
                        _ => false,
                    }
                    && service.host().linked().shows_in(&job.workspace)
            };
            let finished = query.finished_jobs();
            forwarders.watch_jobs(
                watch,
                query,
                responder.outbox.clone(),
                Some(visible),
                move |list| {
                    responder.send(encode_result::<JobList>(&list.clone().listed(finished)));
                },
            );
        }
        StreamRequest::Jobs(query, caller) if caller.bridge_peer().is_some() => {
            let mut list = query.read_once(service.list_jobs().await);
            let linked = service.host().linked();
            list.jobs.retain(|job| linked.shows_in(&job.workspace));
            responder.send(encode_result::<JobList>(&list));
        }
        StreamRequest::Jobs(query, _) => list_jobs(service, query, responder, forwarders).await,
        StreamRequest::Triggers(params) => {
            list_triggers(service, params, responder, forwarders).await;
        }
        StreamRequest::Bot(params) => follow_bot(service, params, responder, forwarders).await,
        StreamRequest::BrowserWatch(params) => {
            watch_browser(service, params, responder, forwarders).await;
        }
    }
}

/// Answers `rho/triggers/list` through `responder`, then forwards the
/// list's changes through `forwarders`.
async fn list_triggers<Svc: Service>(
    service: &Svc,
    params: TriggersListParams,
    responder: Responder,
    forwarders: &Arc<Forwarders>,
) {
    let outbox = responder.outbox.clone();
    match service.host().triggers().list(params).await {
        Ok(watch) => forwarders.watch_triggers(watch, outbox, move |list| {
            responder.send(encode_result::<TriggersList>(list));
        }),
        Err(error) => responder.send(Err(error)),
    }
}

/// Answers `rho/bot/get` through `responder`, then forwards the bot's
/// changes through `forwarders`.
async fn follow_bot<Svc: Service>(
    service: &Svc,
    params: BotGetParams,
    responder: Responder,
    forwarders: &Arc<Forwarders>,
) {
    let outbox = responder.outbox.clone();
    match service.host().bot().get(params).await {
        Ok(watch) => forwarders.watch_bot(watch, outbox, move |state| {
            responder.send(encode_result::<BotGet>(state));
        }),
        Err(error) => responder.send(Err(error)),
    }
}

/// A request that subscribes the connection to a session's events.
pub(crate) enum AttachRequest {
    /// Boxed for `clippy::large_enum_variant`: it carries a setup.
    Attach(Box<SessionAttachQuery>),
    Observe(SessionObserveQuery),
}

impl AttachRequest {
    fn session(&self) -> &SessionId {
        match self {
            Self::Attach(query) => &query.params.session,
            Self::Observe(query) => &query.params.session,
        }
    }
}

/// Answers an attach or observe through `responder`, then forwards the
/// session's events through `forwarders`.
async fn attach<Svc: Service>(
    service: &Svc,
    request: AttachRequest,
    responder: Responder,
    forwarders: &Arc<Forwarders>,
) {
    let (session, attached) = match request {
        AttachRequest::Attach(query) => (
            query.params.session.clone(),
            service.attach_session_query(*query).await,
        ),
        AttachRequest::Observe(query) => (
            query.params.session.clone(),
            service.observe_session_query(query).await,
        ),
    };
    // Both answer with an attach's answer.
    let attached = attached.and_then(|(answer, subscription)| {
        Ok((
            encode_result::<SessionAttachQueried>(&answer)?,
            subscription,
        ))
    });
    match attached {
        Ok((result, subscription)) => {
            let outbox = responder.outbox.clone();
            forwarders.attach(session, subscription, outbox, move || {
                responder.send(Ok(result));
            });
        }
        Err(error) => responder.send(Err(error)),
    }
}

/// Answers a provider's login through `responder`, then forwards the
/// login's prompt and end through `forwarders`.
async fn login<Svc: Service>(
    service: &Svc,
    params: AuthLoginParams,
    responder: Responder,
    forwarders: &Arc<Forwarders>,
) {
    let started = service.login(params).await.and_then(|(response, stream)| {
        let result = encode_result::<AuthLogin>(&response)?;
        Ok((response.login, result, stream))
    });
    relay_started_login(started, responder, forwarders);
}

/// Answers a provider setup through `responder`, then forwards the prompt and
/// end of a login it started through `forwarders`.
async fn provider_setup<Svc: Service>(
    service: &Svc,
    params: ProviderSetupParams,
    responder: Responder,
    forwarders: &Arc<Forwarders>,
) {
    // Boxed, so that every other stream request, such as an attach, keeps no
    // room for a whole setup on the stack.
    match Box::pin(service.setup_provider(params)).await {
        Ok((response, stream)) => {
            let result = encode_result::<ProviderSetup>(&response);
            if let (ProviderSetupResponse::LoginStarted { login }, Some(stream)) =
                (response, stream)
            {
                let started = result.map(|value| (login, value, stream));
                relay_started_login(started, responder, forwarders);
            } else {
                responder.send(result);
            }
        }
        Err(error) => responder.send(Err(error)),
    }
}

/// Answers an MCP server's login through `responder`, then forwards the
/// login's prompt and end through `forwarders`, as a provider's.
async fn mcp_login<Svc: Service>(
    service: &Svc,
    params: McpLoginParams,
    responder: Responder,
    forwarders: &Arc<Forwarders>,
) {
    let started = service
        .mcp_login(params)
        .await
        .and_then(|(response, stream)| {
            let result = encode_result::<McpLogin>(&response)?;
            Ok((response.login, result, stream))
        });
    relay_started_login(started, responder, forwarders);
}

/// Answers the login of a runtime's agent, which `caller` asked for,
/// through `responder`, then forwards the login's prompts and end through
/// `forwarders`, as a provider's.
async fn runtime_login<Svc: Service>(
    service: &Svc,
    params: RuntimeLoginParams,
    caller: Caller,
    responder: Responder,
    forwarders: &Arc<Forwarders>,
) {
    let started =
        service
            .host()
            .login_runtime(caller, params)
            .await
            .and_then(|(response, stream)| {
                let result = encode_result::<RuntimeLogin>(&response)?;
                Ok((response.login, result, stream))
            });
    relay_started_login(started, responder, forwarders);
}

/// Answers a login that `started` with its encoded response, then
/// forwards its prompt and end through `forwarders`.
fn relay_started_login(
    started: Result<(LoginId, serde_json::Value, LoginStream), RpcError>,
    responder: Responder,
    forwarders: &Arc<Forwarders>,
) {
    match started {
        Ok((login, result, stream)) => {
            let outbox = responder.outbox.clone();
            forwarders.relay_login(login, stream, outbox, move || {
                responder.send(Ok(result));
            });
        }
        Err(error) => responder.send(Err(error)),
    }
}

/// Answers a browser watch through `responder`, then forwards the tab's
/// frames through `forwarders`.
async fn watch_browser<Svc: Service>(
    service: &Svc,
    params: BrowserWatchParams,
    responder: Responder,
    forwarders: &Arc<Forwarders>,
) {
    let started = service
        .watch_browser(params)
        .await
        .and_then(|(response, frames)| Ok((encode_result::<BrowserWatch>(&response)?, frames)));
    match started {
        Ok((result, frames)) => {
            let outbox = responder.outbox.clone();
            forwarders.relay_frames(frames, outbox, move || {
                responder.send(Ok(result));
            });
        }
        Err(error) => responder.send(Err(error)),
    }
}

/// Answers a `rho/job/list` through `responder` with the jobs `query`
/// lists, then, if it follows them, forwards their changes through
/// `forwarders`. A service that cannot follow its jobs
/// ([`Service::watch_jobs`]) answers once.
async fn list_jobs<Svc: Service>(
    service: &Svc,
    query: JobListParams,
    responder: Responder,
    forwarders: &Arc<Forwarders>,
) {
    let finished = query.finished_jobs();
    let watch = match query.follow {
        true => service.watch_jobs().await,
        false => None,
    };
    match watch {
        Some(watch) => {
            let outbox = responder.outbox.clone();
            forwarders.watch_jobs(
                watch,
                query,
                outbox,
                /*visible*/ None::<fn(&JobSummary) -> bool>,
                move |list| {
                    responder.send(encode_result::<JobList>(&list.clone().listed(finished)));
                },
            );
        }
        None => {
            debug_assert!(
                !query.follow || !service.features().contains(&DaemonFeature::JobChanges),
                "a service that names job_changes follows its jobs"
            );
            let list = query.read_once(service.list_jobs().await);
            responder.send(encode_result::<JobList>(&list));
        }
    }
}
