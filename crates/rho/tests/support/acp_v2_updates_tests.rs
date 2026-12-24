//! ACP v2 Preview shapes of what a turn reports: a call a cancel interrupts
//! ends `cancelled`, a cleared todo list is `plan_removed`, a plan approval
//! shows its plan as a markdown plan, an answer that approves nothing
//! rejects without leaving the turn waiting, an approval a cancel leaves
//! open ends its call `cancelled`, and a move is one `move` diff.

use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::{stop_daemon, AcpServer, Workspace};

/// `rho acp` on the tool-call fixture with `behavior` settings in place
/// of plan mode.
fn server(workspace: &Workspace, behavior: &str) -> AcpServer {
    let config = workspace.home.config_path.clone();
    let settings = std::fs::read_to_string(&config)
        .unwrap()
        .replace("permission_mode = \"plan\"", behavior);
    std::fs::write(config, settings).unwrap();
    AcpServer::spawn(&workspace.home, "tool-call", &workspace.project)
}

/// A v2 session on `server`.
fn session(server: &mut AcpServer, workspace: &Workspace) -> String {
    server
        .request(
            "initialize",
            json!({
                "protocolVersion": 2,
                "info": {"name": "updates-tests", "version": "0"},
                "capabilities": {},
            }),
        )
        .0
        .unwrap();
    let created = server
        .request("session/new", json!({"cwd": workspace.project}))
        .0
        .unwrap();
    created["sessionId"].as_str().unwrap().to_owned()
}

fn call(id: &str, name: &str, arguments: Value) -> String {
    json!({"id": id, "name": name, "arguments": arguments}).to_string()
}

/// The updates of `kinds`, in order.
fn of_kinds(updates: &[Value], kinds: &[&str]) -> Vec<Value> {
    updates
        .iter()
        .filter(|update| {
            kinds
                .iter()
                .any(|kind| update["sessionUpdate"].as_str() == Some(kind))
        })
        .cloned()
        .collect()
}

// Covers: a call still running when `session/cancel` ends the turn gets the
// final status `cancelled` before `idle`, not `failed`.
// Owner: ACP v2 tool call status
#[test]
fn a_cancelled_call_ends_cancelled_before_idle() {
    let workspace = Workspace::new();
    let mut server = server(&workspace, "permission_mode = \"bypass\"");
    let session_id = session(&mut server, &workspace);
    server.send(&json!({
        "jsonrpc": "2.0", "id": "p", "method": "session/prompt",
        "params": {"sessionId": session_id, "prompt": [{"type": "text",
            "text": call("long", "bash", json!({"command": "sleep 60"}))}]},
    }));
    let mut updates = Vec::new();
    let mut cancelled = false;
    loop {
        let message = server.recv("cancelled turn");
        if message["method"] != "session/update" {
            continue;
        }
        let update = message["params"]["update"].clone();
        let running = update["toolCallId"] == "long" && update["status"] == "in_progress";
        let idle = update["state"] == "idle";
        updates.push(update);
        if running && !cancelled {
            cancelled = true;
            server.send(&json!({
                "jsonrpc": "2.0", "method": "session/cancel",
                "params": {"sessionId": session_id},
            }));
        }
        if idle {
            break;
        }
    }
    let ending: Vec<_> = of_kinds(&updates, &["tool_call_update", "state_update"])
        .into_iter()
        .rev()
        .take(2)
        .rev()
        .collect();
    assert_eq!(
        ending,
        vec![
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "long", "status": "cancelled"}),
            json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "cancelled", "background": []}),
        ]
    );
    server.quit();
    stop_daemon(&workspace.home);
}

// Covers: clearing the todo list removes its plan rather than leaving an
// empty one.
// Owner: ACP v2 plans
#[test]
fn a_cleared_todo_list_removes_its_plan() {
    let workspace = Workspace::new();
    let mut server = server(&workspace, "permission_mode = \"bypass\"");
    let session_id = session(&mut server, &workspace);
    let todos = json!({"todos": [{"content": "ship", "status": "pending"}]});
    let (_, listed) = server.prompt_v2(&session_id, &call("t1", "todo", todos));
    let (_, cleared) = server.prompt_v2(&session_id, &call("t2", "todo", json!({"todos": []})));
    let plans = of_kinds(
        &[listed, cleared].concat(),
        &["plan_update", "plan_removed"],
    );
    assert_eq!(
        plans,
        vec![
            json!({"sessionUpdate": "plan_update", "plan": {"type": "items", "planId": "rho-todos",
                "entries": [{"content": "ship", "priority": "medium", "status": "pending"}]}}),
            json!({"sessionUpdate": "plan_removed", "planId": "rho-todos"}),
        ]
    );
    server.quit();
    stop_daemon(&workspace.home);
}

// Covers: a plan approval sends its plan as a markdown plan before asking;
// keeping planning, a `cancelled` outcome, or an outcome Rho doesn't know
// removes it and lets the turn reach `idle` (it hung waiting for an answer
// the daemon never got), while an approval keeps it.
// Owner: ACP v2 plan approval
#[test]
fn plan_approvals_show_the_plan_and_unanswered_ones_reject() {
    let workspace = Workspace::new();
    let mut server = server(&workspace, "permission_mode = \"plan\"");
    let session_id = session(&mut server, &workspace);
    let plan = "1. Change the thing.";
    let markdown = json!({"sessionUpdate": "plan_update",
        "plan": {"type": "markdown", "planId": "rho-plan", "content": plan}});
    let removed = json!({"sessionUpdate": "plan_removed", "planId": "rho-plan"});
    let cases = [
        (
            "keep planning",
            json!({"outcome": "selected", "optionId": "keep_planning"}),
            vec![markdown.clone(), removed.clone()],
        ),
        (
            "cancelled",
            json!({"outcome": "cancelled"}),
            vec![markdown.clone(), removed.clone()],
        ),
        (
            "unknown outcome",
            json!({"outcome": "_unknown"}),
            vec![markdown.clone(), removed.clone()],
        ),
        (
            "approved",
            json!({"outcome": "selected", "optionId": "allow_edits"}),
            vec![markdown.clone()],
        ),
    ];
    for (label, outcome, expected) in cases {
        let exchange = server.prompt_v2_answering(
            &session_id,
            &call("plan", "exit_plan_mode", json!({ "plan": plan })),
            |_| json!({"outcome": outcome.clone()}),
        );
        assert_eq!(
            of_kinds(&exchange.updates, &["plan_update", "plan_removed"]),
            expected,
            "{label}"
        );
    }
    server.quit();
    stop_daemon(&workspace.home);
}

