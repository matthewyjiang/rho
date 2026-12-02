//! Tools a run serves its agent as one MCP server, [`SERVER_NAME`], carried
//! over the ACP connection itself (MCP-over-ACP, an agent that advertises
//! `mcpCapabilities.acp`).
//!
//! The run declares the server on `session/new` and on `session/resume`,
//! as an `acp` transport with an id of its own, since each run is a new
//! agent process. The agent then sends each MCP request to Rho as an
//! `mcp/message` request on the connection the driver already owns, so no
//! listener, socket or token exists: only the agent this run started can
//! call, and only while the run lasts. Recorded against claude-agent-acp
//! 0.114.0 (Claude Code 2.1.333), which bridges the server to Claude Code
//! and sends, in MCP 2026-07-28 with no `initialize`:
//! - `server/discover` and `tools/list`, without a session, while
//!   `session/new` is still unanswered;
//! - `tools/call`, naming the session and the agent's tool call
//!   (`toolCallId`) it runs for.
//!
//! The binding is Rho's own rather than the SDK's MCP-over-ACP server
//! (agent-client-protocol 5.6.1): on v1 only a new session can attach that
//! server (`SessionBuilder::with_mcp_server`), not a resumed one, and its
//! session handler is crate-private. Once the SDK attaches a server on
//! resume, this binding can go.
//!
//! What a tool does, and whether it may, is the [`AgentTools`] owner's: the
//! binding only checks the envelope. Each call draws its own card in the
//! run's journal, under the agent's tool call ([`CallCards`]), in place of
//! the card the agent shows for it.

use std::sync::{Arc, OnceLock};

use agent_client_protocol::{
    mcp_server::MCP_SERVER_UNAVAILABLE,
    v1::schema::{
        McpError, McpServer, McpServerAcp, McpServerAcpId, MessageMcpRequest, MessageMcpResponse,
        SessionId, ToolCallId,
    },
    v1::ConnectionTo,
    Agent, Error, Protocol, Responder, UntypedMessage,
};
use futures_util::future::BoxFuture;
use rho_tools::cancellation::RunCancellation;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, DiscoverResult, ErrorCode, Implementation,
    ListToolsResult, ProtocolVersion, RequestMetaObject, ServerCapabilities, ServerConfig, Tool,
};
use serde_json::{json, Map, Value};
use tokio::sync::mpsc;

use crate::cli_runtime::agent_event::{AgentEvent, ServedCard};

/// The name the agent knows the server by, which it prefixes the tools'
/// names with: Claude Code calls them `mcp__rho__<tool>`.
pub(crate) const SERVER_NAME: &str = "rho";

/// The ACP method that carries an MCP request to a server the client
/// declared.
pub(super) const MCP_MESSAGE: &str = "mcp/message";

/// The MCP revision the binding speaks; claude-agent-acp's binding sends
/// no other.
const PROTOCOL_VERSION: ProtocolVersion = ProtocolVersion::V_2026_07_28;

/// The tools a run serves its agent. The owner decides what each call may
/// do, as its own tool calls would; the agent's own permission asks for
/// them are approved (see [`super::AcpAgentPolicy::agent_tool`]).
///
/// A call's work must stop once its cancellation fires, since the run that
/// served it ended. The run may drop the call's future before then, so
/// work that outlives a poll must watch the token rather than rely on the
/// future being polled.
pub(crate) trait AgentTools: Send + Sync {
    /// The tools, as `tools/list` lists them.
    fn list(&self) -> Vec<Tool>;
    /// Whether [`Self::list`] lists a tool called `name`. Every permission
    /// ask and every call asks; override it where listing is costly.
    fn serves(&self, name: &str) -> bool {
        self.list().iter().any(|tool| tool.name == name)
    }
    /// Runs one call of a tool [`Self::serves`]. A tool's own failure is a
    /// result with `is_error`, not a missing one.
    fn call(&self, call: AgentToolCall) -> BoxFuture<'static, CallToolResult>;
}

