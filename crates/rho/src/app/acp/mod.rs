//! `rho acp`: an ACP agent over stdio that relays the rho daemon.
//!
//! The daemon runs every session; this process is one of its clients, with
//! one connection for all the sessions its host opens (`app::daemon_client`,
//! whose errors `daemon.rs` maps to ACP errors). Each ACP request becomes
//! daemon requests (`sessions.rs`, `prompt.rs`, `auth.rs`), and each
//! session's daemon events become ACP updates (`updates.rs`) and host
//! prompts (`inputs.rs`). A connection that negotiates ACP v2 is served by
//! translating at its boundary (`v2`).

mod auth;
mod daemon;
mod elicitation;
mod host_features;
mod initialize_screen;
mod inputs;
mod markers;
mod options;
mod permission;
mod prompt;
mod requests;
mod sessions;
mod t3_prompt;
mod transport;
mod updates;
mod v2;

use std::{collections::BTreeSet, future::Future, pin::Pin, sync::Arc};

use agent_client_protocol::{
    schema::ProtocolVersion,
    v1::schema::{
        AgentAuthCapabilities, AgentCapabilities, AuthenticateRequest, CancelNotification,
        CloseSessionRequest, CompleteElicitationNotification, CreateElicitationRequest,
        CreateElicitationResponse, DeleteSessionRequest, Implementation, InitializeRequest,
        InitializeResponse, ListSessionsRequest, ListSessionsResponse, LoadSessionRequest,
        LoadSessionResponse, LogoutCapabilities, LogoutRequest, McpCapabilities, NewSessionRequest,
        NewSessionResponse, PromptCapabilities, PromptRequest, PromptResponse,
        RequestPermissionRequest, RequestPermissionResponse, ResumeSessionRequest,
        ResumeSessionResponse, SessionAdditionalDirectoriesCapabilities, SessionCapabilities,
        SessionCloseCapabilities, SessionDeleteCapabilities, SessionId, SessionListCapabilities,
        SessionNotification, SessionResumeCapabilities, SetSessionConfigOptionRequest,
        SetSessionModeRequest, StopReason,
    },
    v1::{ConnectionTo, Responder},
    Agent, Client, ConnectTo, Error as AcpError, JsonRpcResponse, Role,
};
use rho_protocol::{
    methods::{SessionList, SessionListDetailed},
    SessionListParams, SessionPart, SubagentRef,
};

use crate::{
    cli::Cli,
    herdr::{HerdrReporter, HerdrSource},
};
use auth::LoginFlight;
use host_features::{NegotiatedFeatures, Turns};
use requests::{Launch, LaunchHost};
use rho_daemon_link::daemon_client::Daemon;
use rho_sessions::app::shutdown_signal::{ShutdownSignals, TerminalClosed};
use sessions::{Close, IfOpen, Sessions, Started};

/// Outbound ACP host port: session updates, permission prompts, and
/// elicitations, as one connection's protocol version sends them.
///
/// Implemented by [`ConnectionPort`] for v1 and `v2::port::V2Port` for v2.
/// Keep it object-safe. Dropping a returned request future before it
/// resolves abandons the request; the port then sends `$/cancel_request`.
pub(super) trait AcpClientPort: Send + Sync {
    fn send_session_notification(
        &self,
        notification: SessionNotification,
    ) -> Pin<Box<dyn Future<Output = Result<(), AcpError>> + Send + '_>>;

    fn request_permission(
        &self,
        request: RequestPermissionRequest,
    ) -> Pin<Box<dyn Future<Output = Result<RequestPermissionResponse, AcpError>> + Send + '_>>;

    /// `elicitation/create`, sent only to hosts that advertised its mode.
    fn create_elicitation(
        &self,
        request: CreateElicitationRequest,
    ) -> Pin<Box<dyn Future<Output = Result<CreateElicitationResponse, AcpError>> + Send + '_>>;

    /// `elicitation/complete`: the out-of-band step behind a URL-mode
    /// elicitation finished.
    fn complete_elicitation(
        &self,
        notification: CompleteElicitationNotification,
    ) -> Pin<Box<dyn Future<Output = Result<(), AcpError>> + Send + '_>>;

