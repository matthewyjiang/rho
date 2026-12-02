//! The stdio bridge's own envelope: who may connect, and calls that outlast
//! one MCP call. Each test speaks to `serve` over an in-memory stream, as
//! the relay would over the endpoint.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use agent_client_protocol::v1::schema::ToolCallId;
use futures_util::future::BoxFuture;
use pretty_assertions::assert_eq;
use rho_tools::cancellation::RunCancellation;
use rmcp::{
    model::{CallToolRequestParams, CallToolResult, ContentBlock, Tool},
    service::RunningService,
    RoleClient, ServiceExt,
};
use serde_json::{json, Map, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    sync::{mpsc, Notify},
};

use super::{relay_program, serve, Announced, BridgeCalls, Parked, ToolCalls};
use crate::{
    acp_runtime::agent_tools::{parked::CALL_WAIT, AgentToolCall, AgentTools},
    cli_runtime::agent_event::AgentEvent,
};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// One tool, `slow`, whose call ends once the test lets it, answering the
/// key its card is drawn under.
struct Slow {
    release: Arc<Notify>,
}

impl AgentTools for Slow {
    fn list(&self) -> Vec<Tool> {
        vec![Tool::new("slow", "Ends when let", Arc::new(Map::new()))]
    }

    fn call(&self, call: AgentToolCall) -> BoxFuture<'static, CallToolResult> {
        let release = Arc::clone(&self.release);
        let key = call.cards.key().to_string();
        Box::pin(async move {
            release.notified().await;
            CallToolResult::success(vec![ContentBlock::text(key)])
        })
    }
}

/// The bridge's calls of `Slow`, and the events their cards draw.
fn bridge_calls(release: &Arc<Notify>) -> (Arc<BridgeCalls>, mpsc::UnboundedReceiver<AgentEvent>) {
    let (events, drawn) = mpsc::unbounded_channel();
    let calls = BridgeCalls {
        calls: ToolCalls {
            tools: Arc::new(Slow {
                release: Arc::clone(release),
            }),
            over: RunCancellation::new(),
            events,
        },
        announced: Announced::default(),
        parked: Parked::default(),
    };
    (Arc::new(calls), drawn)
}

/// The bridge serving one connection, and the relay's end of it.
fn connection(calls: Arc<BridgeCalls>) -> (DuplexStream, tokio::task::JoinHandle<()>) {
    let (relay, bridge) = tokio::io::duplex(64 * 1024);
    let served = tokio::spawn(async move { serve(bridge, TOKEN, calls).await });
    (relay, served)
}

/// An MCP client on `relay`, once it presented the token.
async fn client(mut relay: DuplexStream) -> RunningService<RoleClient, ()> {
    relay
        .write_all(format!("{TOKEN}\n").as_bytes())
        .await
        .unwrap();
    ().serve(relay).await.unwrap()
}

// Covers: a connection is served only once it presents the run's token as
// its first line: one presenting another token, a prefix of it, or none
// before it closes is closed at once, unserved; the token opens MCP, whose
// listing is the run's tools and `await`. Kills: the token check dropped
// or loosened to a prefix (any local process of the user's could call the
// session's tools), `await` left unlisted (agy cannot wait on a parked
// call).
// Owner: stdio bridge (admission).
#[tokio::test]
async fn only_the_runs_token_opens_its_tools() {
    let release = Arc::new(Notify::new());
    let mut refused = Vec::new();
    for presented in [
        format!("{}\n", "f".repeat(64)),
        format!("{}\n", &TOKEN[..32]),
        String::new(),
    ] {
        let (calls, _drawn) = bridge_calls(&release);
        let (mut relay, served) = connection(calls);
        relay.write_all(presented.as_bytes()).await.unwrap();
        // A request a served connection answers, refused or not.
        relay.write_all(LIST_REQUEST.as_bytes()).await.unwrap();
        relay.shutdown().await.unwrap();
        // Unserved: the bridge drops the connection without a byte.
        let mut heard = Vec::new();
        relay.read_to_end(&mut heard).await.unwrap();
        served.await.unwrap();
        refused.push(heard);
    }
    let (calls, _drawn) = bridge_calls(&release);
    let (relay, _served) = connection(calls);
    let listed: Vec<String> = client(relay)
        .await
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|tool| tool.name.into_owned())
        .collect();

    assert_eq!(
        (refused, listed),
        (
            vec![Vec::new(); 3],
            vec!["slow".to_owned(), "await".to_owned()]
        )
    );
}

