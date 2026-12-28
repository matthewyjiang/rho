use pretty_assertions::assert_eq;

use super::super::{Chunk, Snapshot, State, Stream};
use super::*;

fn snapshot() -> Snapshot {
    Snapshot {
        process_id: "proc-1".into(),
        command: "sleep 300".into(),
        state: State::Running,
        runtime_seconds: 1.25,
        first_cursor: 0,
        next_cursor: 2,
        available_cursor: 2,
        truncated: false,
        output_pending: false,
        chunks: vec![
            Chunk {
                cursor: 0,
                stream: Stream::Stdout,
                text: "out".into(),
            },
            Chunk {
                cursor: 1,
                stream: Stream::Stderr,
                text: "err".into(),
            },
        ],
        exit_code: None,
        terminal_detail: None,
        note: None,
    }
}

// Covers: process results keep id, command, state, cursor, and non-empty
// streams; a successful exit omits `exit: 0`, a failed one keeps its code
// Owner: process output
#[test]
fn snapshot_text_keeps_id_command_state_cursor_and_streams() {
    let exited = |code| Snapshot {
        state: State::Exited,
        exit_code: Some(code),
        chunks: Vec::new(),
        ..snapshot()
    };
    for (case, input, expected) in [
        (
            "running with streams",
            snapshot(),
            "process_id: proc-1\ncommand: sleep 300\nstate: running\nnext: 2\n\nstdout:\nout\nstderr:\nerr",
        ),
        (
            "successful exit",
            exited(0),
            "process_id: proc-1\ncommand: sleep 300\nstate: exited\nnext: 2",
        ),
        (
            "failed exit",
            exited(2),
            "process_id: proc-1\ncommand: sleep 300\nstate: exited\nnext: 2\nexit: 2",
        ),
    ] {
        assert_eq!(format_snapshot(&input), expected, "{case}");
    }
}

// Covers: every terminal failure reaches callers as a failed tool output;
// live snapshots remain successful observations, and a stop that ended the
// process did what was asked.
// Owner: process output adapter
#[test]
fn rendered_process_outcomes_flag_failures() {
    for (state, exit_code, failed) in [
        (State::Starting, None, false),
        (State::Running, None, false),
        (State::Exited, Some(0), false),
        (State::Exited, Some(2), true),
        (State::Exited, None, true),
        (State::Terminated, None, true),
        (State::TimedOut, Some(0), true),
        (State::FailedToStart, None, true),
    ] {
        let mut snapshot = snapshot();
        snapshot.state = state;
        snapshot.exit_code = exit_code;
        let stopped = Stopped::Ended(StopEnd {
            snapshot: snapshot.clone(),
            signal: None,
            unread_from: 0,
            left_out_from: None,
        });
        let output = render_snapshot(snapshot)
            .into_tool_output(rho_sdk::tool::ToolMetadata::new())
            .unwrap();
        assert_eq!(output.is_failure(), failed, "{state:?}, {exit_code:?}");
        assert_eq!(
            render_stop("proc-1".into(), stopped).is_failure(),
            failed && state != State::Terminated,
            "stop: {state:?}, {exit_code:?}"
        );
    }
}

