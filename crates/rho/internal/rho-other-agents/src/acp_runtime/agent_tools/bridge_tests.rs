//! The stdio bridge's own envelope: who may connect, and calls that outlast
//! one MCP call. Each test speaks to `serve` over an in-memory stream, as
//! the relay would over the endpoint.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use agent_client_protocol::v1::schema::ToolCallId;
use futures_util::future::BoxFuture;
use pretty_assertions::assert_eq;
use rho_local_ipc::Listen;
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

use super::{listen, relay_program, serve, Announced, BridgeCalls, Parked, ToolCalls};
use crate::{
    accept::tests::out_of_files,
    acp_runtime::agent_tools::{
        parked::{AGENT_CALL_LIMIT, ANSWER_BY, CALL_WAIT},
        AgentRequest, AgentToolCall, AgentTools,
    },
    cli_runtime::agent_event::AgentEvent,
};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// One tool, `slow`, whose call ends once the test lets it, answering the
/// key its card is drawn under; it tells `requests` of each request of the
/// agent's and each answer readied, which it readies as `readies` says.
struct Slow {
    release: Arc<Notify>,
    requests: mpsc::UnboundedSender<Heard>,
    readies: Readies,
}

/// How [`Slow`] readies the answers to the agent's requests.
#[derive(Clone, Copy)]
enum Readies {
    AtOnce,
    /// Never, as a turn whose slot no run frees waits in line for good.
    Never,
}

/// What [`Slow`] hears of the agent's requests.
#[derive(Debug, PartialEq)]
enum Heard {
    /// A request is outstanding: the agent is blocked on it.
    Request,
    /// A request's answer is readied, to go back.
    Answer,
    /// A request's answer went back before it was readied.
    Overdue,
}

/// The notice `Slow` has the run show of an answer that went back
/// unreadied.
const OVERDUE_NOTICE: &str = "went back unreadied";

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

    fn request(&self) -> AgentRequest {
        let requests = self.requests.clone();
        let _ = requests.send(Heard::Request);
        let overdue = requests.clone();
        let readies = self.readies;
        AgentRequest::new(
            Box::pin(async move {
                match readies {
                    Readies::AtOnce => {}
                    Readies::Never => std::future::pending().await,
                }
                let _ = requests.send(Heard::Answer);
            }),
            Box::new(move || {
                let _ = overdue.send(Heard::Overdue);
                Some(OVERDUE_NOTICE.to_owned())
            }),
        )
    }
}

/// The calls of `Slow` the bridge serves, the events their cards draw, and
/// what `Slow` hears of the agent's requests.
type SlowBridge = (
    Arc<BridgeCalls>,
    mpsc::UnboundedReceiver<AgentEvent>,
    mpsc::UnboundedReceiver<Heard>,
);