/// A `tools/list` request as agy sends one, which a connection the bridge
/// served answers.
const LIST_REQUEST: &str = concat!(
    r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{"#,
    r#""io.modelcontextprotocol/protocolVersion":"2026-07-28"}}}"#,
    "\n"
);

/// The text of `result`, and whether it is an error.
fn text_of(result: &CallToolResult) -> (String, bool) {
    let text = result
        .content
        .iter()
        .filter_map(|block| block.as_text().map(|text| text.text.clone()))
        .collect();
    (text, result.is_error == Some(true))
}

/// The parked call's id a still-running answer gives, in its structured
/// content.
fn parked_id(result: &CallToolResult) -> String {
    let id = result
        .structured_content
        .as_ref()
        .map(|content| &content["id"]);
    id.and_then(Value::as_str)
        .expect("a still-running answer names its id")
        .to_owned()
}

fn call(name: &str, arguments: Value) -> CallToolRequestParams {
    let Value::Object(arguments) = arguments else {
        unreachable!("arguments are an object");
    };
    CallToolRequestParams::new(name.to_owned()).with_arguments(arguments)
}

// Covers: a call still running when one MCP call has waited `CALL_WAIT`
// answers that it is still running, with an id, and runs on; `await` with
// the id answers the same while the call runs, then the call's result once
// it ends, the call's card drawn under the agent's announcement of it all
// along; an `await` draws no card of its own, only hides the agent's for
// it; an id awaited to its end is no longer parked. Time is paused, so the
// waits pass at once. Kills: the call cut off at the wait (the result lost
// or the call cancelled), the await drawing a card (two cards for one
// call), a parked call never forgotten, the call drawn under its own key.
// Owner: stdio bridge (calls past agy's MCP call limit).
#[tokio::test(start_paused = true)]
async fn a_call_past_one_mcp_calls_wait_is_awaited_to_its_end() {
    let release = Arc::new(Notify::new());
    let (calls, mut drawn) = bridge_calls(&release);
    for (tool, id) in [
        ("slow", "agent-slow"),
        ("await", "agent-await-1"),
        ("await", "agent-await-2"),
        ("await", "agent-await-3"),
    ] {
        calls
            .announced
            .announce(tool, ToolCallId::new(id), /*input*/ None);
    }
    let (relay, _served) = connection(Arc::clone(&calls));
    let client = client(relay).await;

    let started = tokio::time::Instant::now();
    let first = client.call_tool(call("slow", json!({}))).await.unwrap();
    // Paused time moves exactly to the wait's end.
    let waited = started.elapsed().as_secs();
    let id = parked_id(&first);
    let again = client
        .call_tool(call("await", json!({"id": id})))
        .await
        .unwrap();
    release.notify_one();
    let ended = client
        .call_tool(call("await", json!({"id": id})))
        .await
        .unwrap();
    let gone = client
        .call_tool(call("await", json!({"id": id})))
        .await
        .unwrap();
    let mut cards = Vec::new();
    while let Ok(event) = drawn.try_recv() {
        match event {
            AgentEvent::Served { call, .. } => cards.push((call.to_string(), false)),
            AgentEvent::ServedHidden(call) => cards.push((call.to_string(), true)),
            _ => {}
        }
    }

    assert_eq!(
        (
            waited,
            text_of(&first).1,
            parked_id(&again),
            text_of(&ended),
            text_of(&gone).1,
            cards,
        ),
        (
            CALL_WAIT.as_secs(),
            false,
            id,
            ("agent-slow".to_owned(), false),
            true,
            vec![
                ("agent-await-1".to_owned(), true),
                ("agent-await-2".to_owned(), true),
                ("agent-await-3".to_owned(), true),
            ],
        )
    );
}

// Covers: the relay the declaration runs is rho by the path the process
// was started from while a program is there; else that path with the
// platform's executable suffix, as a Windows `argv[0]` typed without
// `.exe` (`.\rho daemon`) needs; else the file the process runs; with none
// a file, as once an upgrade unlinked the running file (`/…/rho
// (deleted)`) and nothing is at the started path, or with no path at all,
// an `Err` the run reports, so agy is never declared a server it cannot
// start. Pure over the paths and which are files. Kills: the existence
// check dropped (agy fails to start the server, and the turn never says
// why), the suffixed path not tried (a Windows daemon started as `.\rho`
// serves agy no tools), the running file not tried, the started path
// tried after the running file (an upgrade's new binary passed over for
// the old). That the path is `argv[0]`'s is `daemon::started_path`'s,
// which the daemon's own upgrade watch shares.
// Owner: stdio bridge (relay program).
#[test]
fn the_relay_is_rho_by_the_path_it_was_started_from() {
    let started = || Ok(PathBuf::from("/opt/rho"));
    let running = || Ok(PathBuf::from("/nix/store/rho"));
    // Its name, the paths, which of them are files, and the program.
    type Case = (
        &'static str,
        std::io::Result<PathBuf>,
        std::io::Result<PathBuf>,
        &'static [&'static str],
        Result<PathBuf, String>,
    );
    let cases: [Case; 5] = [
        (
            "the started path is a file",
            started(),
            running(),
            &["/opt/rho", "/opt/rho.exe", "/nix/store/rho"],
            Ok(PathBuf::from("/opt/rho")),
        ),
        (
            "started without its suffix",
            started(),
            running(),
            &["/opt/rho.exe", "/nix/store/rho"],
            Ok(PathBuf::from("/opt/rho.exe")),
        ),
        (
            "only the running file",
            started(),
            running(),
            &["/nix/store/rho"],
            Ok(PathBuf::from("/nix/store/rho")),
        ),
        (
            "none is a file",
            started(),
            running(),
            &[],
            Err("rho's executable is at none of /opt/rho, /opt/rho.exe, /nix/store/rho".to_owned()),
        ),
        (
            "no path at all",
            Err(std::io::Error::other("no argv[0]")),
            Err(std::io::Error::other("no current_exe")),
            &[],
            Err("could not find rho's own executable: no argv[0]".to_owned()),
        ),
    ];
    for (name, started, current, files, expected) in cases {
        let is_file = |path: &Path| files.iter().any(|file| path == Path::new(file));
        let chosen = relay_program(started, ".exe", current, is_file);

        assert_eq!(chosen, expected, "{name}");
    }
}
