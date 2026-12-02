//! A run serves its agent Rho's tools as an MCP server carried over the ACP
//! connection: the agent discovers, lists and calls them with `mcp/message`,
//! and the run refuses what is not its own server's or session's.

use super::{AgentToolCall, AgentTools};
use crate::acp_runtime::{
    permission::PermissionDecision,
    scripted_agent::{Record, Script, ScriptedAgent, Step},
    session::run_on_channel,
    test_support::*,
};
use agent_client_protocol::{
    v1::schema::{
        ContentChunk, PermissionOption, PermissionOptionKind, SessionUpdate, StopReason,
        ToolCallUpdate, ToolCallUpdateFields,
    },
    Channel,
};
use futures_util::future::BoxFuture;
use pretty_assertions::assert_eq;
use rmcp::model::{CallToolResult, ContentBlock, Tool};
use serde_json::{json, Map, Value};
use std::sync::Arc;

/// One tool, `echo`, whose result is the call it heard.
struct Echo;

impl AgentTools for Echo {
    fn list(&self) -> Vec<Tool> {
        vec![Tool::new("echo", "Echoes the call", Arc::new(Map::new()))]
    }

    fn call(&self, call: AgentToolCall) -> BoxFuture<'static, CallToolResult> {
        let heard = json!({
            "name": call.name,
            "arguments": call.arguments,
            "toolCall": call.cards.key(),
        });
        Box::pin(
            async move { CallToolResult::success(vec![ContentBlock::text(heard.to_string())]) },
        )
    }
}

/// An `mcp/message` envelope for Rho's server, in the MCP revision
/// claude-agent-acp sends.
fn envelope(method: &str, params: Value, session: Option<&str>, tool_call: Option<&str>) -> Value {
    let mut params = params;
    params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28"});
    let mut envelope = json!({
        "serverId": "$server",
        "requestId": method,
        "method": method,
        "params": params,
    });
    if let Some(session) = session {
        envelope["sessionId"] = json!(session);
    }
    if let Some(tool_call) = tool_call {
        envelope["toolCallId"] = json!(tool_call);
    }
    envelope
}

fn mcp(method: &str, params: Value, session: Option<&str>, tool_call: Option<&str>) -> Step {
    Step::Mcp {
        envelope: envelope(method, params, session, tool_call),
    }
}

fn end() -> Vec<Step> {
    vec![
        Step::Update {
            update: Box::new(SessionUpdate::AgentMessageChunk(ContentChunk::new(
                "done".to_owned().into(),
            ))),
        },
        Step::Stop {
            reason: StopReason::EndTurn,
        },
    ]
}

/// Runs `script` with `Echo` served, under a policy that rejects every ask
/// it decides; returns what the agent recorded.
async fn serve(script: Script, resume: Option<&str>) -> Record {
    let dir = tempfile::tempdir().unwrap();
    let mut request = request(dir.path(), None);
    request.overrides.agent_tools = Some(Arc::new(Echo));
    request.overrides.resume = resume.map(str::to_owned);
    let mut policy = TestPolicy::new(dir.path());
    policy.decision = PermissionDecision::Reject;
    let (client, agent) = Channel::duplex();
    let (fake, record, _signals) = ScriptedAgent::new(script);
    tokio::time::timeout(TEST_BUDGET, async {
        let (client, agent) =
            tokio::join!(run_on_channel(request, policy, client), fake.run(agent));
        client.unwrap();
        agent.unwrap();
    })
    .await
    .expect("ACP runtime/agent finished");
    let record = std::mem::take(&mut *record.lock().unwrap());
    record
}

/// The `mcpServers` each session setup request declared, with a server id
/// shaped as a run's own (`rho-` and a UUID) replaced by `"<server>"`.
fn declared(record: &Record) -> Vec<(String, Value)> {
    record
        .declared_servers()
        .into_iter()
        .map(|(method, mut servers)| {
            for server in &mut servers {
                let id = server["serverId"].as_str().unwrap_or_default();
                let own = id
                    .strip_prefix("rho-")
                    .is_some_and(|uuid| uuid::Uuid::try_parse(uuid).is_ok());
                if own {
                    server["serverId"] = json!("<server>");
                }
            }
            (method, Value::Array(servers))
        })
        .collect()
}