// Covers: JSON output caps preserve process control data and replayable cursors,
// including progress past a chunk that cannot fit alone.
// Owner: process script-output budgeting; existing tests only bound model text.
#[test]
fn process_data_budget_preserves_control_fields_and_pages_chunks() {
    let mut input = snapshot();
    // Escaping makes these chunks larger in JSON than in model-facing text.
    for chunk in &mut input.chunks {
        chunk.text = "\u{0001}".repeat(64);
    }
    let original = serde_json::json!({
        "action": "snapshot",
        "process_id": "proc-1",
        "command": "sleep 300",
        "state": "running",
        "runtime_seconds": 1.25,
        "first_cursor": 0,
        "next_cursor": 2,
        "available_cursor": 2,
        "truncated": false,
        "output_pending": false,
        "chunks": [
            {"cursor": 0, "stream": "stdout", "text": "\u{0001}".repeat(64)},
            {"cursor": 1, "stream": "stderr", "text": "\u{0001}".repeat(64)},
        ],
        "exit_code": null,
        "terminal_detail": null,
    });
    let received_bytes = serde_json::to_vec(&original).unwrap().len();
    let paging_budget = received_bytes - 1;
    let mut paged = original.clone();
    paged["chunks"] = serde_json::json!([original["chunks"][0].clone()]);
    paged["next_cursor"] = serde_json::json!(1);
    paged["output_pending"] = serde_json::json!(true);
    paged["output_budget"] = serde_json::json!({
        "max_output_bytes": paging_budget,
        "received_bytes": received_bytes,
        "deferred_chunks": 1,
        "omitted_chunks": 0,
    });
    let mut omitted = paged.clone();
    omitted["chunks"] = serde_json::json!([]);
    omitted["output_budget"]["omitted_chunks"] = serde_json::json!(1);
    // Measure a control-only receipt budget, too small for either escaped chunk.
    let control_budget = serde_json::to_vec(&omitted).unwrap().len();
    omitted["output_budget"]["max_output_bytes"] = serde_json::json!(control_budget);

    for (name, max_output_bytes, expected) in [
        ("within budget", received_bytes, original.clone()),
        ("paged", paging_budget, paged),
        ("indivisible chunk", control_budget, omitted),
    ] {
        let bounded = limit_process_data(render_snapshot(input.clone()), max_output_bytes)
            .unwrap()
            .limit_data(max_output_bytes)
            .unwrap();
        assert_eq!(bounded.text(), format_snapshot(&input), "{name}");
        let actual = serde_json::to_value(bounded.data().unwrap()).unwrap();
        assert_eq!(actual, expected, "{name}");
        assert!(serde_json::to_vec(&actual).unwrap().len() <= max_output_bytes);
        // Manager polls filter retained chunks by cursor, without consuming them.
        let cursor = actual["next_cursor"].as_u64().unwrap();
        let reachable = input
            .chunks
            .iter()
            .filter(|chunk| chunk.cursor >= cursor)
            .cloned()
            .collect::<Vec<_>>();
        let expected_remainder = if name == "within budget" {
            vec![]
        } else {
            vec![input.chunks[1].clone()]
        };
        assert_eq!(reachable, expected_remainder, "{name}");
    }
}

// Covers: JSON page boundaries include escaping, commas, boolean lengths and
// decimal-width transitions in cursors and deferred counts.
// Owner: process script-output budgeting; the two-chunk test misses width changes.
#[test]
fn process_data_budget_matches_serialized_page_sizes() {
    let mut input = snapshot();
    input.chunks = (98..110)
        .map(|cursor| Chunk {
            cursor,
            stream: Stream::Stdout,
            text: "\"\\\n\u{0001}🦀".repeat(4),
        })
        .collect();
    input.next_cursor = 110;
    input.available_cursor = 110;
    let original = render_snapshot(input.clone());
    let received_bytes = serialized_bytes(original.data().unwrap()).unwrap();
    for max_output_bytes in 0..=received_bytes {
        let mut expected = original.data().unwrap().clone();
        if received_bytes > max_output_bytes {
            let ProcessOutput::Snapshot {
                snapshot,
                output_budget,
            } = &mut expected
            else {
                unreachable!()
            };
            *output_budget = Some(OutputBudget {
                max_output_bytes,
                received_bytes,
                deferred_chunks: 0,
                omitted_chunks: 0,
            });
            // Independent oracle: serialize each complete candidate page.
            loop {
                if serialized_bytes(&ProcessOutput::Snapshot {
                    snapshot: snapshot.clone(),
                    output_budget: output_budget.clone(),
                })
                .unwrap()
                    <= max_output_bytes
                {
                    break;
                }
                let Some(chunk) = snapshot.chunks.pop() else {
                    break;
                };
                let budget = output_budget.as_mut().unwrap();
                if snapshot.chunks.is_empty() {
                    snapshot.next_cursor = chunk.cursor + 1;
                    snapshot.output_pending = snapshot.next_cursor < snapshot.available_cursor;
                    budget.omitted_chunks += 1;
                } else {
                    snapshot.next_cursor = chunk.cursor;
                    snapshot.output_pending = true;
                    budget.deferred_chunks += 1;
                }
            }
        }
        let actual = limit_process_data(render_snapshot(input.clone()), max_output_bytes).unwrap();
        assert_eq!(
            serde_json::to_value(actual.data().unwrap()).unwrap(),
            serde_json::to_value(expected).unwrap(),
            "budget={max_output_bytes}"
        );
    }
}

// Covers: command newlines stay in one header line and cannot spoof exit
// Owner: process output
#[test]
fn snapshot_text_escapes_multiline_command() {
    let mut snapshot = snapshot();
    snapshot.command = "echo ok\nexit: 9".into();
    snapshot.chunks.clear();
    let text = format_snapshot(&snapshot);
    assert_eq!(
        text,
        "process_id: proc-1\ncommand: echo ok\\nexit: 9\nstate: running\nnext: 2"
    );
    assert_eq!(decode_header_value("echo ok\\nexit: 9"), "echo ok\nexit: 9");
}