/// One `tools/call` the agent made.
#[derive(Debug)]
pub(crate) struct AgentToolCall {
    pub(crate) name: String,
    pub(crate) arguments: Map<String, Value>,
    /// Fires once the run that served the call ends. Cancellation is per
    /// run only: the binding does not take MCP's per-request
    /// `notifications/cancelled`.
    pub(crate) cancellation: RunCancellation,
    /// Where the call draws its card.
    pub(crate) cards: CallCards,
}

/// Where one call draws its card: the run's journal, which its clients
/// follow and a reopen replays, under the agent's tool call, whose own card
/// the run holds back (see [`AgentEvent::ServedToolCall`]). The run draws
/// what it hears before each later message of the agent's, so the agent's
/// end of the call never overtakes the card. Once the run ended, nothing
/// draws.
#[derive(Clone, Debug)]
pub(crate) struct CallCards {
    key: ToolCallId,
    events: mpsc::UnboundedSender<AgentEvent>,
}

impl CallCards {
    /// The card's key: the agent's tool call, or one of the run's own for a
    /// call the agent named none for.
    pub(crate) fn key(&self) -> &ToolCallId {
        &self.key
    }

    /// Draws `card` on the call's card.
    pub(crate) fn draw(&self, card: ServedCard) {
        // The run ended: nobody follows it any more.
        let _ = self.events.send(AgentEvent::Served {
            call: self.key.clone(),
            card,
        });
    }
}

/// One run's server on its agent's connection.
pub(super) struct Served {
    tools: Arc<dyn AgentTools>,
    server_id: McpServerAcpId,
    /// The agent's session, once set up: a call must name it.
    session: OnceLock<SessionId>,
    /// Fires as the run ends, for every call still running.
    calls_over: RunCancellation,
    /// What the run renders: where calls draw their cards.
    events: mpsc::UnboundedSender<AgentEvent>,
}

/// Ends a run's calls when dropped, however the run ends: returning,
/// failing, panicking, or being dropped itself.
pub(super) struct EndsCalls(RunCancellation);

impl Drop for EndsCalls {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl Served {
    /// The run's server, whose calls draw their cards through `events`, which
    /// the run renders, and the guard that ends its calls with the run.
    pub(super) fn new(
        tools: Arc<dyn AgentTools>,
        events: mpsc::UnboundedSender<AgentEvent>,
    ) -> (Arc<Self>, EndsCalls) {
        let calls_over = RunCancellation::new();
        let served = Self {
            tools,
            // A run's own id: no other run's agent can address it.
            server_id: McpServerAcpId::new(format!("rho-{}", uuid::Uuid::new_v4().simple())),
            session: OnceLock::new(),
            calls_over: calls_over.clone(),
            events,
        };
        (Arc::new(served), EndsCalls(calls_over))
    }

    /// The `mcpServers` entry the session's setup request declares.
    pub(super) fn declaration(&self) -> McpServer {
        McpServer::Acp(McpServerAcp::new(SERVER_NAME, self.server_id.clone()))
    }

    /// The agent's session is set up as `session`.
    pub(super) fn set_up(&self, session: SessionId) {
        let _ = self.session.set(session);
    }

    /// Whether the server serves a tool called `name`.
    pub(super) fn serves(&self, name: &str) -> bool {
        self.tools.serves(name)
    }

    /// The answer to one `mcp/message` request. An `Err` is the binding's
    /// own refusal (the ACP error of the request); an MCP error travels
    /// inside the answer.
    async fn answer(self: Arc<Self>, params: Value) -> Result<Value, Error> {
        let request: MessageMcpRequest = serde_json::from_value(params)
            .map_err(|source| Error::invalid_params().data(source.to_string()))?;
        self.check(&request)?;
        let answer = self.serve(request).await;
        Ok(serde_json::to_value(answer).expect("MCP answers serialize"))
    }

