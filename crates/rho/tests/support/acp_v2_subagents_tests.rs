use std::process::Command;

use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::{stop_daemon, AcpServer, Workspace};

/// `rho acp` on the fixture's tool-call mode in bypass mode, initialized for
/// ACP v2, with one session open.
fn v2_session(workspace: &Workspace) -> (AcpServer, String) {
    v2_session_with(workspace, json!({}))
}

/// [`v2_session`] for a host advertising `capabilities`.
fn v2_session_with(workspace: &Workspace, capabilities: Value) -> (AcpServer, String) {
    let command = AcpServer::command(&workspace.home, "tool-call", &workspace.project);
    v2_session_from(workspace, capabilities, command)
}

/// [`v2_session_with`], `rho acp` running as `command`.
fn v2_session_from(
    workspace: &Workspace,
    capabilities: Value,
    mut command: Command,
) -> (AcpServer, String) {
    let config = workspace.home.config_path.clone();
    let settings = std::fs::read_to_string(&config)
        .unwrap()
        .replace("permission_mode = \"plan\"", "permission_mode = \"bypass\"");
    std::fs::write(config, settings).unwrap();
    let mut server = AcpServer::from_command(&mut command);
    let initialize = json!({
        "protocolVersion": 2,
        "info": {"name": "subagent-tests", "version": "0"},
        "capabilities": capabilities,
    });
    server.request("initialize", initialize).0.unwrap();
    let created = server
        .request(
            "session/new",
            json!({"cwd": workspace.project, "mcpServers": []}),
        )
        .0
        .unwrap();
    let session_id = created["sessionId"].as_str().unwrap().to_owned();
    (server, session_id)
}

/// Prompts `session_id` with an `agent` call, `id`, whose child runs
/// `command` with bash, and returns everything the agent sent until the
/// child is announced and `done` holds, with the child's id.
fn delegate(
    server: &mut AcpServer,
    session_id: &str,
    id: &str,
    command: &str,
    done: impl Fn(&[Value], &str) -> bool,
) -> (Vec<Value>, String) {
    let task = json!({"id": "w", "name": "bash", "arguments": {"command": command}});
    delegate_task(server, session_id, id, &task, done)
}

/// [`delegate`] with the child's own prompt, the fixture tool call `task`.
fn delegate_task(
    server: &mut AcpServer,
    session_id: &str,
    id: &str,
    task: &Value,
    done: impl Fn(&[Value], &str) -> bool,
) -> (Vec<Value>, String) {
    let call = json!({
        "id": id,
        "name": "agent",
        "arguments": {"agent_id": "worker", "prompt": task.to_string()},
    });
    start_child(server, session_id, id, &call, done)
}

/// Prompts `session_id` with the fixture tool call `call`, `id`, which
/// starts a child, and returns everything the agent sent until the child
/// is announced and `done` holds, with the child's id.
fn start_child(
    server: &mut AcpServer,
    session_id: &str,
    id: &str,
    call: &Value,
    done: impl Fn(&[Value], &str) -> bool,
) -> (Vec<Value>, String) {
    let prompt = json!({
        "sessionId": session_id,
        "prompt": [{"type": "text", "text": call.to_string()}],
    });
    server.send(&json!({"jsonrpc": "2.0", "id": id, "method": "session/prompt", "params": prompt}));
    let mut log = Vec::new();
    loop {
        log.push(server.recv("child traffic"));
        if let Some(child) = announced(&log, session_id) {
            if done(&log, &child) {
                return (log, child);
            }
        }
    }
}

fn update(message: &Value) -> &Value {
    &message["params"]["update"]
}

fn on(message: &Value) -> Option<&str> {
    (message["method"] == "session/update")
        .then(|| message["params"]["sessionId"].as_str())
        .flatten()
}

/// The first child `parent` announced in `log`.
fn announced(log: &[Value], parent: &str) -> Option<String> {
    log.iter().find_map(|message| {
        let update = update(message);
        (on(message) == Some(parent) && update["sessionUpdate"] == "subagent_update")
            .then(|| update["sessionId"].as_str().unwrap().to_owned())
    })
}

/// The distinct consecutive states `session` reported in `log`, as
/// `state` or `state stopReason`.
fn states(log: &[Value], session: &str) -> Vec<String> {
    collapse(log.iter().filter_map(|message| {
        let update = update(message);
        (on(message) == Some(session) && update["sessionUpdate"] == "state_update")
            .then(|| state(update))
    }))
}

