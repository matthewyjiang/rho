use std::collections::HashSet;

use agent_client_protocol::v1::schema::{ToolCallUpdate, ToolCallUpdateFields};
use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

const WORKSPACE: &str = "/work";

/// What rho makes of an ask of `tool`, titled `title` by Kiro, for
/// `capability` on `resource`: the title it shows and what an approval for
/// the session covers. `input` is the call's, where Kiro told it first.
fn asked(
    tool: &str,
    title: &str,
    (capability, resource): (&str, &str),
    input: Option<Value>,
) -> (String, Option<String>) {
    let mut calls = CallFolders::default();
    if let Some(input) = input {
        let update = json!({"sessionUpdate": "tool_call", "toolCallId": "call", "rawInput": input});
        calls.hear("session/update", &json!({ "update": update }));
    }
    let meta = json!({"kiro": {
        "toolId": tool,
        "consent": {"capability": capability, "resource": resource},
    }});
    let call = ToolCallUpdate::new("call", ToolCallUpdateFields::new().title(title));
    let request =
        RequestPermissionRequest::new("session", call, vec![]).meta(meta.as_object().cloned());
    let AskedCall { title, covers } = calls.asked_call(&request, Path::new(WORKSPACE));
    (title.expect("the ask has a title"), covers)
}

// Covers: an ask names what the tool does to what and, for a command,
// where; one of a tool rho does not know, or of a command Kiro names no
// folder for, is asked each time.
// Owner: Kiro's asks (the daemon test keeps an approval across asks).
#[test]
fn an_ask_names_the_operation_its_object_and_a_commands_folder() {
    let write = ("fs_write", "a.txt");
    let etc = ("fs_read", "/etc");
    let make = ("shell", "make");
    let here = || Some(json!({"cwd": WORKSPACE}));
    // Each ask, its title, and whether an approval can be for the session.
    let cases = [
        (
            asked("fs_write", "Write File", write, None),
            "Write a.txt",
            true,
        ),
        (
            asked("delete_file", "Delete File", write, None),
            "Delete a.txt",
            true,
        ),
        (
            asked("new_tool", "Rename File", write, None),
            "Rename File: a.txt",
            false,
        ),
        (
            asked("read_file", "Read File", etc, None),
            "Read /etc",
            true,
        ),
        (
            asked("grep_search", "Grep Search", etc, None),
            "Search /etc",
            true,
        ),
        (
            asked("file_search", "File Search", etc, None),
            "File Search: /etc",
            false,
        ),
        (asked("run_command", "make", make, here()), "make", true),
        (
            asked("run_command", "make", make, Some(json!({}))),
            "make",
            true,
        ),
        (
            asked("run_command", "make", make, Some(json!({"cwd": "/other"}))),
            "In /other: make",
            true,
        ),
        (asked("execute_bash", "make", make, here()), "make", false),
        (
            asked("run_command", "make", make, None),
            "In a folder Kiro didn't name: make",
            false,
        ),
        (
            asked("invoke_sub_agent", "Sub-agent: x", ("subagent", "x"), None),
            "Sub-agent: x",
            false,
        ),
    ];
    for ((title, covers), expected, for_session) in cases {
        assert_eq!((title.as_str(), covers.is_some()), (expected, for_session));
    }
}

// Covers: an approval for one ask never answers another, even where a
// command is written to read like it.
// Owner: Kiro's asks.
#[test]
fn asks_that_differ_never_share_an_approval() {
    let run = |command: &str, folder: &str| {
        let input = json!({ "cwd": folder });
        asked("run_command", command, ("shell", command), Some(input))
    };
    let covered = [
        asked("fs_write", "Write File", ("fs_write", "a.txt"), None),
        asked("delete_file", "Delete File", ("fs_write", "a.txt"), None),
        run("Delete a.txt", WORKSPACE),
        run("In /other: make", WORKSPACE),
        run("make", "/other"),
        run("make", WORKSPACE),
    ]
    .map(|(_, covers)| covers.expect("each can be allowed for the session"));
    let distinct: HashSet<_> = covered.iter().collect();
    assert_eq!(distinct.len(), covered.len(), "{covered:#?}");
}
