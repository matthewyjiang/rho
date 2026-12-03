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
//!   handlers, not from the session handle.
//!
//! What the client renders is in [`updates`]. It answers no permission ask
//! and no question on v2: an ask is declined, and it advertises no
//! elicitation.
//!
//! [`AcpProtocol::V2`]: super::policy::AcpProtocol::V2

mod setup;
mod turns;
mod updates;

use super::{
    agent_tools::{self, AgentTools, Served},
    driver::{answer_extension, render, DriverContext, DriverOutcome},
    handshake::{bounded, error},
    policy::AcpAgentPolicy,
};
use crate::cli_runtime::agent_event::AgentEvent;
use agent_client_protocol::{
    v1::schema as v1,
    v2::{schema as v2, ConnectionTo, SessionSetup},
    Agent, Client, ConnectTo, Error, Handled, UntypedMessage,
};
use serde::{de::DeserializeOwned, Serialize};
use setup::Initialized;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// What one connection to a run's agent came to.
pub(super) enum Driven {
    Ran(DriverOutcome),
    /// The agent answered v1 to a v2 `initialize`; nothing else was sent.
    AgentSpeaksV1,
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

/// The agent's v2 config options in v1 form, which the policy and the
/// shared select checks take. v2 renamed an option's `id` to `configId`
/// and kept the rest of a select. An option without a v1 form is left out,
/// so a check of it fails as unadvertised.
fn v1_options(options: &[v2::SessionConfigOption]) -> Vec<v1::SessionConfigOption> {
    options
        .iter()
        .filter_map(|option| {
            let mut value = serde_json::to_value(option).ok()?;
            let fields = value.as_object_mut()?;
            let id = fields.remove("configId")?;
            fields.insert("id".into(), id);
            serde_json::from_value(value).ok()
        })
        .collect()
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
        person: _,
        prompt_results,
    } = context;
    let (events_tx, mut events_rx) = mpsc::unbounded_channel();
    let (updates_tx, mut updates_rx) = mpsc::unbounded_channel();
    // The guard ends the server's calls however the run ends.
    let (served, _ends_calls) = tools
        .map(|tools| Served::new(tools, events_tx.clone()))
        .unzip();
    let mcp = served.clone();
    let (session_renderer, session_sink) = (&mut *renderer, &mut *sink);
    let extension_policy = Arc::clone(&policy);
    let extension_tx = events_tx.clone();
    let declined_tx = events_tx.clone();
    let outcome = Client
        .v2()
        .name("rho")
        .on_receive_notification(
            async move |notification: v2::UpdateSessionNotification, _cx| {
                let _ = updates_tx.send(notification);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: v2::RequestPermissionRequest, responder, _cx| {
                let _ = declined_tx.send(AgentEvent::Notice(format!(
                    "acp: declined the agent's permission ask `{}`: rho answers none on ACP v2",
                    request.title
                )));
                responder.respond(v2::RequestPermissionResponse::new(
                    v2::RequestPermissionOutcome::Cancelled(v2::CancelledPermissionOutcome::new()),
                ))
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
                initialized = setup::initialize(&cx) => initialized?,
            };
            let mcp_over_acp = match initialized {
                Initialized::SpeaksV1 => return Ok(Driven::AgentSpeaksV1),
                Initialized::V2 { mcp_over_acp } => mcp_over_acp,
            };
            let session_meta = policy.lock().expect("ACP policy").session_meta();
            // Over the connection to an agent that takes it there, else
            // over a stdio bridge, as on v1.
            let served = match (served.as_deref(), mcp_over_acp) {
                (Some(served), true) => Some(served),
                (Some(served), false) => match served.open_bridge() {
                    Ok(()) => Some(served),
                    Err(why) => {
                        render(renderer, sink, AgentEvent::Notice(format!("acp: the agent takes no MCP server over its connection (session.mcp.acp), and rho could not serve it one over stdio, so it gets none of rho's tools: {why}")));
                        None
                    }
                },
                (None, _) => None,
            };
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
                        // The agent's own refusal, not a timeout or sign-in,
                        // says the conversation is not there to resume.
                        setup = bounded("session/resume", async {
                            Ok(cx.resume_session_from(request).start_session().block_task().await)
                        }) => match setup? {
                            Ok(setup) => setup,
                            Err(refused) => {
                                if refused.code != agent_client_protocol::ErrorCode::AUTH_REQUIRED {
                                    sink.conversation_not_restored();
                                }
                                return Err(error(format!("acp: session/resume: {refused}")));
                            }
                        },
                    };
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
                fenced = setup::require_mode_and_config(&session, &offered, &policy) => fenced?,
            }
            let context = DriverContext { prompt, cwd, resume, cancellation, inbox, renderer, sink, person: None, prompt_results };
            turns::run(&session, &policy, context, &mut updates_rx, &mut events_rx)
                .await
                .map(Driven::Ran)
        })
        .await;
    match outcome {
        Ok(outcome) => Ok(outcome),
        // Local cancellation is authoritative on every path, as on v1.
        Err(source) if cancellation.is_cancelled() => {
            render(
                renderer,
                sink,
                AgentEvent::Notice(format!("acp: after cancellation: {source}")),
            );
            Ok(Driven::Ran(DriverOutcome::stopped(renderer, None)))
        }
        Err(source) => Err(format!("acp: {source}")),
    }
}