    /// The turn of session `session_id` that the host was told is running
    /// ended as `end`, leaving `background` work: the turn of its own
    /// prompt, once acknowledged, or one it did not prompt, which was
    /// running when it attached or that began since. The session's pump
    /// tells it, so nothing it reports of later work can come first.
    /// [`TurnEnd::Unseen`] also repeats an idle state the host was not
    /// told while its prompt waited to be acknowledged. Only ACP v2
    /// reports turn state (`state_update`), so a v1 host has nothing to
    /// hear.
    fn turn_ended(
        &self,
        _session_id: &SessionId,
        _end: TurnEnd,
        _background: &[rho_protocol::BackgroundWork],
    ) {
    }

    /// Session `session_id`'s background work changed. Only ACP v2 reports
    /// background work (a `state_update`'s `background`), so a v1 host has
    /// nothing to hear.
    fn background_changed(&self, _session_id: &SessionId, _change: BackgroundChanged<'_>) {}

    /// Session `session_id`'s foreground work is now `foreground`, which no
    /// prompt of the host's reports: a turn it did not prompt began, the
    /// turn it follows began or stopped waiting for a person, or the
    /// session can be observed again after [`Self::unobservable`].
    /// [`Foreground::Idle`] only for that last case; otherwise a followed
    /// turn's end is reported by [`Self::turn_ended`]. Only ACP v2 reports
    /// turn state, so a v1 host has nothing to hear.
    fn foreground_changed(
        &self,
        _session_id: &SessionId,
        _foreground: Foreground,
        _background: &[rho_protocol::BackgroundWork],
    ) {
    }

    /// Session `session_id`'s work can no longer be observed, as when the
    /// daemon link is lost, until [`Self::foreground_changed`] reports it
    /// again. Only ACP v2 reports it (the `unknown` state), so a v1 host
    /// has nothing to hear.
    fn unobservable(&self, _session_id: &SessionId) {}

    /// The session a question of `child`, a subagent of session
    /// `session_id`, is put to the host under: the child's own, when the
    /// host was told of it as a session (ACP v2's child sessions). `None`
    /// puts it under `session_id`, as a v1 host has it.
    fn child_session(&self, _session_id: &SessionId, _child: &SubagentRef) -> Option<SessionId> {
        None
    }

    /// Session `session_id` is no longer relayed to the host, which hears
    /// nothing more of it, nor of the child sessions it was told of.
    fn released(&self, _session_id: &SessionId) {}

    /// Session `session_id` is about to ask the host to approve `plan`,
    /// markdown. Only ACP v2 shows a plan as such (a markdown
    /// `plan_update`); a v1 host reads it on the approval's card.
    fn plan_proposed(&self, _session_id: &SessionId, _plan: &str) {}

    /// The plan [`Self::plan_proposed`] showed is no longer proposed: the
    /// host kept planning, or the request ended without its approval.
    fn plan_withdrawn(&self, _session_id: &SessionId) {}

    /// Session `session_id`'s background process `process` wrote `text`
    /// since the last call, or since it started, which its terminal shows.
    /// Called only for a host that shows terminals
    /// (`HostFeatures::display_terminals`): ACP v2's display-only ones.
    fn terminal_output(&self, _session_id: &SessionId, _process: &str, _text: &str) {}
}

/// A session's background work went from `previous` to `current`.
pub(super) struct BackgroundChanged<'a> {
    pub(super) previous: &'a [rho_protocol::BackgroundWork],
    pub(super) current: &'a [rho_protocol::BackgroundWork],
    /// The directory the session works in, which its background processes
    /// start in.
    pub(super) workspace: &'a std::path::Path,
    /// What the host was told the session's foreground work is doing,
    /// which the repeated state reports; `None` while a prompt of the
    /// host's waits to be acknowledged, whose `running` will carry the
    /// list, so no state is repeated before it.
    pub(super) foreground: Option<Foreground>,
}

/// What a session's foreground work is doing, as ACP v2's `state_update`
/// reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Foreground {
    Running,
    /// A turn is under way and waits for a person to answer.
    RequiresAction,
    Idle,
}