/// The distinct consecutive states of `child` that `parent` mirrored.
fn mirrors(log: &[Value], parent: &str, child: &str) -> Vec<String> {
    collapse(log.iter().filter_map(|message| {
        let update = update(message);
        (on(message) == Some(parent) && update["sessionId"] == child)
            .then(|| update.get("state").map(state))
            .flatten()
    }))
}

fn state(state: &Value) -> String {
    match state["stopReason"].as_str() {
        Some(stop) => format!("{} {stop}", state["state"].as_str().unwrap()),
        None => state["state"].as_str().unwrap().to_owned(),
    }
}

fn collapse(states: impl Iterator<Item = String>) -> Vec<String> {
    let mut distinct: Vec<String> = Vec::new();
    for state in states {
        if distinct.last() != Some(&state) {
            distinct.push(state);
        }
    }
    distinct
}

/// The titles `parent` gave `child` in `log`.
fn titles(log: &[Value], parent: &str, child: &str) -> Vec<String> {
    log.iter()
        .filter(|message| on(message) == Some(parent))
        .map(update)
        .filter(|update| {
            update["sessionUpdate"] == "subagent_update" && update["sessionId"] == child
        })
        .filter_map(|update| update["title"].as_str().map(str::to_owned))
        .collect()
}

/// Whether both happened, `first` before `then`.
fn before(first: Option<usize>, then: Option<usize>) -> bool {
    matches!((first, then), (Some(first), Some(then)) if first < then)
}

/// Whether `child` reported `idle` on its own and its parent mirrored it,
/// as both go out one after the other.
fn idle(log: &[Value], parent: &str, child: &str) -> bool {
    let ended = |states: Vec<String>| states.iter().any(|state| state.starts_with("idle"));
    ended(states(log, child)) && ended(mirrors(log, parent, child))
}

// Covers: a subagent is an ACP v2 child session: announced on its parent
// before anything carries its id, placed in the session's directory, told
// its task as a message from the parent rather than a user message, its own
// state running then idle with how it stopped, each mirrored on the parent;
// the `agent` call that started it links it.
// Owner: ACP v2 child sessions, over the real stdio server and daemon
#[test]
fn v2_subagent_is_a_child_session() {
    let workspace = Workspace::new();
    let (mut server, parent) = v2_session(&workspace);
    // The child waits until the test saw it running.
    let go = workspace.project.join("go");
    let command = format!("while [ ! -e '{}' ]; do sleep 0.05; done", go.display());
    let (mut log, child) = delegate(&mut server, &parent, "delegate", &command, |log, child| {
        states(log, child) == ["running"]
    });
    std::fs::write(&go, "").unwrap();
    while !idle(&log, &parent, &child) {
        log.push(server.recv("the child's end"));
    }
    let first = |check: &dyn Fn(&Value) -> bool| log.iter().position(check);
    let announced_at = first(&|message| update(message)["sessionId"] == child.as_str());
    let traffic_at = first(&|message| on(message) == Some(&child));
    let placed = log
        .iter()
        .map(update)
        .find(|update| update.get("cwd").is_some())
        .cloned();
    let task = log
        .iter()
        .find(|message| {
            on(message) == Some(&child) && update(message)["sessionUpdate"] == "session_message"
        })
        .map(|message| {
            let task = update(message);
            (
                task["senderSessionId"].clone(),
                task["recipientSessionId"].clone(),
            )
        });
    let user_messages = log
        .iter()
        .filter(|message| on(message) == Some(&child))
        .filter(|message| update(message)["sessionUpdate"] == "user_message_chunk")
        .count();
    let links: Vec<Value> = log
        .iter()
        .filter(|message| on(message) == Some(&parent))
        .filter_map(|message| update(message)["content"].as_array())
        .flatten()
        .filter(|content| content["type"] == "session")
        .cloned()
        .collect();

    assert_eq!(
        (
            before(announced_at, traffic_at),
            placed.map(|placed| (
                placed["cwd"].clone(),
                placed["additionalDirectories"].clone()
            )),
            task,
            user_messages,
            states(&log, &child),
            mirrors(&log, &parent, &child),
            links,
        ),
        (
            true,
            Some((json!(workspace.project), json!([]))),
            Some((json!(parent), json!(child))),
            0,
            vec!["running".to_owned(), "idle end_turn".to_owned()],
            vec!["running".to_owned(), "idle end_turn".to_owned()],
            vec![json!({"type": "session", "sessionId": child})],
        ),
        "subagent traffic: {log:#?}"
    );
}

