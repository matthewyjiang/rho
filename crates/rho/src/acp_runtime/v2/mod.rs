//! The ACP v2 client: one agent process's session on the draft protocol v2,
//! for a runtime whose policy asks for it ([`AcpProtocol::V2`]).
//!
//! v2 differs from v1 where it matters to the driver:
//! - `initialize` may answer v1, which this connection cannot carry: the run
//!   then starts the agent again on v1 ([`Driven::AgentSpeaksV1`]).
//! - The session mode is a config option, fenced in [`setup`].
//! - `session/prompt` only acknowledges the prompt. The turn ends with the
//!   session's `idle` state after the foreground work it started.
//! - Updates and the agent's requests arrive through the connection's
//!   handlers, not from the session handle; the turn takes them from there.
//! - A parent message steers the running turn as another `session/prompt`
//!   ([`turns`]).
//!
//! What the client renders is in [`updates`] and [`tool_calls`]; what the
//! agent asks is decided as on v1 ([`ask_bridge`]).
//!
//! [`AcpProtocol::V2`]: super::policy::AcpProtocol::V2

mod ask_bridge;
mod background;
mod options;
mod setup;
mod tool_calls;
mod turns;
mod updates;

use super::{
    agent_tools::{self, AgentTools, Served},
    connection,
    driver::{answer_extension, DriverContext, DriverOutcome},
    handshake::{bounded, error},
    person::Attendance,
    policy::{AcpAgentPolicy, AcpProtocol},
};
use agent_client_protocol::{
    v1::schema as v1,
    v2::{schema as v2, ConnectionTo, SessionSetup},
    Agent, Client, ConnectTo, Error, Handled, UntypedMessage,
};
use ask_bridge::AgentAsk;
use options::v1_options;
use serde::{de::DeserializeOwned, Serialize};
use setup::Initialized;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc;

/// What one connection to a run's agent came to.
pub(super) enum Driven {
    Ran(DriverOutcome),
    /// The agent answered v1 to a v2 `initialize`; nothing else was sent.
    AgentSpeaksV1,
}

/// What the agent sent a session, in the order it sent it: its updates, and
/// its answers to the turns' prompts. One stream, so a turn reads an answer
/// after the updates that came before it, such as the `idle` that ended a
/// turn before the agent took a prompt steered into it.
enum Inbound {
    Update(Box<v2::UpdateSessionNotification>),
    /// The answer to a `session/prompt`: that the agent took it, or why not.
    Took(Result<v2::PromptResponse, Error>),
}

/// What the agent sent, in order ([`Inbound`]), less what the session's
/// setup already read past.
struct Updates {
    tx: mpsc::UnboundedSender<Inbound>,
    rx: mpsc::UnboundedReceiver<Inbound>,
    queued: VecDeque<Inbound>,
}

impl Updates {
    /// Sets aside what arrived by the setup answer just read. A config
    /// update among it is no newer than the options that answer carries,
    /// and the latest list wins, so it is dropped; the rest waits for the
    /// turn.
    fn answered(&mut self) {
        while let Ok(inbound) = self.rx.try_recv() {
            if !matches!(
                &inbound,
                Inbound::Update(notification)
                    if matches!(notification.update, v2::SessionUpdate::ConfigOptionUpdate(_))
            ) {
                self.queued.push_back(inbound);
            }
        }
    }

    /// Called before the first prompt goes out: a state the session reported
    /// so far is of work before that prompt, so it is dropped. A config
    /// update since the last setup answer is newer than it, and is kept.
    fn prompting(&mut self) {
        while let Ok(inbound) = self.rx.try_recv() {
            self.queued.push_back(inbound);
        }
        self.queued.retain(|inbound| {
            !matches!(
                inbound,
                Inbound::Update(notification)
                    if matches!(notification.update, v2::SessionUpdate::StateUpdate(_))
            )
        });
    }

    /// Sends `prompt` on `session`; its answer arrives in order, as
    /// [`Inbound::Took`].
    fn prompt(
        &self,
        session: &agent_client_protocol::v2::ActiveSession<Agent>,
        prompt: Vec<v2::ContentBlock>,
    ) -> Result<(), Error> {
        let tx = self.tx.clone();
        // Called as the dispatch loop reads the answer, before what follows it.
        session
            .send_prompt_blocks(prompt)
            .on_receiving_result(async move |took| {
                let _ = tx.send(Inbound::Took(took));
                Ok(())
            })
    }

    async fn next(&mut self) -> Option<Inbound> {
        match self.queued.pop_front() {
            Some(inbound) => Some(inbound),
            // Never `None`: `self` holds a sender.
            None => self.rx.recv().await,
        }
    }
}

/// Converts between the v1 and v2 forms of a type whose wire shape v2 kept.
fn bridge<From: Serialize, To: DeserializeOwned>(value: &From) -> Result<To, Error> {
    serde_json::to_value(value)
        .and_then(serde_json::from_value)
        .map_err(|source| {
            error(format!(
                "acp: no other protocol form for {}: {source}",
                std::any::type_name::<From>()
            ))
        })
}