fn mcp_replies(record: &Record) -> Vec<Value> {
    record
        .replies
        .iter()
        .filter(|reply| reply["method"] == "mcp/message")
        .cloned()
        .collect()
}

// Covers: an agent that takes MCP over ACP is declared Rho's server on
// `session/new`; it discovers and lists the tools without a session while
// `session/new` is still unanswered, as claude-agent-acp does; the
// run approves its permission ask for a served tool although the policy
// rejects every ask it decides, and a call reaches the tools with its
// arguments and the agent's tool call id, its result going back as the MCP
// result.
// Owner: ACP driver (MCP-over-ACP server).
#[tokio::test]
async fn a_run_serves_its_tools_over_the_connection() {
    let record = serve(
        Script {
            mcp_over_acp: true,
            setup_mcp: vec![
                envelope("server/discover", json!({}), None, None),
                envelope("tools/list", json!({}), None, None),
            ],
            turns: vec![[
                vec![
                    Step::Permission {
                        call: Box::new(
                            ToolCallUpdate::new("call-1", ToolCallUpdateFields::new())
                                .meta(json!({"tool": "echo"}).as_object().cloned()),
                        ),
                        options: vec![
                            PermissionOption::new("yes", "Allow", PermissionOptionKind::AllowOnce),
                            PermissionOption::new("no", "Reject", PermissionOptionKind::RejectOnce),
                        ],
                    },
                    mcp(
                        "tools/call",
                        json!({"name": "echo", "arguments": {"text": "hi"}}),
                        Some("$session"),
                        Some("call-1"),
                    ),
                ],
                end(),
            ]
            .concat()],
            ..Script::default()
        },
        None,
    )
    .await;

    assert_eq!(
        declared(&record),
        vec![(
            "session/new".to_owned(),
            json!([{"type": "acp", "name": "rho", "serverId": "<server>"}])
        )]
    );
    assert_eq!(
        mcp_replies(&record),
        vec![
            json!({"method": "mcp/message", "result": {"result": {
                "resultType": "complete",
                "supportedVersions": ["2026-07-28"],
                "capabilities": {"tools": {}},
                "ttlMs": 0,
                "cacheScope": "private",
                "_meta": {"io.modelcontextprotocol/serverInfo": {
                    "name": "rho",
                    "version": env!("CARGO_PKG_VERSION"),
                }},
            }}}),
            json!({"method": "mcp/message", "result": {"result": {
                "resultType": "complete",
                "tools": [{
                    "name": "echo",
                    "description": "Echoes the call",
                    "inputSchema": {},
                }],
            }}}),
            json!({"method": "mcp/message", "result": {"result": {
                "resultType": "complete",
                "content": [{
                    "type": "text",
                    "text": json!({
                        "name": "echo",
                        "arguments": {"text": "hi"},
                        "toolCall": "call-1",
                    }).to_string(),
                }],
                "isError": false,
            }}}),
        ]
    );
    let permission = record
        .replies
        .iter()
        .find(|reply| reply["method"] == "session/request_permission")
        .unwrap();
    assert_eq!(
        permission["result"]["outcome"],
        json!({"outcome": "selected", "optionId": "yes"})
    );
}

// Covers: the run answers only its own server and session. A request for
// another server is refused as unavailable (-33001); a call naming another
// session, or none, is refused as invalid; inside the binding, another MCP
// revision, an unknown tool and an unknown method are MCP errors.
// Owner: ACP driver (MCP-over-ACP server).
#[tokio::test]
async fn a_run_refuses_what_its_server_does_not_serve() {
    let other_server = Step::Mcp {
        envelope: json!({
            "serverId": "rho-someone-else",
            "requestId": "1",
            "method": "tools/list",
            "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"}},
        }),
    };
    let old_revision = Step::Mcp {
        envelope: json!({
            "serverId": "$server",
            "requestId": "2",
            "method": "tools/list",
            "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": "2025-06-18"}},
        }),
    };
    let echo = json!({"name": "echo", "arguments": {}});
    let record = serve(
        Script {
            mcp_over_acp: true,
            turns: vec![[
                vec![
                    other_server,
                    mcp("tools/call", echo.clone(), Some("another-session"), None),
                    mcp("tools/call", echo, None, None),
                    old_revision,
                    mcp(
                        "tools/call",
                        json!({"name": "bash"}),
                        Some("$session"),
                        None,
                    ),
                    mcp("prompts/list", json!({}), None, None),
                ],
                end(),
            ]
            .concat()],
            ..Script::default()
        },
        None,
    )
    .await;

    let codes: Vec<(Option<i64>, Option<i64>)> = mcp_replies(&record)
        .iter()
        .map(|reply| {
            (
                reply["error"]["code"].as_i64(),
                reply["result"]["error"]["code"].as_i64(),
            )
        })
        .collect();
    assert_eq!(
        codes,
        vec![
            (Some(-33001), None),
            (Some(-32602), None),
            (Some(-32602), None),
            (None, Some(-32022)),
            (None, Some(-32602)),
            (None, Some(-32601)),
        ]
    );
}