// Covers: a host may only cancel a child session: a prompt, resume, close,
// delete or config change naming one is invalid params, and `session/list`
// leaves children out; `session/cancel` on a running child cancels the
// child alone, which then reports `idle` with `stopReason: cancelled`.
// Owner: ACP v2 child sessions, over the real stdio server and daemon
#[test]
fn v2_child_session_may_only_be_cancelled() {
    let workspace = Workspace::new();
    let (mut server, parent) = v2_session(&workspace);
    let (mut log, child) = delegate(
        &mut server,
        &parent,
        "delegate",
        "sleep 120",
        |log, child| states(log, child) == ["running"],
    );
    let refused: Vec<Value> = [
        (
            "session/prompt",
            json!({"prompt": [{"type": "text", "text": "hi"}]}),
        ),
        ("session/resume", json!({"cwd": workspace.project})),
        ("session/close", json!({})),
        ("session/delete", json!({})),
        (
            "session/set_config_option",
            json!({"configId": "mode", "value": "plan"}),
        ),
    ]
    .into_iter()
    .map(|(method, mut params)| {
        params["sessionId"] = json!(child);
        let (reply, updates) = server.request_notifications(method, params);
        log.extend(
            updates
                .into_iter()
                .map(|params| json!({"method": "session/update", "params": params})),
        );
        reply.map_err(|error| error["code"].clone())
    })
    .map(|reply| reply.err().unwrap_or(Value::Null))
    .collect();
    let (listed, updates) = server.request_notifications("session/list", json!({}));
    log.extend(
        updates
            .into_iter()
            .map(|params| json!({"method": "session/update", "params": params})),
    );
    let listed: Vec<Value> = listed.unwrap()["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|session| session["sessionId"].clone())
        .collect();
    let cancelled_at = log.len();
    server.send(
        &json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": child}}),
    );
    while !idle(&log, &parent, &child) {
        log.push(server.recv("the child's cancel"));
    }

    assert_eq!(
        (
            refused,
            listed,
            states(&log, &child),
            mirrors(&log, &parent, &child).last().cloned(),
            states(&log[cancelled_at..], &parent).contains(&"idle cancelled".to_owned()),
        ),
        (
            vec![json!(-32602); 5],
            vec![json!(parent)],
            vec!["running".to_owned(), "idle cancelled".to_owned()],
            Some("idle cancelled".to_owned()),
            false,
        ),
        "subagent traffic: {log:#?}"
    );
}

// Covers: a resume with replay announces each child again after the
// parent's `replay_complete`, replays a running child's history under its
// own id with its own `replay_complete`, then its current state, all
// before the answer; the `agent` call's replayed link to the child follows
// an announcement.
// Owner: ACP v2 child sessions, over the real stdio server and daemon
#[test]
fn v2_resume_replays_a_running_childs_history() {
    let workspace = Workspace::new();
    let (mut server, parent) = v2_session(&workspace);
    // Its tool call is in, so none of its live traffic is still on the way.
    let (_, child) = delegate(
        &mut server,
        &parent,
        "delegate",
        "sleep 120",
        |log, child| {
            log.iter().any(|message| {
                on(message) == Some(child) && update(message)["sessionUpdate"] == "tool_call_update"
            })
        },
    );

    let resume = json!({
        "sessionId": parent, "cwd": workspace.project, "replayFrom": {"type": "start"},
    });
    let (resumed, before_answer) = server.request_notifications("session/resume", resume);
    let of = |session: &str| -> Vec<(usize, String)> {
        before_answer
            .iter()
            .enumerate()
            .filter(|(_, notification)| notification["sessionId"] == session)
            .map(|(at, notification)| {
                (
                    at,
                    notification["update"]["sessionUpdate"]
                        .as_str()
                        .unwrap()
                        .to_owned(),
                )
            })
            .collect()
    };
    let marker = |session: &str| {
        of(session)
            .iter()
            .find(|(_, kind)| kind == "replay_complete")
            .map(|(at, _)| *at)
    };
    let current_announcement = before_answer.iter().position(|notification| {
        notification["update"]["sessionId"] == child.as_str()
            && notification["update"]["capabilities"] == json!({"cancel": {}})
    });
    let link = before_answer.iter().position(|notification| {
        notification["update"]["content"]
            .as_array()
            .is_some_and(|content| {
                content.contains(&json!({"type": "session", "sessionId": child}))
            })
    });
    let first_announcement = before_answer.iter().position(|notification| {
        notification["sessionId"] == parent.as_str()
            && notification["update"]["sessionUpdate"] == "subagent_update"
            && notification["update"]["sessionId"] == child.as_str()
    });
    let child_updates: Vec<String> = of(&child).into_iter().map(|(_, kind)| kind).collect();

    assert_eq!(
        (
            resumed.is_ok(),
            before(first_announcement, link),
            before(marker(&parent), current_announcement),
            child_updates,
        ),
        (
            true,
            true,
            true,
            [
                "session_message",
                "tool_call_update",
                "replay_complete",
                "config_option_update",
                "state_update"
            ]
            .map(str::to_owned)
            .to_vec(),
        ),
        "resume traffic: {before_answer:#?}"
    );
}

// Covers: a child whose run ends before its stream can be followed, or
// whose saved replay does not say how it ended, still ends `idle` with how
// its run ended, as the parent's background list says, never `unknown`.
// Owner: ACP v2 child sessions, over the real stdio server and daemon
#[test]
fn v2_child_that_ends_unfollowed_ends_as_its_run_did() {
    let workspace = Workspace::new();
    let (mut server, parent) = v2_session(&workspace);
    let (log, child) = delegate(&mut server, &parent, "delegate", "true", |log, child| {
        idle(log, &parent, child)
    });

    assert_eq!(
        (
            states(&log, &child).last().cloned(),
            mirrors(&log, &parent, &child).last().cloned(),
        ),
        (
            Some("idle end_turn".to_owned()),
            Some("idle end_turn".to_owned())
        ),
        "subagent traffic: {log:#?}"
    );
}

// Covers: a question a child asks is the child's request: its
// `elicitation/create` carries the child's `sessionId`, after the child's
// announcement, and the host's answer reaches the child, which finishes.
// Owner: ACP v2 child sessions, over the real stdio server and daemon
#[test]
fn v2_child_question_is_asked_as_the_child() {
    let workspace = Workspace::new();
    let (mut server, parent) = v2_session_with(&workspace, json!({"elicitation": {"form": {}}}));
    let ask = json!({
        "id": "ask",
        "name": "questionnaire",
        "arguments": {"questions": [{
            "id": "color", "question": "Which color?", "choices": ["Red", "Blue"],
        }]},
    });
    let (mut log, child) = delegate_task(&mut server, &parent, "delegate", &ask, |log, _| {
        log.last()
            .is_some_and(|message| message["method"] == "elicitation/create")
    });
    let asked = log.last().unwrap().clone();
    let announced_at = log
        .iter()
        .position(|message| update(message)["sessionId"] == child.as_str());
    let answer = json!({"action": "accept", "content": {"color": "Blue"}});
    server.send(&json!({"jsonrpc": "2.0", "id": asked["id"], "result": answer}));
    while !idle(&log, &parent, &child) {
        log.push(server.recv("the child's end"));
    }

    assert_eq!(
        (
            asked["params"]["sessionId"].clone(),
            before(announced_at, Some(log.len() - 1)),
            states(&log, &child).last().cloned(),
        ),
        (json!(child), true, Some("idle end_turn".to_owned())),
        "subagent traffic: {log:#?}"
    );
}

// Covers: a session the parent starts with the `sessions` tool is an ACP v2
// child session as a subagent is: announced on its parent before anything
// carries its id, linked from the call that started it, told its task as a
// message from the parent, its state running then idle, each mirrored on
// the parent, and its title the parent's title for it; `session/list`
// leaves it out. Not background work, so a resume without replay announces
// it again, titled, from the daemon's job list, idle as its last turn
// ended.
// Owner: ACP v2 child sessions, over the real stdio server and daemon
#[test]
fn v2_started_session_is_a_child_session() {
    let workspace = Workspace::new();
    let mut command = AcpServer::command(&workspace.home, "tool-call", &workspace.project);
    // The title agent's provider skips the automation fixture; the TUI
    // fixture answers its request instead.
    command.env("RHO_TUI_TEST_MODE", "matrix");
    let (mut server, parent) = v2_session_from(&workspace, json!({}), command);
    // The child waits until the test saw it running.
    let go = workspace.project.join("go");
    let task = json!({
        "id": "w",
        "name": "bash",
        "arguments": {"command": format!("while [ ! -e '{}' ]; do sleep 0.05; done", go.display())},
    });
    let call = json!({
        "id": "start",
        "name": "sessions",
        "arguments": {"action": "new", "workspace": workspace.project, "prompt": task.to_string()},
    });
    let (mut log, child) = start_child(&mut server, &parent, "start", &call, |log, child| {
        states(log, child) == ["running"]
    });
    std::fs::write(&go, "").unwrap();
    // The title is generated beside the turn, and lands during it or after.
    while !idle(&log, &parent, &child) || titles(&log, &parent, &child).is_empty() {
        log.push(server.recv("the started session's end and title"));
    }
    let first = |check: &dyn Fn(&Value) -> bool| log.iter().position(check);
    let announced_at = first(&|message| update(message)["sessionId"] == child.as_str());
    let traffic_at = first(&|message| on(message) == Some(&child));
    let task_from = log
        .iter()
        .find(|message| {
            on(message) == Some(&child) && update(message)["sessionUpdate"] == "session_message"
        })
        .map(|message| update(message)["senderSessionId"].clone());
    let links: Vec<Value> = log
        .iter()
        .filter(|message| on(message) == Some(&parent))
        .filter_map(|message| update(message)["content"].as_array())
        .flatten()
        .filter(|content| content["type"] == "session")
        .cloned()
        .collect();

    let (listed, updates) = server.request_notifications("session/list", json!({}));
    log.extend(
        updates
            .into_iter()
            .map(|params| json!({"method": "session/update", "params": params})),
    );
    let listed: Vec<Value> = listed.unwrap()["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|session| session["sessionId"].clone())
        .collect();

    let (resumed, before_answer) = server.request_notifications(
        "session/resume",
        json!({"sessionId": parent, "cwd": workspace.project}),
    );
    let mut after: Vec<Value> = before_answer
        .into_iter()
        .map(|params| json!({"method": "session/update", "params": params}))
        .collect();
    let announced_again = titles(&after, &parent, &child);
    while !idle(&after, &parent, &child) {
        after.push(server.recv("the started session's state after a resume"));
    }

    assert_eq!(
        (
            before(announced_at, traffic_at),
            task_from,
            states(&log, &child),
            mirrors(&log, &parent, &child),
            links,
            titles(&log, &parent, &child),
            listed,
            resumed.is_ok(),
            announced_again,
            states(&after, &child),
        ),
        (
            true,
            Some(json!(parent)),
            vec!["running".to_owned(), "idle end_turn".to_owned()],
            vec!["running".to_owned(), "idle end_turn".to_owned()],
            vec![json!({"type": "session", "sessionId": child})],
            vec!["Fixture session title".to_owned()],
            vec![json!(parent)],
            true,
            vec!["Fixture session title".to_owned()],
            vec!["idle end_turn".to_owned()],
        ),
        "started session traffic: {log:#?}\nafter the resume: {after:#?}"
    );
}

// Covers: a started session the daemon unloaded, here by restarting, is
// still a child the parent can prompt again: after the parent's resume its
// relay stops once the saved session replays, and the `sessions` call that
// prompts it follows it again, so its next turn reaches the host.
// Owner: ACP v2 child sessions, over the real stdio server and daemon
#[test]
fn v2_started_session_is_followed_again_once_prompted() {
    let workspace = Workspace::new();
    let (mut server, parent) = v2_session(&workspace);
    let task = json!({"id": "w", "name": "bash", "arguments": {"command": "true"}}).to_string();
    let call = json!({
        "id": "start",
        "name": "sessions",
        "arguments": {"action": "new", "workspace": workspace.project, "prompt": task},
    });
    let (_, child) = start_child(&mut server, &parent, "start", &call, |log, child| {
        idle(log, &parent, child)
    });
    drop(server);
    stop_daemon(&workspace.home);

    let mut server = AcpServer::spawn(&workspace.home, "tool-call", &workspace.project);
    let initialize = json!({
        "protocolVersion": 2,
        "info": {"name": "subagent-tests", "version": "0"},
        "capabilities": {},
    });
    server.request("initialize", initialize).0.unwrap();
    let (resumed, before_answer) = server.request_notifications(
        "session/resume",
        json!({"sessionId": parent, "cwd": workspace.project}),
    );
    resumed.unwrap();
    let mut resumed: Vec<Value> = before_answer
        .into_iter()
        .map(|params| json!({"method": "session/update", "params": params}))
        .collect();
    while !idle(&resumed, &parent, &child) {
        resumed.push(server.recv("the unloaded child's state after a resume"));
    }

    let call = json!({
        "id": "again",
        "name": "sessions",
        "arguments": {"action": "prompt", "session": child, "prompt": task},
    });
    let prompt = json!({
        "sessionId": parent,
        "prompt": [{"type": "text", "text": call.to_string()}],
    });
    server.send(
        &json!({"jsonrpc": "2.0", "id": "again", "method": "session/prompt", "params": prompt}),
    );
    let mut log = Vec::new();
    while !idle(&log, &parent, &child) {
        log.push(server.recv("the child's next turn"));
    }

    assert_eq!(
        (states(&log, &child), mirrors(&log, &parent, &child)),
        (
            vec!["running".to_owned(), "idle end_turn".to_owned()],
            vec!["running".to_owned(), "idle end_turn".to_owned()],
        ),
        "prompted child traffic: {log:#?}"
    );
}
