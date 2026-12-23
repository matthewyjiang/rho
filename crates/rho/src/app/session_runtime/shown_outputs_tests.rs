use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{Message, ToolResult},
    tool::{ToolMetadata, ToolOutput},
    RunEvent, ToolCallId, ToolCompletion, ToolExecution,
};
use serde_json::json;

use super::{ShownOutputs, UnsavedOutputs};
use crate::session::tree::ShownOutput;

fn diff(call: &str) -> ShownOutput {
    ShownOutput {
        call: call.into(),
        diff: Some(format!("diff of {call}")),
        script_calls: None,
    }
}

fn result(call: &str) -> Message {
    Message::ToolResult(ToolResult::succeeded(call, "done").into())
}

// Covers: a save writes a call's output once, with its result or in a later
// save when the run saved the result first; an output whose result a save
// held back waits for it, so no other row can take it.
// Owner: session runtime turn persistence
#[test]
fn an_output_is_written_once_and_never_before_its_result() {
    let mut unsaved = UnsavedOutputs::default();
    let mut written = Vec::new();
    for (recorded, rows) in [
        (vec!["with"], vec![result("with"), result("saved-first")]),
        (vec!["saved-first", "held-back"], vec![]),
        (vec![], vec![result("held-back")]),
        (vec!["never-saved"], vec![result("other")]),
    ] {
        for call in recorded {
            unsaved.record(diff(call));
        }
        written.push(unsaved.of(&rows));
        unsaved.mark_written(&rows);
    }
    let calls: Vec<Vec<_>> = written
        .iter()
        .map(|outputs| outputs.iter().map(|output| output.call.as_str()).collect())
        .collect();
    assert_eq!(
        calls,
        [vec!["with"], vec!["saved-first"], vec!["held-back"], vec![]]
    );
}

// Covers: what a finished call showed is its diff and, for a script alone,
// how many tools it called: another tool's own `calls` data is not saved.
// Owner: session runtime turn persistence
#[test]
fn only_a_scripts_call_count_is_taken() {
    let id = ToolCallId::from_string("call").unwrap();
    let shown = |name: &str, output: ToolOutput| {
        let mut outputs = ShownOutputs::default();
        let started = outputs.finished_by(&RunEvent::ToolStarted {
            call_id: id.clone(),
            name: name.into(),
            metadata: ToolMetadata::default(),
            execution: ToolExecution::Attached,
        });
        assert_eq!(started, None);
        outputs.finished_by(&RunEvent::ToolFinished {
            call_id: id.clone(),
            result: ToolCompletion::Completed(output),
        })
    };
    let counted = || ToolOutput::text("done").with_structured_content(json!({"calls": 3}));
    let output = |diff: Option<&str>, script_calls| {
        Some(ShownOutput {
            call: "call".into(),
            diff: diff.map(str::to_owned),
            script_calls,
        })
    };
    assert_eq!(
        [
            shown("codemode", counted()),
            shown("mcp_tool", counted()),
            shown(
                "write",
                counted().metadata(ToolMetadata::default().diff("+a"))
            ),
        ],
        [output(None, Some(3)), None, output(Some("+a"), None)]
    );
}