impl Foreground {
    /// The foreground of a session whose job is in `state`. A state a newer
    /// daemon sends counts as idle, as it does for a prompt.
    pub(super) fn of(state: rho_protocol::JobState) -> Self {
        use rho_protocol::JobState;
        match state {
            JobState::Running | JobState::Queued => Self::Running,
            JobState::WaitingForInput => Self::RequiresAction,
            JobState::Idle
            | JobState::Completed
            | JobState::Failed
            | JobState::Cancelled
            | JobState::TimedOut
            | JobState::Interrupted
            | JobState::Unknown => Self::Idle,
            _ => Self::Idle,
        }
    }
}

/// How a turn ended, as far as the host can tell.
pub(super) enum TurnEnd {
    /// With this stop reason, or the error it failed with.
    Ended(Result<StopReason, AcpError>),
    /// While the host was not following it, so how is unknown.
    Unseen,
}

/// The [`AcpClientPort`] of an ACP v1 connection.
struct ConnectionPort {
    cx: ConnectionTo<Client>,
}

impl AcpClientPort for ConnectionPort {
    fn send_session_notification(
        &self,
        notification: SessionNotification,
    ) -> Pin<Box<dyn Future<Output = Result<(), AcpError>> + Send + '_>> {
        Box::pin(async move { self.cx.send_notification(notification) })
    }

    fn request_permission(
        &self,
        request: RequestPermissionRequest,
    ) -> Pin<Box<dyn Future<Output = Result<RequestPermissionResponse, AcpError>> + Send + '_>>
    {
        Box::pin(async move { self.cx.send_request(request).block_task().await })
    }

    fn create_elicitation(
        &self,
        request: CreateElicitationRequest,
    ) -> Pin<Box<dyn Future<Output = Result<CreateElicitationResponse, AcpError>> + Send + '_>>
    {
        Box::pin(async move { self.cx.send_request(request).block_task().await })
    }

    fn complete_elicitation(
        &self,
        notification: CompleteElicitationNotification,
    ) -> Pin<Box<dyn Future<Output = Result<(), AcpError>> + Send + '_>> {
        Box::pin(async move { self.cx.send_notification(notification) })
    }
}

/// One `rho acp` process: its daemon connection and the sessions its host
/// has open.
pub(super) struct Adapter {
    daemon: Arc<Daemon>,
    launch: Launch,
    negotiated: NegotiatedFeatures,
    sessions: Sessions,
    herdr: HerdrReporter,
    logins: LoginFlight,
}

impl Adapter {
    fn new(cli: &Cli) -> anyhow::Result<Self> {
        let cwd = std::env::current_dir()?;
        let added_dirs = rho_sessions::added_dirs::launch_added_dirs(&cli.add_dirs, &cwd)?;
        let without = [
            (cli.no_tools, SessionPart::Tools),
            (cli.no_system_prompt, SessionPart::SystemPrompt),
            (cli.no_subagents, SessionPart::Subagents),
        ]
        .into_iter()
        .filter_map(|(left_out, part)| left_out.then_some(part))
        .collect::<BTreeSet<_>>();
        Ok(Self {
            // An editor's host answers its sessions' approvals.
            daemon: Arc::new(Daemon::for_frontend()),
            launch: Launch {
                agent: cli.agent.clone(),
                added_dirs: added_dirs.as_slice().to_vec(),
                without,
                host: match &cli.command {
                    Some(crate::cli::Command::Acp(args)) if args.t3code => LaunchHost::T3Code,
                    _ => LaunchHost::Other,
                },
            },
            negotiated: NegotiatedFeatures::default(),
            sessions: Sessions::default(),
            // Headless, so Herdr does not treat the pane as an interactive
            // Rho.
            herdr: HerdrReporter::from_env().with_source(HerdrSource::Headless),
            logins: LoginFlight::default(),
        })
    }