// Covers: a later turn's process, resuming the agent's session, declares the
// server again, since the agent process is new; an agent that takes no MCP
// over ACP is declared none, and its run still completes.
// Owner: ACP driver (MCP-over-ACP server).
#[tokio::test]
async fn each_setup_declares_the_server_to_an_agent_that_takes_it() {
    let resumed = serve(
        Script {
            mcp_over_acp: true,
            turns: vec![],
            resumed_turns: Some(vec![end()]),
            ..Script::default()
        },
        Some("earlier-session"),
    )
    .await;
    assert_eq!(
        declared(&resumed),
        vec![(
            "session/resume".to_owned(),
            json!([{"type": "acp", "name": "rho", "serverId": "<server>"}])
        )]
    );

    let record = serve(
        Script {
            turns: vec![end()],
            ..Script::default()
        },
        None,
    )
    .await;
    assert_eq!(
        declared(&record),
        vec![("session/new".to_owned(), json!([]))]
    );
}

/// One tool, `wait`, that says when a call starts and runs until the run's
/// cancellation stops it, then says so.
struct Waits {
    started: tokio::sync::mpsc::UnboundedSender<()>,
    stopped: tokio::sync::mpsc::UnboundedSender<()>,
}

impl AgentTools for Waits {
    fn list(&self) -> Vec<Tool> {
        vec![Tool::new("wait", "Waits", Arc::new(Map::new()))]
    }

    fn call(&self, call: AgentToolCall) -> BoxFuture<'static, CallToolResult> {
        let (started, stopped) = (self.started.clone(), self.stopped.clone());
        // Work runs on a task of its own, as a host's tools do: the run may
        // drop the future it was handed.
        let work = tokio::spawn(async move {
            let _ = started.send(());
            call.cancellation.cancelled().await;
            let _ = stopped.send(());
        });
        Box::pin(async move {
            let _ = work.await;
            CallToolResult::error(vec![ContentBlock::text("cancelled")])
        })
    }
}

// Covers: a call still running when the run is cancelled stops: the run
// fires its cancellation rather than leaving the tool running.
// Owner: ACP driver (MCP-over-ACP server).
#[tokio::test]
async fn a_call_stops_when_its_run_ends() {
    let dir = tempfile::tempdir().unwrap();
    let mut request = request(dir.path(), None);
    let (started_tx, mut started) = tokio::sync::mpsc::unbounded_channel();
    let (stopped_tx, mut stopped) = tokio::sync::mpsc::unbounded_channel();
    request.overrides.agent_tools = Some(Arc::new(Waits {
        started: started_tx,
        stopped: stopped_tx,
    }));
    let cancellation = request.cancellation.clone();
    let (client, agent) = Channel::duplex();
    let (fake, _record, _signals) = ScriptedAgent::new(Script {
        mcp_over_acp: true,
        turns: vec![vec![
            mcp(
                "tools/call",
                json!({"name": "wait"}),
                Some("$session"),
                None,
            ),
            Step::Hang,
        ]],
        ..Script::default()
    });
    tokio::time::timeout(TEST_BUDGET, async {
        let cancel = async {
            started.recv().await.expect("the call started");
            cancellation.cancel();
        };
        let (client, _agent, ()) = tokio::join!(
            run_on_channel(request, TestPolicy::new(dir.path()), client),
            fake.run(agent),
            cancel
        );
        client.unwrap();
        stopped.recv().await.expect("the call stopped");
    })
    .await
    .expect("cancelled run stopped its call");
}