// Covers: in supervised mode, an approval the host answers `cancelled` or
// with an outcome Rho doesn't know rejects the call, which is not run, and
// the turn reaches `idle` instead of waiting for an answer.
// Owner: ACP v2 permission responses
#[test]
fn an_unanswered_approval_rejects_the_call() {
    let workspace = Workspace::new();
    let mut server = server(&workspace, "permission_mode = \"supervised\"");
    let session_id = session(&mut server, &workspace);
    for (label, outcome) in [
        ("cancelled", json!({"outcome": "cancelled"})),
        ("unknown outcome", json!({"outcome": "_unknown"})),
    ] {
        let target = workspace
            .project
            .join(format!("{}.txt", label.replace(' ', "-")));
        let exchange = server.prompt_v2_answering(
            &session_id,
            &call(
                "write",
                "write",
                json!({"path": target, "content": "written"}),
            ),
            |_| json!({"outcome": outcome.clone()}),
        );
        let statuses: Vec<_> = exchange
            .updates
            .iter()
            .filter(|update| update["sessionUpdate"] == "tool_call_update")
            .filter_map(|update| update["status"].as_str())
            .collect();
        assert_eq!(
            (statuses.last().copied(), target.exists()),
            (Some("failed"), false),
            "{label}"
        );
    }
    server.quit();
    stop_daemon(&workspace.home);
}

// Covers: a host cancels the turn while an approval is open, then answers
// the approval `cancelled`, as ACP hosts do. The cancel withdraws the
// approval, which the daemon denies as it does; the call was interrupted, not
// denied, so it ends `cancelled`, and nothing is written.
// Owner: daemon approval cancel, through ACP v2
#[test]
fn an_approval_a_cancel_leaves_open_ends_cancelled() {
    let workspace = Workspace::new();
    let mut server = server(&workspace, "permission_mode = \"supervised\"");
    let session_id = session(&mut server, &workspace);
    let target = workspace.project.join("cancelled.txt");
    server.send(&json!({
        "jsonrpc": "2.0", "id": "p", "method": "session/prompt",
        "params": {"sessionId": session_id, "prompt": [{"type": "text",
            "text": call("write", "write", json!({"path": target, "content": "written"}))}]},
    }));
    let mut statuses = Vec::new();
    let stop_reason = loop {
        let message = server.recv("the cancelled turn");
        if message["method"] == "session/request_permission" {
            server.send(&json!({
                "jsonrpc": "2.0", "method": "session/cancel",
                "params": {"sessionId": session_id},
            }));
            server.send(&json!({
                "jsonrpc": "2.0", "id": message["id"], "result": {"outcome": {"outcome": "cancelled"}},
            }));
            continue;
        }
        let update = &message["params"]["update"];
        if update["toolCallId"] == "write" {
            statuses.extend(update["status"].as_str().map(str::to_owned));
        }
        if update["state"] == "idle" {
            break update["stopReason"].clone();
        }
    };
    assert_eq!(
        (
            statuses.last().map(String::as_str),
            stop_reason,
            target.exists()
        ),
        (Some("cancelled"), json!("cancelled"), false)
    );
    server.quit();
    stop_daemon(&workspace.home);
}

// Covers: an `apply_patch` move is one `move` change whose `git_patch`
// renames the file with absolute paths and carries the edit; the source's
// deletion is not reported apart.
// Owner: ACP v2 diffs
#[cfg(unix)]
#[test]
fn a_moved_file_is_one_move_diff() {
    let workspace = Workspace::new();
    let mut server = server(
        &workspace,
        "permission_mode = \"bypass\"\nedit_tool = \"apply_patch\"",
    );
    let session_id = session(&mut server, &workspace);
    std::fs::write(workspace.project.join("a.txt"), "old\n").unwrap();
    let patch = "*** Begin Patch\n*** Update File: a.txt\n*** Move to: b.txt\n@@\n-old\n+new\n*** End Patch";
    let (_, updates) = server.prompt_v2(
        &session_id,
        &call("mv", "apply_patch", json!({ "input": patch })),
    );
    let diffs: Vec<_> = updates
        .iter()
        .filter(|update| update["toolCallId"] == "mv")
        .filter_map(|update| update["content"].as_array())
        .flatten()
        .filter(|content| content["type"] == "diff")
        .cloned()
        .collect();
    let (from, to) = (
        workspace.project.join("a.txt").display().to_string(),
        workspace.project.join("b.txt").display().to_string(),
    );
    assert_eq!(
        diffs,
        vec![json!({
            "type": "diff",
            "changes": [{"operation": "move", "oldPath": from, "path": to, "fileType": "text"}],
            "patch": {"format": "git_patch", "text": format!(
                "diff --git {from} {to}\nrename from {from}\nrename to {to}\n--- {from}\n+++ {to}\n@@ -1 +1 @@\n-old\n+new\n"
            )},
        })]
    );
    server.quit();
    stop_daemon(&workspace.home);
}
