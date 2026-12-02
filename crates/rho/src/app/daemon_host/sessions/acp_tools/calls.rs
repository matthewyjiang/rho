//! One turn's calls of the tools rho serves the agent. Each runs on the
//! turn's tool host, on a task the ACP driver spawned; what it asks a
//! person it hands the turn ([`ServedAsk`]), which puts it to the person as
//! the session's input request and hands the answer back
//! ([`ServedApproval::answer`], [`ServedQuestion::answer`]).

use std::{collections::HashSet, sync::Arc};

use futures_util::future::BoxFuture;
use rho_sdk::{
    tool::ToolOutput, ApprovalDecision, HostInputRefusal, HostInputResponse, PendingApproval,
    PendingToolHostInput, ToolCallId, ToolHost, ToolHostCall, ToolHostEvent,
};
use rmcp::model::{CallToolResult, ContentBlock, Tool};
use serde_json::Value;
use tokio::sync::{mpsc, watch};

use crate::acp_runtime::agent_tools::{AgentToolCall, AgentTools};

/// What a served call hands the turn.
pub(in crate::app::daemon_host::sessions) enum ServedAsk {
    /// An approval a call needs, which names the call.
    Approval(PendingApproval),
    /// A question call `call` asks.
    Question {
        call: ToolCallId,
        input: PendingToolHostInput,
    },
    /// Call `call` ended, however it did: nobody need answer what it still
    /// asks.
    Ended(ToolCallId),
}

/// A served call's approval the person has yet to answer.
pub(in crate::app::daemon_host::sessions) struct ServedApproval {
    /// The call that needs it, when the request names one.
    pub(in crate::app::daemon_host::sessions) call: Option<ToolCallId>,
    pub(in crate::app::daemon_host::sessions) approval: PendingApproval,
}

impl ServedApproval {
    /// Hands the call the person's `decision`. A call that stopped waiting
    /// takes none.
    pub(in crate::app::daemon_host::sessions) fn answer(mut self, decision: ApprovalDecision) {
        let _ = self.approval.respond(decision);
    }
}

/// A served call's question the person has yet to answer.
pub(in crate::app::daemon_host::sessions) struct ServedQuestion {
    pub(in crate::app::daemon_host::sessions) call: ToolCallId,
    pub(in crate::app::daemon_host::sessions) input: PendingToolHostInput,
}

impl ServedQuestion {
    /// Hands the call the person's `answer`, or their refusal. A call that
    /// stopped waiting takes none.
    pub(in crate::app::daemon_host::sessions) fn answer(
        mut self,
        answer: Result<HostInputResponse, HostInputRefusal>,
    ) {
        let delivered = match answer {
            Ok(response) => self.input.respond(response),
            Err(refusal) => self.input.refuse(refusal),
        };
        if let Err(error) = delivered {
            tracing::debug!(%error, "a served tool's question took no answer");
        }
    }
}

/// The host a turn's calls run on, or why the turn has none, which each
/// call then fails with.
pub(super) type TurnHost = Result<ToolHost, String>;

/// One turn's side of the served tools: what its run serves the agent.
pub(super) struct TurnCalls {
    listed: Arc<[Tool]>,
    names: Arc<HashSet<String>>,
    /// The turn's host as it stands: the turn swaps it when its mode
    /// changes, as when the agent leaves plan mode. A call runs on the one
    /// it started on.
    host: watch::Receiver<TurnHost>,
    asks: mpsc::UnboundedSender<ServedAsk>,
}

impl TurnCalls {
    pub(super) fn new(
        listed: Arc<[Tool]>,
        names: Arc<HashSet<String>>,
        host: watch::Receiver<TurnHost>,
        asks: mpsc::UnboundedSender<ServedAsk>,
    ) -> Self {
        Self {
            listed,
            names,
            host,
            asks,
        }
    }
}

impl AgentTools for TurnCalls {
    fn list(&self) -> Vec<Tool> {
        self.listed.to_vec()
    }

    fn serves(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    fn call(&self, call: AgentToolCall) -> BoxFuture<'static, CallToolResult> {
        let host = self.host.borrow().clone();
        Box::pin(run_call(host, self.asks.clone(), call))
    }
}

/// Runs `call` on `host`, handing what it asks to the turn through `asks`.
async fn run_call(
    host: TurnHost,
    asks: mpsc::UnboundedSender<ServedAsk>,
    call: AgentToolCall,
) -> CallToolResult {
    let AgentToolCall {
        name,
        arguments,
        tool_call,
        cancellation,
    } = call;
    let host = match host {
        Ok(host) => host,
        Err(why) => return failed(why),
    };
    // The agent's own id for the call, so the input requests it opens name
    // the card the agent shows for it.
    let id = tool_call
        .and_then(|id| ToolCallId::from_string(id.to_string()).ok())
        .unwrap_or_default();
    let started = host.start(ToolHostCall::new(name, Value::Object(arguments)).with_id(id.clone()));
    let mut run = match started {
        Ok(run) => run,
        Err(error) => return failed(error.to_string()),
    };
    // However the call ends, dropped with its run too, the turn withdraws
    // what it still asks.
    let _ended = EndedCall {
        asks: asks.clone(),
        call: id.clone(),
    };
    loop {
        tokio::select! {
            // The run that served the call ended.
            () = cancellation.cancelled() => {
                run.cancel();
                break;
            }
            event = run.next_event() => match event {
                Some(ToolHostEvent::HostInputRequested(input)) => {
                    let _ = asks.send(ServedAsk::Question { call: id.clone(), input });
                }
                // The agent shows the call on its own card, which rho's
                // progress does not reach.
                Some(ToolHostEvent::Progress(_)) => {}
                // An event a newer SDK adds.
                Some(_) => {}
                None => break,
            },
        }
    }
    result_of(run.outcome().await)
}

/// Tells the turn its call ended, as it drops.
struct EndedCall {
    asks: mpsc::UnboundedSender<ServedAsk>,
    call: ToolCallId,
}

impl Drop for EndedCall {
    fn drop(&mut self) {
        // A turn that ended withdrew everything already.
        let _ = self.asks.send(ServedAsk::Ended(self.call.clone()));
    }
}

/// The MCP result of a call that ended with `outcome`: its text and
/// images, an error for a tool's failure.
fn result_of(outcome: Result<ToolOutput, rho_sdk::Error>) -> CallToolResult {
    let output = match outcome {
        Ok(output) => output,
        Err(error) => return failed(error.to_string()),
    };
    let mut content = Vec::new();
    if !output.content().is_empty() || output.images().is_empty() {
        content.push(ContentBlock::text(output.content()));
    }
    content.extend(
        output
            .images()
            .iter()
            .map(|image| ContentBlock::image(image.data.clone(), image.mime_type.clone())),
    );
    if output.is_failure() {
        CallToolResult::error(content)
    } else {
        CallToolResult::success(content)
    }
}

fn failed(message: String) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message)])
}