/// Runs one agent process's session on v2 to its end. `tools`, when set,
/// are served to the agent over the connection or a stdio bridge, as on v1.
pub(super) async fn run<P: AcpAgentPolicy>(
    transport: impl ConnectTo<Client> + 'static,
    policy: Arc<Mutex<P>>,
    context: DriverContext<'_>,
    tools: Option<Arc<dyn AgentTools>>,
) -> Result<Driven, String> {
    let DriverContext {
        prompt,
        cwd,
        resume,
        cancellation,
        inbox,
        renderer,
        sink,
        person,
        prompt_results,
        background_work,
        adapter,
    } = context;
    let (events_tx, mut events_rx) = mpsc::unbounded_channel();
    let (asks_tx, mut asks_rx) = mpsc::unbounded_channel();
    let forms_tx = asks_tx.clone();
    let (updates_tx, updates_rx) = mpsc::unbounded_channel();
    let mut updates = Updates {
        tx: updates_tx.clone(),
        rx: updates_rx,
        queued: VecDeque::new(),
    };
    // The guard ends the server's calls however the run ends.
    let (served, _ends_calls) = tools
        .map(|tools| Served::new(tools, events_tx.clone()))
        .unzip();
    let mcp = served.clone();
    let (session_renderer, session_sink) = (&mut *renderer, &mut *sink);
    let extension_policy = Arc::clone(&policy);
    let extension_tx = events_tx.clone();
    let outcome = Client
        .v2()
        .name("rho")
        .on_receive_notification(
            async move |notification: v2::UpdateSessionNotification, _cx| {
                let _ = updates_tx.send(Inbound::Update(Box::new(notification)));
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: v2::RequestPermissionRequest, responder, _cx| {
                // Asked during setup, it waits for the first turn; asked
                // after the last, it is dropped and the request fails.
                let _ = asks_tx.send(AgentAsk::Permission(request, responder));
                Ok(())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: v2::CreateElicitationRequest, responder, _cx| {
                let _ = forms_tx.send(AgentAsk::Form(request, responder));
                Ok(())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: UntypedMessage, responder, cx| {
                if request.method == agent_tools::MCP_MESSAGE {
                    agent_tools::answer(mcp.as_ref(), request, responder, &cx.into_raw())?;
                } else {
                    answer_extension(&extension_policy, request, responder, &extension_tx)?;
                }
                Ok(Handled::Yes)
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(transport, async move |cx: ConnectionTo<Agent>| {
            let (renderer, sink) = (session_renderer, session_sink);
            let initialized = tokio::select! {
                biased;
                _ = cancellation.cancelled() => return Ok(Driven::Ran(DriverOutcome::stopped(renderer, None))),
                initialized = setup::initialize(&cx, Attendance::of(person)) => initialized?,
            };
            let (mcp_over_acp, image) = match initialized {
                Initialized::SpeaksV1 { version, image } => {
                    if let Some(adapter) = adapter {
                        adapter.initialized(AcpProtocol::V2, AcpProtocol::V1, version, image);
                    }
                    return Ok(Driven::AgentSpeaksV1);
                }
                Initialized::V2 {
                    version,
                    mcp_over_acp,
                    image,
                } => {
                    if let Some(adapter) = adapter {
                        adapter.initialized(AcpProtocol::V2, AcpProtocol::V2, Some(version), image);
                    }
                    (mcp_over_acp, image)
                }
            };
            if prompt.has_images() && !image {
                return Err(error(
                    "acp: the agent does not take image prompts: it does not advertise session.prompt.image",
                ));
            }
            let session_meta = policy.lock().expect("ACP policy").session_meta();
            let served = connection::serve(served.as_deref(), mcp_over_acp, "session.mcp.acp", renderer, sink);
            let mcp_servers = served
                .iter()
                .map(|served| setup::mcp_server(served.declaration()))
                .collect::<Result<Vec<_>, _>>()?;
            let (session, offered) = match resume {
                None => {
                    let request = v2::NewSessionRequest::new(cwd.to_path_buf())
                        .meta(session_meta)
                        .mcp_servers(mcp_servers);
                    let SessionSetup { session, response, .. } = tokio::select! {
                        biased;
                        _ = cancellation.cancelled() => return Ok(Driven::Ran(DriverOutcome::stopped(renderer, None))),
                        setup = bounded("session/new", cx.build_session_from(request).start_session().block_task()) => setup?,
                    };
                    updates.answered();
                    policy
                        .lock()
                        .expect("ACP policy")
                        .config_seen(&v1_options(&response.config_options));
                    (session, response.config_options)
                }
                Some(id) => {
                    // Rho keeps its own transcript, so nothing replays.
                    let request = v2::ResumeSessionRequest::new(id.to_owned(), cwd.to_path_buf())
                        .meta(session_meta)
                        .mcp_servers(mcp_servers);
                    let SessionSetup { session, response, .. } = tokio::select! {
                        biased;
                        _ = cancellation.cancelled() => return Ok(Driven::Ran(DriverOutcome::stopped(renderer, None))),
                        setup = bounded("session/resume", async {
                            Ok(cx.resume_session_from(request).start_session().block_task().await)
                        }) => match setup? {
                            Ok(setup) => setup,
                            Err(refused) => return Err(connection::resume_refused(sink, refused)),
                        },
                    };
                    updates.answered();
                    (session, response.config_options)
                }
            };
            if let Some(served) = served {
                served.set_up(v1::SessionId::new(session.session_id().to_string()));
            }
            tokio::select! {
                biased;
                // Before its prompt: nothing resumes a session that never
                // took one.
                _ = cancellation.cancelled() => return Ok(Driven::Ran(DriverOutcome::stopped(renderer, None))),
                fenced = setup::require_mode_and_config(&session, &offered, &policy, &mut updates) => fenced?,
            }
            let context = turns::Turns { prompt, cancellation, inbox, renderer, sink, prompt_results, served, person, background_work };
            let incoming = turns::Incoming { updates: &mut updates, asks: &mut asks_rx, events: &mut events_rx };
            turns::run(&session, &policy, context, incoming)
                .await
                .map(Driven::Ran)
        })
        .await;
    connection::ended(outcome, cancellation, renderer, sink, Driven::Ran)
}
