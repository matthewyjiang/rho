use std::{
    path::Path,
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::{AcpServer, Workspace};

/// Failure bound for a background process to write its pid.
const PID_TIMEOUT: Duration = Duration::from_secs(30);

/// What the process writes before it waits: a `€` (E2 82 AC) split across
/// two writes, the second held until `part2` exists. `release_split` creates
/// it once the daemon has sent the first, so the daemon reads them apart.
fn split_output(part2: &Path) -> String {
    format!(
        r"printf 'a\342\202'; while [ ! -e '{}' ]; do sleep 0.02; done; printf '\254b\n'",
        part2.display()
    )
}

/// Reads until the first write of `split_output` reached the host, then lets
/// the process write the rest.
fn release_split(server: &AcpServer, log: &mut Vec<Value>, id: &str, part2: &Path) {
    while terminal_bytes(log, id).is_empty() {
        log.push(server.recv("the first half of the split output"));
    }
    std::fs::write(part2, "").unwrap();
}

/// `rho acp` on the fixture's tool-call mode in bypass mode, initialized for
/// ACP v2, with one session open.
fn v2_session(workspace: &Workspace) -> (AcpServer, String) {
    let config = workspace.home.config_path.clone();
    let settings = std::fs::read_to_string(&config)
        .unwrap()
        .replace("permission_mode = \"plan\"", "permission_mode = \"bypass\"");
    std::fs::write(config, settings).unwrap();
    let mut server = AcpServer::spawn(&workspace.home, "tool-call", &workspace.project);
    let initialized = server
        .request(
            "initialize",
            json!({"protocolVersion": 2, "info": {"name": "terminal-tests", "version": "0"}}),
        )
        .0
        .unwrap();
    assert_eq!(initialized["protocolVersion"], 2);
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

/// Starts `command` as a background process with the `process` tool, after
/// it writes its pid to `pid_file`, and reads until the turn ends.
fn start_process(
    server: &mut AcpServer,
    session_id: &str,
    pid_file: &Path,
    command: &str,
) -> (Vec<Value>, Sleeper) {
    let command = format!("echo $$ > '{}'; {command}", pid_file.display());
    let call = json!({
        "id": "process",
        "name": "process",
        "arguments": {"action": "start", "command": command},
    });
    let prompt = json!({
        "sessionId": session_id,
        "prompt": [{"type": "text", "text": call.to_string()}],
    });
    server.send(
        &json!({"jsonrpc": "2.0", "id": "start", "method": "session/prompt", "params": prompt}),
    );
    let mut log = Vec::new();
    read_until(server, &mut log, |message| {
        message["params"]["update"]["stopReason"] == "end_turn"
    });
    (log, Sleeper(wait_for_pid(pid_file)))
}

/// Appends the agent's messages to `log` until `done` holds for one.
fn read_until(server: &AcpServer, log: &mut Vec<Value>, mut done: impl FnMut(&Value) -> bool) {
    loop {
        let message = server.recv("terminal traffic");
        let finished = done(&message);
        log.push(message);
        if finished {
            return;
        }
    }
}

fn update(message: &Value) -> &Value {
    &message["params"]["update"]
}

/// The bytes a v2 host keeps for terminal `id` after `log`: a snapshot
/// replaces them, and each chunk, decoded on its own, appends.
fn terminal_bytes(log: &[Value], id: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    for message in log {
        let update = update(message);
        if update["terminalId"] != id {
            continue;
        }
        let decode = |data: &Value| STANDARD.decode(data.as_str().unwrap()).unwrap();
        match update["sessionUpdate"].as_str() {
            Some("terminal_update") if update.get("output").is_some() => {
                bytes = decode(&update["output"]["data"]);
            }
            Some("terminal_output_chunk") => bytes.extend(decode(&update["data"])),
            _ => {}
        }
    }
    bytes
}

/// Whether `update` is the `process` call's, showing terminal `id`.
fn links(update: &Value, id: &str) -> bool {
    update["toolCallId"] == "process"
        && update["content"]
            .as_array()
            .is_some_and(|content| content.contains(&json!({"type": "terminal", "terminalId": id})))
}

/// The terminals the state update `message` lists, if it is one.
fn listed(message: &Value) -> Option<Vec<&str>> {
    let update = update(message);
    (update["sessionUpdate"] == "state_update").then(|| {
        update["background"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|work| work["terminalId"].as_str())
            .collect()
    })
}

fn wait_for_pid(path: &Path) -> libc::pid_t {
    let deadline = Instant::now() + PID_TIMEOUT;
    loop {
        if let Some(pid) = std::fs::read_to_string(path)
            .ok()
            .and_then(|pid| pid.trim().parse().ok())
        {
            return pid;
        }
        // timing-ok: PID_TIMEOUT tripwire on the pid poll
        assert!(Instant::now() < deadline, "the process never wrote its pid");
        // timing-ok: poll interval under the PID_TIMEOUT tripwire
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Kills the process group still running when dropped, so a failed test
/// leaves no sleeper behind.
struct Sleeper(libc::pid_t);

impl Drop for Sleeper {
    fn drop(&mut self) {
        // SAFETY: plain integer call; a group that ended meanwhile is
        // signalled in vain.
        unsafe { libc::kill(-self.0, libc::SIGKILL) };
    }
}

// Covers: a background process is an ACP v2 terminal: announced with its
// command and absolute cwd before the first state that lists it, linked
// from the `process` call that started it, its output sent as chunks that
// decode, each on its own, to the bytes it wrote, a UTF-8 sequence split
// across two writes included; `terminal/cancel` ends it with `exitStatus`
// and the cancel capability withdrawn, after all its output and before the
// state that drops it, and a second cancel is invalid; a replay once it
// ended no longer links it.
// Owner: ACP v2 terminals, over the real stdio server and daemon
#[test]
fn v2_background_process_is_a_terminal_with_its_output() {
    let workspace = Workspace::new();
    let pid_file = workspace.project.join("terminal.pid");
    let part2 = workspace.project.join("part2");
    let (mut server, session_id) = v2_session(&workspace);
    let command = format!("{}; exec sleep 600", split_output(&part2));
    let (mut log, _sleeper) = start_process(&mut server, &session_id, &pid_file, &command);
    let announced = log
        .iter()
        .position(|message| update(message)["sessionUpdate"] == "terminal_update")
        .expect("the terminal is announced");
    let id = update(&log[announced])["terminalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let first_listed = log
        .iter()
        .position(|message| listed(message).is_some_and(|listed| listed.contains(&&*id)))
        .expect("a state lists the terminal");
    release_split(&server, &mut log, &id, &part2);
    let written = "a€b\n".as_bytes();
    while terminal_bytes(&log, &id).len() < written.len() {
        log.push(server.recv("terminal output"));
    }
    let linked = log.iter().any(|message| links(update(message), &id));

    let cancel = json!({"sessionId": session_id, "terminalId": id});
    let ended_at = log.len();
    // The exit and the state that drops the terminal may come before the
    // cancel's reply, so the updates that precede it are kept.
    let (cancelled, before_reply) = server.request_notifications("terminal/cancel", cancel.clone());
    log.extend(
        before_reply
            .into_iter()
            .map(|params| json!({"method": "session/update", "params": params})),
    );
    let dropped = |message: &Value| listed(message).is_some_and(|listed| listed.is_empty());
    let dropped_at = match log[ended_at..].iter().position(dropped) {
        Some(at) => ended_at + at,
        None => {
            read_until(&server, &mut log, dropped);
            log.len() - 1
        }
    };
    let ended = &log[ended_at..=dropped_at];
    let exit = ended
        .iter()
        .position(|message| update(message).get("exitStatus").is_some());
    let output_after_exit = exit.is_some_and(|exit| {
        ended[exit..]
            .iter()
            .any(|message| update(message)["sessionUpdate"] == "terminal_output_chunk")
    });
    let again = server
        .request("terminal/cancel", cancel)
        .0
        .map_err(|error| error["code"].clone());
    let resume = json!({
        "sessionId": session_id, "cwd": workspace.project, "replayFrom": {"type": "start"},
    });
    let (resumed, replay) = server.request_notifications("session/resume", resume);
    resumed.unwrap();
    let replay_linked = replay
        .iter()
        .any(|notification| links(&notification["update"], &id));

    assert_eq!(
        (
            update(&log[announced]).clone(),
            announced < first_listed,
            linked,
            terminal_bytes(&log, &id),
            cancelled,
            exit.map(|exit| update(&ended[exit]).clone()),
            output_after_exit,
            again,
            replay_linked,
        ),
        (
            json!({
                "sessionUpdate": "terminal_update", "terminalId": id,
                "command": format!("echo $$ > '{}'; {command}", pid_file.display()),
                "cwd": workspace.project, "capabilities": {"cancel": {}},
            }),
            true,
            true,
            written.to_vec(),
            Ok(json!({})),
            Some(json!({
                "sessionUpdate": "terminal_update", "terminalId": id,
                "exitStatus": {}, "capabilities": null,
            })),
            false,
            Err(json!(-32602)),
            false,
        ),
        "terminal traffic: {log:#?}"
    );
}

// Covers: a resume replaces what the host keeps of a running terminal with
// the output the daemon retains, before the resume's answer, and later
// output appends to it, so a host that already had the output does not
// show it twice; the replayed `process` call still links its terminal.
// Owner: ACP v2 terminals, over the real stdio server and daemon
#[test]
fn v2_resume_replaces_a_terminals_output_with_a_snapshot() {
    let workspace = Workspace::new();
    let pid_file = workspace.project.join("terminal.pid");
    let go = workspace.project.join("go");
    let part2 = workspace.project.join("part2");
    let (mut server, session_id) = v2_session(&workspace);
    let command = format!(
        "{}; while [ ! -e '{}' ]; do sleep 0.05; done; printf 'c\\n'; exec sleep 600",
        split_output(&part2),
        go.display()
    );
    let (mut log, _sleeper) = start_process(&mut server, &session_id, &pid_file, &command);
    let id = log
        .iter()
        .find_map(|message| {
            let update = update(message);
            (update["sessionUpdate"] == "terminal_update").then(|| update["terminalId"].clone())
        })
        .and_then(|id| id.as_str().map(str::to_owned))
        .expect("the terminal is announced");
    release_split(&server, &mut log, &id, &part2);
    let written = "a€b\n".as_bytes();
    while terminal_bytes(&log, &id).len() < written.len() {
        log.push(server.recv("terminal output"));
    }

    let resume = json!({
        "sessionId": session_id, "cwd": workspace.project, "replayFrom": {"type": "start"},
    });
    let (resumed, before_answer) = server.request_notifications("session/resume", resume);
    let snapshot = before_answer.iter().find_map(|notification| {
        let update = &notification["update"];
        (update["sessionUpdate"] == "terminal_update" && update.get("output").is_some())
            .then(|| update.clone())
    });
    let replay_linked = before_answer
        .iter()
        .any(|notification| links(&notification["update"], &id));
    log.extend(
        before_answer
            .into_iter()
            .map(|params| json!({"method": "session/update", "params": params})),
    );
    std::fs::write(&go, "").unwrap();
    let after = "a€b\nc\n".as_bytes();
    while terminal_bytes(&log, &id).len() < after.len() {
        log.push(server.recv("terminal output after the resume"));
    }

    assert_eq!(
        (
            resumed.is_ok(),
            snapshot.map(|snapshot| snapshot["output"].clone()),
            replay_linked,
            terminal_bytes(&log, &id),
        ),
        (
            true,
            Some(json!({"data": STANDARD.encode(written)})),
            true,
            after.to_vec(),
        ),
        "terminal traffic: {log:#?}"
    );
}