    /// The v1 handshake. The v2 adapter translates the response.
    pub(super) async fn initialize(&self, request: &InitializeRequest) -> InitializeResponse {
        InitializeResponse::new(ProtocolVersion::V1)
            .agent_capabilities(
                AgentCapabilities::new()
                    .load_session(true)
                    .prompt_capabilities(prompt_capabilities())
                    // Host stdio servers are the ACP baseline; Streamable
                    // HTTP is the transport Rho also speaks. SSE is not.
                    .mcp_capabilities(McpCapabilities::new().http(true))
                    // `additionalDirectories` on `session/new`, `session/load`,
                    // and `session/resume`; `session/close`; `session/list` and
                    // `session/delete` for host history.
                    .session_capabilities(
                        SessionCapabilities::new()
                            .additional_directories(SessionAdditionalDirectoriesCapabilities::new())
                            .resume(SessionResumeCapabilities::new())
                            .close(SessionCloseCapabilities::new())
                            .list(SessionListCapabilities::new())
                            .delete(SessionDeleteCapabilities::new()),
                    )
                    .auth(AgentAuthCapabilities::new().logout(LogoutCapabilities::new())),
            )
            .auth_methods(self.auth_methods(request).await)
            // Hosts display `version` as the agent version; it matches `rho --version`.
            .agent_info(Implementation::new("rho", env!("CARGO_PKG_VERSION")).title("Rho"))
    }

    /// `session/list`: the daemon's saved sessions, a page at a time.
    pub(super) async fn list_sessions(
        &self,
        request: &ListSessionsRequest,
    ) -> Result<ListSessionsResponse, AcpError> {
        let page = self
            .daemon
            .request::<SessionList>(&list_params(request))
            .await
            .map_err(daemon::request_failed)?;
        Ok(requests::session_list(page))
    }

    /// ACP v2's `session/list`, which lists no child sessions
    /// ([`requests::root_session_list`]).
    pub(super) async fn list_root_sessions(
        &self,
        request: &ListSessionsRequest,
    ) -> Result<ListSessionsResponse, AcpError> {
        let page = self
            .daemon
            .request::<SessionListDetailed>(&list_params(request))
            .await
            .map_err(daemon::request_failed)?;
        Ok(requests::root_session_list(page))
    }

    fn toggles(&self) -> host_features::Toggles {
        self.negotiated.get().toggles
    }
}

/// The daemon's list params for a `session/list` `request`.
fn list_params(request: &ListSessionsRequest) -> SessionListParams {
    SessionListParams {
        cwd: request.cwd.clone(),
        cursor: request.cursor.clone(),
        limit: None,
    }
}

/// The v1 responses to the requests that open a session, showing its
/// options as a host with `toggles` draws them.
impl Started {
    fn new_session_response(&self, toggles: host_features::Toggles) -> NewSessionResponse {
        NewSessionResponse::new(self.session_id.clone())
            .config_options(options::config_options(&self.options, toggles))
            .modes(options::modes(&self.options.permission_mode))
    }

    fn load_session_response(&self, toggles: host_features::Toggles) -> LoadSessionResponse {
        LoadSessionResponse::new()
            .config_options(options::config_options(&self.options, toggles))
            .modes(options::modes(&self.options.permission_mode))
    }

    fn resume_session_response(&self, toggles: host_features::Toggles) -> ResumeSessionResponse {
        ResumeSessionResponse::new()
            .config_options(options::config_options(&self.options, toggles))
            .modes(options::modes(&self.options.permission_mode))
    }
}

pub(super) async fn run(cli: Cli) -> anyhow::Result<()> {
    // Probe stdin before the transport starts reading it. See
    // `stdin_is_terminal`.
    let _ = rho_sessions::stdio::stdin_is_terminal();
    // Installed before the host can reach this agent, so a stop signal
    // always detaches its sessions.
    let mut stops = ShutdownSignals::install()?;
    let mut hangup = TerminalClosed::install()?;
    let adapter = Arc::new(Adapter::new(&cli)?);
    // Host integrations do not change protocol negotiation: each connection
    // uses the highest version both sides support.
    const VERSIONS: &[ProtocolVersion] = &[ProtocolVersion::V1, ProtocolVersion::V2];
    let server = Agent
        .protocol_router()
        .with_v1(v1_agent(Arc::clone(&adapter)))
        .with_v2(v2::agent(Arc::clone(&adapter)))
        .connect_to(transport::HostStdio::new(VERSIONS));
    let served = tokio::select! {
        served = tokio::spawn(server) => served
            .map_err(|error| anyhow::anyhow!("ACP server task failed: {error}"))
            .and_then(|served| served.map_err(acp_error)),
        () = stopped(&mut stops, &mut hangup) => Ok(()),
    };
    // Cancels this host's prompts and detaches, so no turn of this host's
    // runs on unwatched; a second signal stops waiting for the daemon.
    tokio::select! {
        () = adapter.close_all() => {}
        () = stopped(&mut stops, &mut hangup) => {}
    }
    served
}

