//! A session's ended background work through a real daemon: a client that
//! connects only once the work ended, and the daemon unloaded the session,
//! lists how each piece ended, and still does after the daemon restarts;
//! past the cap the oldest is dropped, and the answer says so.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::SessionBackgroundEnded, BackgroundItem, BackgroundStatus, Client, IdleWake,
    SessionBackgroundEndedParams, SessionBackgroundEndedResponse, SessionId, SessionSetup,
};
use serde_json::{json, Value};

use super::sessions::{through_codemode, Sandbox, WORKFLOW, WORKFLOW_AGENT};

/// The fixture that makes the tool calls a prompt spells out as JSON.
const MODE: &str = "tool-call";

/// The daemon's flags: it unloads a session idle this long.
const DAEMON_ARGS: &[&str] = &["--unload-idle-after", "200ms"];

/// How many ended pieces the daemon keeps per session, as its answer says.
const LIMIT: usize = 1000;

/// One listed piece, without what changes from run to run: its ids and
/// times.
#[derive(Debug, PartialEq, Eq)]
struct Ended {
    kind: &'static str,
    /// `None` for a subagent, whose title is the fixture's.
    title: Option<String>,
    status: BackgroundStatus,
    exit_code: Option<i32>,
    /// It has a start no later than its end.
    timed: bool,
    /// A subagent names the session a client observes it by.
    opens: bool,
}

/// Each piece `listed` names, ordered by kind: which of them the daemon saw
/// end first depends on timing.
fn ended(listed: &SessionBackgroundEndedResponse) -> Vec<Ended> {
    let mut ended: Vec<_> = listed
        .work
        .iter()
        .map(|ended| {
            let work = &ended.work;
            let (kind, title, opens) = match &work.item {
                BackgroundItem::Process { .. } => ("process", Some(work.title.clone()), false),
                BackgroundItem::Workflow { .. } => ("workflow", Some(work.title.clone()), false),
                BackgroundItem::Subagent { session, .. } => ("subagent", None, session.is_some()),
                _ => ("other", Some(work.title.clone()), false),
            };
            Ended {
                kind,
                title,
                status: work.status,
                exit_code: work.exit_code,
                timed: ended.ended_at.is_some_and(|end| ended.started_at <= end),
                opens,
            }
        })
        .collect();
    ended.sort_by_key(|ended| ended.kind);
    ended
}

async fn list(client: &Client, session: &SessionId) -> SessionBackgroundEndedResponse {
    client
        .request::<SessionBackgroundEnded>(&SessionBackgroundEndedParams::new(session.clone()))
        .await
        .unwrap()
}

/// A `process` call that starts `command` in the background.
fn process(id: &str, command: &str) -> Value {
    json!({
        "id": id,
        "name": "process",
        "arguments": {"action": "start", "command": command},
    })
}

/// Restarts the sandbox's daemon, and connects to the new one.
async fn restart(sandbox: &Sandbox) -> Client {
    stop(sandbox);
    sandbox.start_daemon_with(MODE, DAEMON_ARGS).await
}

fn stop(sandbox: &Sandbox) {
    let stop = sandbox.rho(MODE).args(["daemon", "stop"]).status().unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
}

// Covers: a process, a workflow run and a subagent a session started, that
// ended while no client followed it, are listed with how each ended to a
// client that connects only once the daemon unloaded the session, and still
// after the daemon restarts; past the cap the daemon drops the oldest ended
// piece, and its answer counts it. A daemon before this lists a piece only
// until the session's model has its result, and only while the session is
// loaded.
// Owner: daemon ended background work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ended_background_work_is_listed_to_a_client_that_came_later() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let workflows = sandbox.workspace.join("wf");
    std::fs::create_dir_all(workflows.join("agents")).unwrap();
    std::fs::write(workflows.join("main.star"), WORKFLOW).unwrap();
    std::fs::write(workflows.join("agents/fixture.md"), WORKFLOW_AGENT).unwrap();
    let client = sandbox.start_daemon_with(MODE, DAEMON_ARGS).await;
    // The daemon delivers each result in a turn of its own, after which the
    // session sits idle and is unloaded.
    let setup = SessionSetup {
        idle_wake: IdleWake::Turn,
        ..SessionSetup::default()
    };
    let session = sandbox.new_session_with_setup(&client, setup).await;
    let child = json!({"id": "hi", "name": "bash", "arguments": {"command": "echo hi"}});
    let calls = json!([
        process("exits", "exit 3"),
        {
            "id": "child",
            "name": "agent",
            "arguments": {"agent_id": "worker", "prompt": child.to_string()},
        },
        through_codemode(
            "flow",
            "workflow",
            json!({"action": "start", "file": "wf/main.star"})
        ),
    ]);
    sandbox.prompt_tool_call(&client, &session, &calls).await;
    sandbox.wait_unloaded(&session, /*times*/ 1).await;
    drop(client);

    let late = sandbox.connect().await;
    let listed = list(&late, &session).await;
    let done = |kind, title: Option<&str>, exit_code, opens| Ended {
        kind,
        title: title.map(str::to_owned),
        status: BackgroundStatus::Completed,
        exit_code,
        timed: true,
        opens,
    };
    assert_eq!(
        (ended(&listed), listed.dropped, listed.limit),
        (
            vec![
                done("process", Some("exit 3"), Some(3), false),
                done("subagent", None, None, true),
                done("workflow", Some("daemon-run"), None, false),
            ],
            0,
            u32::try_from(LIMIT).unwrap(),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    drop(late);

    let restarted = restart(&sandbox).await;
    assert_eq!(list(&restarted, &session).await, listed, "after a restart");
    drop(restarted);

    // Filled to the cap with older processes, so the next end drops the
    // oldest of them.
    stop(&sandbox);
    let file = sandbox
        .isolated
        .rho_home()
        .join(format!("daemon/background/{session}.json"));
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let ended_work = saved["record"]["ended"].as_array_mut().unwrap();
    let template = ended_work[0].clone();
    let seeded = (0..LIMIT - ended_work.len()).map(|n| {
        let mut older = template.clone();
        older["work"]["item"] = json!({"kind": "process", "id": format!("older-{n}")});
        older
    });
    let seeded: Vec<_> = seeded.collect();
    ended_work.splice(0..0, seeded);
    std::fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
    let client = sandbox.start_daemon_with(MODE, DAEMON_ARGS).await;
    sandbox
        .prompt_tool_call(&client, &session, &process("next", "exit 0"))
        .await;
    let full = sandbox
        .poll_until("the next process's end", async || {
            let listed = list(&client, &session).await;
            (listed.dropped > 0).then_some(listed)
        })
        .await;

    let oldest = &full.work[0].work.item;
    let newest = full.work.last().map(|ended| ended.work.title.as_str());
    assert_eq!(
        (full.work.len(), full.dropped, oldest, newest),
        (
            LIMIT,
            1,
            &BackgroundItem::Process {
                id: "older-1".to_owned()
            },
            Some("exit 0"),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
