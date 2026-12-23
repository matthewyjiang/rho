use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{Message, ToolResult},
    tool::{ToolMetadata, ToolOutput},
    RunEvent, ToolCallId, ToolCompletion, ToolExecution,
};
use serde_json::json;

use super::{FinishedCall, FinishedCalls, UnsavedOutputs};

fn finished(call: &str, diff: Option<&str>) -> FinishedCall {
    FinishedCall {
        call: call.into(),
        diff: diff.map(str::to_owned),
        script_calls: None,
    }
}

fn result(call: &str) -> Message {
    Message::ToolResult(ToolResult::succeeded(call, "done").into())
}

// Covers: a save writes what a call showed once, with its result or in a
// later save when the run saved the result first, never before the result,
// as when a step holds it back, and names which of the results under a
// reused id it is of; an interrupted call's result, whose call never
// finished, is none of them.
// Owner: session runtime turn persistence
#[test]
fn an_output_is_written_once_and_never_before_its_result() {
    let interrupted = || Message::ToolResult(ToolResult::interrupted("x").into());
    // Per case, each save's calls finished since the last, the rows it adds,
    // and the outputs it writes, as the diff and how many results are newer.
    type Save<'a> = (
        Vec<(&'a str, Option<&'a str>)>,
        Vec<Message>,
        Vec<(&'a str, usize)>,
    );
    let cases: [(&str, Vec<Save>); 5] = [
        (
            "with its result, or after it",
            vec![
                (
                    vec![("x", Some("a"))],
                    vec![result("x"), result("y")],
                    vec![("a", 0)],
                ),
                (vec![("y", Some("b"))], vec![], vec![("b", 0)]),
                (vec![], vec![result("z")], vec![]),
            ],
        ),
        (
            "held back under a reused id",
            vec![
                (vec![("x", Some("a"))], vec![result("x")], vec![("a", 0)]),
                (vec![("x", Some("b"))], vec![], vec![]),
                (vec![], vec![result("x")], vec![("b", 0)]),
            ],
        ),
        (
            "a later call of its id showed nothing more",
            vec![(
                vec![("x", Some("a")), ("x", None)],
                vec![result("x"), result("x")],
                vec![("a", 1)],
            )],
        ),
        (
            "late, with a newer result of its id",
            vec![
                (vec![], vec![result("x")], vec![]),
                (
                    vec![("x", Some("a")), ("x", Some("b"))],
                    vec![result("x")],
                    vec![("a", 1), ("b", 0)],
                ),
            ],
        ),
        (
            "after an interrupted call of its id",
            vec![(
                vec![("x", Some("a"))],
                vec![interrupted(), result("x")],
                vec![("a", 0)],
            )],
        ),
    ];
    for (case, saves) in cases {
        let mut unsaved = UnsavedOutputs::default();
        for (calls, rows, expected) in saves {
            for (call, diff) in calls {
                unsaved.record(finished(call, diff));
            }
            let written = unsaved.of(&rows);
            unsaved.mark_written(&rows);
            let written: Vec<_> = written
                .iter()
                .map(|output| (output.diff.as_deref().unwrap(), output.newer))
                .collect();
            assert_eq!(written, expected, "{case}");
        }
    }
}

// Covers: what a finished call showed is its diff and, for a script alone,
// how many tools it called: another tool's own `calls` data is not saved.
// Owner: session runtime turn persistence
#[test]
fn only_a_scripts_call_count_is_taken() {
    let id = ToolCallId::from_string("call").unwrap();
    let shown = |name: &str, output: ToolOutput| {
        let mut outputs = FinishedCalls::default();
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
        Some(FinishedCall {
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
        [
            output(None, Some(3)),
            output(None, None),
            output(Some("+a"), None)
        ]
    );
}