/// Returns once this process is told to stop: by a shutdown signal, or by
/// the terminal closing, as when a host closes the one it ran the agent in.
async fn stopped(stops: &mut ShutdownSignals, hangup: &mut TerminalClosed) {
    tokio::select! {
        _ = stops.recv() => {}
        () = hangup.recv() => {}
    }
}

/// The prompt content Rho accepts beyond text and resource links. ACP v2
/// refuses a prompt carrying any other type (`v2::requests::prompt_request`).
fn prompt_capabilities() -> PromptCapabilities {
    PromptCapabilities::new()
        .image(true)
        .audio(false)
        .embedded_context(true)
}

/// The ACP v1 agent for one connection.
fn v1_agent(adapter: Arc<Adapter>) -> impl ConnectTo<Client> {
    Agent
        .v1()
        .name("rho")
        .on_receive_request(
            {
                let adapter = Arc::clone(&adapter);
                async move |request: InitializeRequest, responder, cx| {
                    adapter.negotiated.record(
                        &request,
                        Arc::new(ConnectionPort { cx: cx.clone() }),
                        Turns::Prompted,
                    );
                    let adapter = Arc::clone(&adapter);
                    spawn_response(&cx, responder, async move {
                        Ok(adapter.initialize(&request).await)
                    })
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let adapter = Arc::clone(&adapter);
                async move |request: NewSessionRequest, responder, cx| {
                    let adapter = Arc::clone(&adapter);
                    let port: Arc<dyn AcpClientPort> = Arc::new(ConnectionPort { cx: cx.clone() });
                    cx.spawn(async move {
                        let started = adapter.new_session(&request, /*system_prompt*/ None).await;
                        let toggles = adapter.toggles();
                        respond_started(responder, &port, started, |started| {
                            started.new_session_response(toggles)
                        })
                        .await
                    })
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let adapter = Arc::clone(&adapter);
                async move |request: LoadSessionRequest, responder, cx| {
                    let adapter = Arc::clone(&adapter);
                    let port: Arc<dyn AcpClientPort> = Arc::new(ConnectionPort { cx: cx.clone() });
                    cx.spawn(async move {
                        let started = adapter
                            .load_session(
                                &request,
                                /*system_prompt*/ None,
                                Arc::clone(&port),
                                IfOpen::Restart,
                            )
                            .await;
                        let toggles = adapter.toggles();
                        respond_started(responder, &port, started, |started| {
                            started.load_session_response(toggles)
                        })
                        .await
                    })
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let adapter = Arc::clone(&adapter);
                async move |request: ResumeSessionRequest, responder, cx| {
                    let adapter = Arc::clone(&adapter);
                    let port: Arc<dyn AcpClientPort> = Arc::new(ConnectionPort { cx: cx.clone() });
                    cx.spawn(async move {
                        let started = adapter
                            .resume_session(&request, /*system_prompt*/ None, IfOpen::Restart)
                            .await;
                        let toggles = adapter.toggles();
                        respond_started(responder, &port, started, |started| {
                            started.resume_session_response(toggles)
                        })
                        .await
                    })
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let adapter = Arc::clone(&adapter);
                async move |request: PromptRequest, responder, cx| {
                    let adapter = Arc::clone(&adapter);
                    spawn_response(&cx, responder, async move {
                        let prompted = adapter
                            .prompt(
                                &request.session_id,
                                &request.prompt,
                                /*accept*/ None,
                                prompt::BusyPrompt::Reject,
                            )
                            .await?;
                        let stop = match prompted {
                            prompt::Prompted::Ended(stop) => stop,
                            // A v1 prompt names no key, so the daemon never
                            // takes it for one sent again.
                            prompt::Prompted::SentAgain { .. } => StopReason::EndTurn,
                        };
                        Ok(PromptResponse::new(stop))
                    })
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let adapter = Arc::clone(&adapter);
                async move |request: ListSessionsRequest, responder, cx| {
                    let adapter = Arc::clone(&adapter);
                    spawn_response(&cx, responder, async move {
                        adapter.list_sessions(&request).await
                    })
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let adapter = Arc::clone(&adapter);
                async move |request: DeleteSessionRequest, responder, cx| {
                    let adapter = Arc::clone(&adapter);
                    spawn_response(&cx, responder, async move {
                        adapter.delete_session(&request, Close::Detach).await
                    })
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let adapter = Arc::clone(&adapter);
                async move |request: SetSessionConfigOptionRequest, responder, cx| {
                    let adapter = Arc::clone(&adapter);
                    spawn_response(&cx, responder, async move {
                        adapter.set_config_option(&request).await
                    })
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let adapter = Arc::clone(&adapter);
                async move |request: SetSessionModeRequest, responder, cx| {
                    let adapter = Arc::clone(&adapter);
                    spawn_response(&cx, responder, async move {
                        adapter.set_session_mode(&request).await
                    })
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let adapter = Arc::clone(&adapter);
                async move |request: CloseSessionRequest, responder, cx| {
                    let adapter = Arc::clone(&adapter);
                    spawn_response(&cx, responder, async move {
                        adapter.close_session(&request, Close::Detach).await
                    })
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let adapter = Arc::clone(&adapter);
                async move |request: AuthenticateRequest, responder, cx| {
                    let adapter = Arc::clone(&adapter);
                    let port = ConnectionPort { cx: cx.clone() };
                    let request_id = responder.id().clone();
                    // A host that cancels sign-in cancels the login with it.
                    let cancellation = responder.cancellation();
                    spawn_response(&cx, responder, async move {
                        let auth = &request.method_id.0;
                        adapter
                            .authenticate(auth, request_id, &port, cancellation)
                            .await
                    })
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let adapter = Arc::clone(&adapter);
                async move |_request: LogoutRequest, responder, cx| {
                    let adapter = Arc::clone(&adapter);
                    spawn_response(&cx, responder, async move { adapter.logout().await })
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            {
                let adapter = Arc::clone(&adapter);
                async move |notification: CancelNotification, _cx| {
                    adapter.cancel(&notification.session_id).await;
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_close({
            let adapter = Arc::clone(&adapter);
            async move |_cx| {
                adapter.close_all().await;
                Ok(())
            }
        })
}

/// Answers `session/new`, `session/load`, or `session/resume` with
/// `respond(started)`, then sends the session's commands and lets its live
/// updates through: updates name a session the host learns from the
/// response, so they follow it.
async fn respond_started<Resp: JsonRpcResponse>(
    responder: Responder<Resp>,
    port: &Arc<dyn AcpClientPort>,
    started: Result<Started, AcpError>,
    respond: impl FnOnce(&Started) -> Resp,
) -> Result<(), AcpError> {
    let started = match started {
        Ok(started) => started,
        Err(error) => return responder.respond_with_error(error),
    };
    responder.respond(respond(&started))?;
    let commands = updates::notification(
        &started.session_id,
        updates::commands_update(&started.options.commands),
        updates::Delivery::Live,
    );
    if let Err(error) = port.send_session_notification(commands).await {
        tracing::warn!(%error, "could not advertise ACP commands");
    }
    started.open();
    Ok(())
}

fn spawn_response<Resp, Counterpart, Fut>(
    cx: &ConnectionTo<Counterpart>,
    responder: Responder<Resp>,
    work: Fut,
) -> Result<(), AcpError>
where
    Resp: JsonRpcResponse + Send + 'static,
    Counterpart: Role,
    Fut: Future<Output = Result<Resp, AcpError>> + Send + 'static,
{
    cx.spawn(async move {
        match work.await {
            Ok(response) => responder.respond(response),
            Err(error) => responder.respond_with_error(error),
        }
    })
}

/// `resource_not_found` as ACP v1 writes it, for a session the host names
/// that this adapter does not hold. Every `-32002` the adapter sends names
/// a session: v2 rewrites each one into its `data.sessionId` form
/// (`v2::errors::session_scoped`), so another missing resource needs
/// another code.
fn resource_not_found(uri: Option<String>) -> AcpError {
    agent_client_protocol::v1::schema::Error::resource_not_found(uri).into()
}

fn acp_error(error: AcpError) -> anyhow::Error {
    anyhow::Error::msg(error.to_string())
}