    /// Refuses a request for another server, or a call for another
    /// session than the run's.
    fn check(&self, request: &MessageMcpRequest) -> Result<(), Error> {
        if request.server_id != self.server_id {
            return Err(Error::new(
                MCP_SERVER_UNAVAILABLE,
                format!("no MCP server `{}` on this connection", request.server_id),
            ));
        }
        // Discovery and listing act on nothing, and come before the session
        // exists.
        if request.method != "tools/call" {
            return Ok(());
        }
        match (&request.session_id, self.session.get()) {
            (Some(named), Some(own)) if named == own => Ok(()),
            (named, _) => Err(Error::invalid_params().data(json!({
                "sessionId": named,
                "reason": "a tools/call must name the session this run set up",
            }))),
        }
    }

    async fn serve(&self, request: MessageMcpRequest) -> MessageMcpResponse {
        let MessageMcpRequest {
            method,
            params,
            tool_call_id,
            ..
        } = request;
        let params = Value::Object(params.unwrap_or_default());
        let version = params
            .get("_meta")
            .cloned()
            .and_then(|meta| serde_json::from_value::<RequestMetaObject>(meta).ok())
            .and_then(|meta| meta.protocol_version());
        if version.as_ref() != Some(&PROTOCOL_VERSION) {
            return mcp_error(
                ErrorCode::UNSUPPORTED_PROTOCOL_VERSION,
                "Unsupported protocol version".into(),
                Some(json!({"supported": [PROTOCOL_VERSION], "requested": version})),
            );
        }
        let result = match method.as_str() {
            "server/discover" => to_value(DiscoverResult::from_server_info(
                vec![PROTOCOL_VERSION],
                ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
                    .with_server_info(Implementation::new(SERVER_NAME, env!("CARGO_PKG_VERSION"))),
            )),
            "tools/list" => to_value(ListToolsResult::with_all_items(self.tools.list())),
            "tools/call" => {
                let params: CallToolRequestParams = match serde_json::from_value(params) {
                    Ok(params) => params,
                    Err(source) => {
                        return mcp_error(ErrorCode::INVALID_PARAMS, source.to_string(), None)
                    }
                };
                if !self.serves(&params.name) {
                    let message = format!("Unknown tool: {}", params.name);
                    return mcp_error(ErrorCode::INVALID_PARAMS, message, None);
                }
                let key = tool_call_id.unwrap_or_else(|| {
                    ToolCallId::new(format!("rho-call-{}", uuid::Uuid::new_v4().simple()))
                });
                let call = AgentToolCall {
                    name: params.name.into_owned(),
                    arguments: params.arguments.unwrap_or_default(),
                    cancellation: self.calls_over.clone(),
                    cards: CallCards {
                        key,
                        events: self.events.clone(),
                    },
                };
                to_value(self.tools.call(call).await)
            }
            other => {
                let message = format!("Method not found: {other}");
                return mcp_error(ErrorCode::METHOD_NOT_FOUND, message, None);
            }
        };
        MessageMcpResponse::success(result)
    }
}

/// Answers one [`MCP_MESSAGE`] request, with or without a session, off the
/// dispatch loop: a call can wait on a person for as long as the turn
/// lasts.
pub(super) fn answer<Marker: Protocol>(
    served: Option<&Arc<Served>>,
    request: UntypedMessage,
    responder: Responder<Value, Marker>,
    cx: &ConnectionTo<Agent>,
) -> Result<(), Error> {
    let Some(served) = served else {
        return responder.respond_with_error(Error::new(
            MCP_SERVER_UNAVAILABLE,
            "the run serves no MCP server",
        ));
    };
    let answer = Arc::clone(served).answer(request.params);
    cx.spawn(async move {
        match answer.await {
            Ok(answer) => responder.respond(answer),
            Err(refused) => responder.respond_with_error(refused),
        }
    })
}

fn mcp_error(code: ErrorCode, message: String, data: Option<Value>) -> MessageMcpResponse {
    let error = McpError::new(code.0, message);
    MessageMcpResponse::error(match data {
        Some(data) => error.data(data),
        None => error,
    })
}

/// The wire form of an MCP result type, which always serializes.
fn to_value(result: impl serde::Serialize) -> Value {
    serde_json::to_value(result).expect("MCP result types serialize")
}

#[cfg(test)]
#[path = "agent_tools_tests.rs"]
mod tests;
