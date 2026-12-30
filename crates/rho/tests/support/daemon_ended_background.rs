//! A session's ended background work through a real daemon: a client that
//! connects only once the work ended, and the daemon unloaded the session,
//! lists how each piece ended, and still does after the daemon restarts;
//! past the cap the oldest is dropped, and the answer says so. On platforms where a
//! restart ends processes, the next daemon reports the loss.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::SessionBackgroundEnded, BackgroundItem, BackgroundStatus, Client, IdleWake, JobState,
    SessionBackgroundEndedParams, SessionBackgroundEndedResponse, SessionId, SessionSetup,
};
use serde_json::{json, Value};

use super::sessions::{
    settled_job, through_codemode, Sandbox, UNLOAD_SOON, WORKFLOW, WORKFLOW_AGENT,
};

/// The fixture that makes the tool calls a prompt spells out as JSON.
pub(super) const MODE: &str = "tool-call";

/// The daemon's flags: it unloads a session idle this long.
const DAEMON_ARGS: &[&str] = &UNLOAD_SOON;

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

pub(super) async fn list(client: &Client, session: &SessionId) -> SessionBackgroundEndedResponse {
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
pub(super) async fn restart(sandbox: &Sandbox) -> Client {
    let status = sandbox
        .rho(MODE)
        .args(["daemon", "restart"])
        .status()
        .unwrap();
    assert!(status.success(), "log:\n{}", sandbox.isolated.daemon_log());
    sandbox.connect().await
}

pub(super) fn stop(sandbox: &Sandbox) {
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
                done(
                    "process",
                    Some(if cfg!(target_os = "linux") {
                        "background process"
                    } else {
                        "exit 3"
                    }),
                    Some(3),
                    false
                ),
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
            Some(if cfg!(target_os = "linux") {
                "background process"
            } else {
                "exit 0"
            }),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a daemon that restarts ends the task and the service of sessions no
// client opens again. The next daemon gives the session with the task a
// turn of its own that names it, once: a third daemon gives it none. The
// session with only a service is not woken. Before this the agent waited
// for its task for good.
// Owner: daemon wake for lost background tasks.
#[cfg(not(target_os = "linux"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_a_restart_ended_wakes_its_session_once() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon_with(MODE, DAEMON_ARGS).await;
    let setup = || SessionSetup {
        idle_wake: IdleWake::Turn,
        ..SessionSetup::default()
    };
    let mut sessions = Vec::new();
    for kind in ["service", "task"] {
        let session = sandbox.new_session_with_setup(&client, setup()).await;
        let start = json!({
            "id": "start",
            "name": "process",
            "arguments": {"action": "start", "command": "exec sleep 600", "kind": kind},
        });
        sandbox.prompt_tool_call(&client, &session, &start).await;
        settled_job(&sandbox, &client, &session).await;
        sessions.push(session);
    }
    let [service, task] = <[_; 2]>::try_from(sessions).unwrap();
    // The cards a session's file holds of notices its agent got that the
    // daemon ended its process. Not the notice's text: the two may be saved
    // in one record or in two.
    let notices = |session: &SessionId| {
        let records = sandbox.session_records(session);
        let notices = records.iter().filter(|record| {
            // The card is saved as JSON in a string, its quotes escaped.
            let record = record.to_string().replace('\\', "");
            record.contains("exec sleep 600") && record.contains(r#""outcome":"interrupted""#)
        });
        notices.count()
    };
    drop(client);

    let client = restart(&sandbox).await;
    sandbox
        .poll_until("the agent to hear of its lost task", async || {
            (notices(&task) > 0).then_some(())
        })
        .await;
    let woken = settled_job(&sandbox, &client, &task).await.state;
    // Unloaded, so what it lost was all it waited for.
    sandbox.wait_unloaded(&task, /*times*/ 1).await;
    let first = (notices(&task), notices(&service));
    drop(client);

    // A prompt to the other session shows it hears of its service with its
    // next turn.
    let client = restart(&sandbox).await;
    sandbox.prompt(&client, &service).await.unwrap();
    settled_job(&sandbox, &client, &service).await;
    let then = (notices(&task), notices(&service));

    assert_eq!(
        (woken, first, then),
        (JobState::Completed, (1, 0), (1, 1)),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session only another session prompts hears of the task a crash
// took from it with that prompt. Before this it waited for a person's prompt,
// which a lead's worker may never get.
// Owner: daemon ended background work.
#[cfg(not(target_os = "linux"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_sessions_prompt_tells_of_a_task_a_crash_took() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho(MODE), &[]).await;
    let setup = || SessionSetup {
        idle_wake: IdleWake::Turn,
        ..SessionSetup::default()
    };
    let worker = sandbox.new_session_with_setup(&client, setup()).await;
    // It outlives the killed daemon, and ends with the sandbox's workspace.
    std::fs::write(sandbox.workspace.join("alive"), "").unwrap();
    let command = "while [ -e alive ]; do sleep 0.05; done";
    sandbox
        .prompt_tool_call(&client, &worker, &process("start", command))
        .await;
    settled_job(&sandbox, &client, &worker).await;
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();

    let client = sandbox.start_daemon(MODE).await;
    let lead = sandbox.new_session_with_setup(&client, setup()).await;
    let prompt = json!({
        "id": "prompt",
        "name": "sessions",
        "arguments": {"action": "prompt", "session": worker, "prompt": "hello"},
    });
    sandbox.prompt_tool_call(&client, &lead, &prompt).await;

    sandbox
        .poll_until("the worker to hear of its lost task", async || {
            let records = sandbox.session_records(&worker);
            let told = records.iter().any(|record| {
                // The card is saved as JSON in a string, its quotes escaped.
                let record = record.to_string().replace('\\', "");
                record.contains(command) && record.contains(r#""outcome":"interrupted""#)
            });
            told.then_some(())
        })
        .await;
}

// Covers: a restart that cuts off a turn, inside a script whose poll already
// had a process's exit, loses that answer with the script, so the next
// daemon wakes the session to tell it, though nothing ran any more. A turn
// the stop cut off is not one a person cancelled, which stays asleep.
// Owner: daemon wake for lost background tasks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_exit_a_cut_off_script_had_is_told_again() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon_with(MODE, DAEMON_ARGS).await;
    let setup = SessionSetup {
        idle_wake: IdleWake::Turn,
        ..SessionSetup::default()
    };
    let session = sandbox.new_session_with_setup(&client, setup).await;
    let script = r#"
started = call_tool("process", {"action": "start", "command": "exit 3"})
process = started["data"]["process_id"]
call_tool("process", {"action": "poll", "process_id": process, "wait_seconds": 30})
call_tool("bash", {"command": "touch polled && exec sleep 600"})
"#;
    let call = json!({"id": "script", "name": "codemode", "arguments": {"script": script}});
    sandbox.prompt_tool_call(&client, &session, &call).await;
    let polled = sandbox.workspace.join("polled");
    sandbox
        .poll_until("the script to have the exit", async || {
            polled.exists().then_some(())
        })
        .await;
    drop(client);

    let _client = restart(&sandbox).await;

    sandbox
        .poll_until("the agent to hear of the exit", async || {
            let records = sandbox.session_records(&session);
            let told = records.iter().any(|record| {
                let record = record.to_string();
                record.contains("[process notification]") && record.contains("exit 3")
            });
            told.then_some(())
        })
        .await;
}

// Covers: a service that ended with nobody told, as its result starts no turn,
// outlives the idle session's unload: the session's next turn has it, and a
// later one not again. Before this the agent never heard of it.
// Owner: daemon idle unload.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_nobody_heard_outlives_an_idle_unload() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon_with(MODE, DAEMON_ARGS).await;
    let session = sandbox.new_session(&client).await;
    let service = json!({
        "id": "start",
        "name": "process",
        "arguments": {"action": "start", "command": "until [ -e go ]; do sleep 0.05; done; exit 3", "kind": "service"},
    });
    sandbox.prompt_tool_call(&client, &session, &service).await;
    settled_job(&sandbox, &client, &session).await;
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    // The records of its exit the session's file holds. The call that started
    // it answered before it ended.
    let notices = || {
        let records = sandbox.session_records(&session);
        let told = |record: &&Value| {
            let text = record.to_string();
            if cfg!(target_os = "linux") {
                text.contains("Failed (exit 3)")
            } else {
                text.contains("exited with code 3")
            }
        };
        records.iter().filter(told).count()
    };
    let mut heard = Vec::new();
    for unloads in 1..=2 {
        sandbox.wait_unloaded(&session, unloads).await;
        heard.push(notices());
        sandbox.prompt(&client, &session).await.unwrap();
        settled_job(&sandbox, &client, &session).await;
        heard.push(notices());
    }
    let [unheard, first, unloaded_again, second] = heard[..] else {
        panic!("{heard:?}");
    };
    // How many records one notice takes is the store's affair.
    assert_eq!(
        (unheard, first > 0, unloaded_again, second),
        (0, true, first, first),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a daemon that restarts ends a session's running subagent. The next
// daemon gives its parent one turn that names it and its session, and a third
// daemon none; it is listed lost, not cancelled, which nobody asked for.
// Before this the parent waited for it for good.
// Owner: daemon wake for lost background work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagent_a_restart_ended_wakes_its_parent_once() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon_with(MODE, DAEMON_ARGS).await;
    let setup = SessionSetup {
        idle_wake: IdleWake::Turn,
        ..SessionSetup::default()
    };
    let parent = sandbox.new_session_with_setup(&client, setup).await;
    let work = json!({
        "id": "work",
        "name": "bash",
        "arguments": {"command": "touch working && exec sleep 600"},
    });
    let call = json!({
        "id": "child",
        "name": "agent",
        "arguments": {"agent_id": "worker", "prompt": work.to_string()},
    });
    sandbox.prompt_tool_call(&client, &parent, &call).await;
    settled_job(&sandbox, &client, &parent).await;
    let working = sandbox.workspace.join("working");
    sandbox
        .poll_until("the subagent to work", async || {
            working.exists().then_some(())
        })
        .await;
    // The cards the parent's file holds of notices that the daemon ended its
    // subagent.
    let notices = || {
        let records = sandbox.session_records(&parent);
        let notices = records.iter().filter(|record| {
            // The card is saved as JSON in a string, its quotes escaped.
            let record = record.to_string().replace('\\', "");
            record.contains(r#""outcome":"interrupted""#)
        });
        notices.count()
    };
    drop(client);

    let client = restart(&sandbox).await;
    sandbox
        .poll_until("the parent to hear of its lost subagent", async || {
            (notices() > 0).then_some(())
        })
        .await;
    let woken = settled_job(&sandbox, &client, &parent).await.state;
    let listed = list(&client, &parent).await.work;
    drop(client);
    let client = restart(&sandbox).await;
    sandbox.prompt(&client, &parent).await.unwrap();
    settled_job(&sandbox, &client, &parent).await;

    let listed: Vec<_> = listed.iter().map(|ended| ended.work.status).collect();
    assert_eq!(
        (woken, listed, notices()),
        (JobState::Completed, vec![BackgroundStatus::Lost], 1),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
