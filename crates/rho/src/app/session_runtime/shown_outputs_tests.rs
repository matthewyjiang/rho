use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{Message, ToolResult},
    tool::{OperationKind, ToolMetadata, ToolOutput, ToolProgress},
    RunEvent, ToolCallId, ToolCompletion, ToolExecution,
};
use serde_json::json;

use super::{CallWatcher, FinishedCall, UnsavedOutputs};
use crate::{session::tree::ShownSurface, tools::ui::ReportedSurface};

fn finished(call: &str, diff: Option<&str>) -> FinishedCall {
    FinishedCall {
        call: call.into(),
        diff: diff.map(str::to_owned),
        script_calls: None,
        todo: None,
        surfaces: Vec::new(),
    }
}

fn result(call: &str) -> Message {
    Message::ToolResult(ToolResult::succeeded(call, "done").into())
}

// Covers: a save writes what a call showed once, with its result or in a
// later save when the run saved the result first, never before the result,
// as when a step holds it back, and names which of the results under a
// reused id it is of. Until then a host gets no rows of the step, which it
// would show without that output; an interrupted call's result, whose call never
// finished, is none of them.
// Owner: session runtime turn persistence
#[test]
fn an_output_is_written_once_and_never_before_its_result() {
    let interrupted = || Message::ToolResult(ToolResult::interrupted("x").into());
    // Per case, each save's calls finished since the last, the rows it adds,
    // the outputs it writes, as the diff and how many results are newer, and
    // whether every result written so far then has its own.
    type Save<'a> = (
        Vec<(&'a str, Option<&'a str>)>,
        Vec<Message>,
        Vec<(&'a str, usize)>,
        bool,
    );
    let cases: [(&str, Vec<Save>); 5] = [
        (
            "with its result, or after it",
            vec![
                (
                    vec![("x", Some("a"))],
                    vec![result("x"), result("y")],
                    vec![("a", 0)],
                    false,
                ),
                (vec![("y", Some("b"))], vec![], vec![("b", 0)], true),
                (vec![], vec![result("z")], vec![], false),
            ],
        ),
        (
            "held back under a reused id",
            vec![
                (
                    vec![("x", Some("a"))],
                    vec![result("x")],
                    vec![("a", 0)],
                    true,
                ),
                (vec![("x", Some("b"))], vec![], vec![], true),
                (vec![], vec![result("x")], vec![("b", 0)], true),
            ],
        ),
        (
            "a later call of its id showed nothing more",
            vec![(
                vec![("x", Some("a")), ("x", None)],
                vec![result("x"), result("x")],
                vec![("a", 1)],
                true,
            )],
        ),
        (
            "late, with a newer result of its id",
            vec![
                (vec![], vec![result("x")], vec![], false),
                (
                    vec![("x", Some("a")), ("x", Some("b"))],
                    vec![result("x")],
                    vec![("a", 1), ("b", 0)],
                    true,
                ),
            ],
        ),
        (
            "after an interrupted call of its id",
            vec![(
                vec![("x", Some("a"))],
                vec![interrupted(), result("x")],
                vec![("a", 0)],
                true,
            )],
        ),
    ];
    for (case, saves) in cases {
        let mut unsaved = UnsavedOutputs::default();
        for (calls, rows, expected, so_far) in saves {
            for (call, diff) in calls {
                unsaved.record(finished(call, diff));
            }
            let written = unsaved.of(&rows);
            unsaved.mark_written(&rows, unsaved.recorded());
            let written: Vec<_> = written
                .iter()
                .map(|output| (output.diff.as_deref().unwrap(), output.newer))
                .collect();
            assert_eq!(
                (written, unsaved.all_written()),
                (expected, so_far),
                "{case}"
            );
        }
    }
}

// Covers: a call that finishes while a save that has its result writes is
// kept for the next save, not taken for written.
// Owner: session runtime turn persistence
#[test]
fn an_output_recorded_as_a_save_writes_waits_for_the_next() {
    let mut unsaved = UnsavedOutputs::default();
    let rows = [result("x")];
    let (first, recorded) = (unsaved.of(&rows).len(), unsaved.recorded());
    unsaved.record(finished("x", Some("a")));
    unsaved.mark_written(&rows, recorded);
    let next = unsaved.of(&[]);

    let next: Vec<_> = next
        .iter()
        .map(|output| (output.diff.as_deref(), output.newer))
        .collect();
    assert_eq!((first, next), (0, vec![(Some("a"), 0)]));
}

// Covers: what a finished call showed is its diff, for a script alone how
// many tools it called, and for a `todo` change alone its list: another tool's
// own `calls` data is not saved.
// Owner: session runtime turn persistence
#[test]
fn only_a_scripts_call_count_and_a_todo_changes_list_are_taken() {
    let id = ToolCallId::from_string("call").unwrap();
    let shown = |name: &str, output: ToolOutput| {
        let mut outputs = CallWatcher::default();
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
    let list = json!({"todos": [{"content": "a", "status": "pending"}]});
    let output = |diff: Option<&str>, script_calls, todo| {
        Some(FinishedCall {
            call: "call".into(),
            diff: diff.map(str::to_owned),
            script_calls,
            todo,
            surfaces: Vec::new(),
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
            shown(
                "todo",
                ToolOutput::text("done")
                    .with_structured_content(list.clone())
                    .metadata(
                        ToolMetadata::default().operation(OperationKind::Other("todo".into()))
                    )
            ),
        ],
        [
            output(None, Some(3), None),
            output(None, None, None),
            output(Some("+a"), None, None),
            output(None, None, Some(list))
        ]
    );
}

// Covers: a script's surfaces are taken in the order shown, each once though
// every later progress repeats the latest, also from a script a cancelled
// run settled without reporting its end; another tool's are its own call's,
// which the history already has.
// Owner: session runtime turn persistence
#[test]
fn a_scripts_surfaces_are_taken_once_each_however_it_ends() {
    let id = ToolCallId::from_string("call").unwrap();
    let surface = |call: &str| {
        std::sync::Arc::new(ShownSurface {
            call: call.into(),
            surface: "s".into(),
            messages: vec![json!({"n": 1.5})],
        })
    };
    let taken = |name: &str, ends: bool| {
        let mut watcher = CallWatcher::default();
        let mut events = vec![RunEvent::ToolStarted {
            call_id: id.clone(),
            name: name.into(),
            metadata: ToolMetadata::default(),
            execution: ToolExecution::Attached,
        }];
        events.extend([("a", true), ("a", false), ("b", false), ("b", false)].map(
            |(call, waiting)| {
                let report = ReportedSurface {
                    waiting,
                    shown: surface(call),
                };
                RunEvent::ToolUpdated {
                    call_id: id.clone(),
                    progress: ToolProgress::new("").with_metadata(report.metadata().unwrap()),
                }
            },
        ));
        if ends {
            events.push(RunEvent::ToolFinished {
                call_id: id.clone(),
                result: ToolCompletion::Completed(ToolOutput::text("done")),
            });
        }
        let mut finished: Vec<_> = events
            .iter()
            .filter_map(|event| watcher.finished_by(event))
            .collect();
        finished.extend(watcher.unfinished());
        finished
    };
    let call = |surfaces| {
        vec![FinishedCall {
            surfaces,
            ..finished("call", None)
        }]
    };
    let both = || vec![surface("a"), surface("b")];
    assert_eq!(
        [
            taken("codemode", true),
            taken("codemode", false),
            taken("ui", true),
        ],
        [call(both()), call(both()), call(Vec::new())]
    );
}