/// The bridge's calls of `Slow`, which `release` lets end, readying its
/// answers as `readies` says.
fn bridge_calls(release: &Arc<Notify>, readies: Readies) -> SlowBridge {
    let (events, drawn) = mpsc::unbounded_channel();
    let (requests, heard) = mpsc::unbounded_channel();
    let calls = BridgeCalls {
        calls: ToolCalls {
            tools: Arc::new(Slow {
                release: Arc::clone(release),
                requests,
                readies,
            }),
            over: RunCancellation::new(),
            events,
        },
        announced: Announced::default(),
        parked: Parked::default(),
    };
    (Arc::new(calls), drawn, heard)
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
        let (calls, _drawn, _heard) = bridge_calls(&release, Readies::AtOnce);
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
    let (calls, _drawn, _heard) = bridge_calls(&release, Readies::AtOnce);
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

/// An endpoint that has no file left for its first connection, `relay`,
/// takes it once asked again, and then finds none waiting.
struct ShortOnce {
    short: bool,
    relay: Option<DuplexStream>,
}

impl Listen for ShortOnce {
    type Connection = DuplexStream;

    async fn accept(&mut self) -> std::io::Result<DuplexStream> {
        if std::mem::take(&mut self.short) {
            return Err(out_of_files());
        }
        match self.relay.take() {
            Some(relay) => Ok(relay),
            None => std::future::pending().await,
        }
    }
}

// Covers: a run whose daemon is out of open files as the agent's relay
// connects used to stop listening, so the agent had none of its tools for
// the rest of the run.
// Owner: stdio bridge (its accept loop).
#[tokio::test(start_paused = true)]
async fn a_relay_that_connects_while_files_are_out_is_served_later() {
    let (calls, _drawn, _heard) = bridge_calls(&Arc::new(Notify::new()), Readies::AtOnce);
    let (relay, bridge) = tokio::io::duplex(64 * 1024);
    let listener = ShortOnce {
        short: true,
        relay: Some(bridge),
    };
    let _listening = super::AbortOnDrop(tokio::spawn(listen(listener, TOKEN.into(), calls)));

    let listed = client(relay).await.list_all_tools().await.unwrap();

    assert_eq!(listed.len(), 2);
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
    let (calls, mut drawn, _heard) = bridge_calls(&release, Readies::AtOnce);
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

    // timing-ok: elapsed is tokio's paused clock (start_paused)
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

/// What `Slow` heard of the agent's requests so far.
fn heard(requests: &mut mpsc::UnboundedReceiver<Heard>) -> Vec<Heard> {
    std::iter::from_fn(|| requests.try_recv().ok()).collect()
}

// Covers: agy counts as blocked on rho's tools exactly while one of its MCP
// calls over the bridge is outstanding: a call still running past
// `CALL_WAIT` readies its answer before agy hears that it is still
// running, and runs on, parked, no longer blocking agy; an `await` of it is
// a request of its own, outstanding until it readies its answer, the
// call's result, before agy hears it. Time is paused, so the waits pass at
// once. The daemon's tools lend a budgeted turn's slot while a request is
// outstanding and take it back as it readies (`budget_tests`).
// Kills: the request held across the call's own future rather than the MCP
// call (no answer readied before "still running": a parked call keeps
// agy's turn lending its slot while agy makes model requests); `await`
// served outside `ToolCalls::serve_blocking` (no request while agy waits
// in it, so the turn neither lends nor takes its slot back before the
// result); the answer dropped rather than readied (`request.answer_by` in
// `serve_blocking` replaced by a drop: no `Answer`, so the daemon never
// takes its slot back before agy goes on).
// Owner: stdio bridge (calls past agy's MCP call limit), the agent's
// requests (`AgentTools::request`).
#[tokio::test(start_paused = true)]
async fn agy_is_blocked_only_while_its_mcp_call_is_outstanding() {
    let release = Arc::new(Notify::new());
    let (calls, _drawn, mut requests) = bridge_calls(&release, Readies::AtOnce);
    for (tool, id) in [("slow", "agent-slow"), ("await", "agent-await")] {
        calls
            .announced
            .announce(tool, ToolCallId::new(id), /*input*/ None);
    }
    let (relay, _served) = connection(Arc::clone(&calls));
    let client = client(relay).await;

    let first = client.call_tool(call("slow", json!({}))).await.unwrap();
    let before_still_running = heard(&mut requests);
    let id = parked_id(&first);
    let awaiting = client.call_tool(call("await", json!({"id": id})));
    tokio::pin!(awaiting);
    // The call runs on until let, so the `await` waits in it: its request
    // comes first, unless it is none.
    let awaited = tokio::select! {
        biased;
        heard = requests.recv() => heard,
        _ = &mut awaiting => None,
    };
    release.notify_one();
    let ended = awaiting.await.unwrap();
    let before_the_result = heard(&mut requests);

    assert_eq!(
        (
            before_still_running,
            awaited,
            text_of(&ended),
            before_the_result
        ),
        (
            vec![Heard::Request, Heard::Answer],
            Some(Heard::Request),
            ("agent-slow".to_owned(), false),
            vec![Heard::Answer],
        )
    );
}

// Covers: an answer the tools never ready still goes back to agy, by
// `ANSWER_BY` after its MCP call arrived, short of agy's cut-off: the tools
// hear it went back unreadied, and the run shows their notice of it. Time
// is paused, so the wait passes at once; the call's answer must come within
// agy's cut-off.
// Kills: no deadline race (`serve_blocking`'s deadline ignored, or `None`
// passed from the bridge: the answer waits on readying for good, past agy's
// cut-off, where agy loses it); the deadline measured from the call's end
// rather than its arrival (an answer past `ANSWER_BY`); the notice dropped
// (nothing shows the turn ran over its budget).
// Owner: stdio bridge (answers within agy's MCP call limit), the agent's
// requests (`AgentRequest::answer_by`).
#[tokio::test(start_paused = true)]
async fn an_answer_goes_back_unreadied_before_agys_cut_off() {
    let release = Arc::new(Notify::new());
    let (calls, mut drawn, mut requests) = bridge_calls(&release, Readies::Never);
    calls
        .announced
        .announce("slow", ToolCallId::new("agent-slow"), /*input*/ None);
    let (relay, _served) = connection(Arc::clone(&calls));
    let client = client(relay).await;

    // The call itself ends 10 s in; readying its answer never does.
    let started = tokio::time::Instant::now();
    let releasing = Arc::clone(&release);
    tokio::spawn(async move {
        // timing-ok: tokio's paused clock (start_paused); no real wait
        tokio::time::sleep(Duration::from_secs(10)).await;
        releasing.notify_one();
    });
    let answered =
        tokio::time::timeout(AGENT_CALL_LIMIT, client.call_tool(call("slow", json!({}))))
            .await
            .map(|answer| (text_of(&answer.unwrap()), started.elapsed().as_secs()));
    let notices: Vec<String> = std::iter::from_fn(|| drawn.try_recv().ok())
        .filter_map(|event| match event {
            AgentEvent::Notice(notice) => Some(notice),
            _ => None,
        })
        .collect();

    assert_eq!(
        (answered, heard(&mut requests), notices),
        (
            Ok((("agent-slow".to_owned(), false), ANSWER_BY.as_secs())),
            vec![Heard::Request, Heard::Overdue],
            vec![OVERDUE_NOTICE.to_owned()],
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
