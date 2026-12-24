use pretty_assertions::assert_eq;
use rho_protocol::McpSeenOutcome;

use super::*;
use crate::tools::mcp::config::{McpSamplingPolicy, McpToolFilter, McpTransport};

fn server() -> McpServerConfig {
    McpServerConfig {
        enabled: true,
        tools: McpToolFilter::default(),
        log_level: None,
        sampling: McpSamplingPolicy::Deny,
        transport: McpTransport::Stdio {
            command: "fs-server".into(),
            args: Vec::new(),
            cwd: None,
            env: Default::default(),
            env_from_env: Default::default(),
            env_from_secret: Vec::new(),
        },
        filesystem: None,
    }
}

fn connected(tool_count: u64) -> McpSeenOutcome {
    McpSeenOutcome::Connected { tool_count }
}

/// One step two overlapping starts of `fs` take, `a` and `b`.
#[derive(Clone, Copy)]
enum Step {
    Begin(usize),
    End(usize),
    /// Records the start with this outcome.
    Record(usize, u64),
    /// A secret of `fs` is stored or deleted.
    Forget,
}

// Covers: a start's record, which lands only once its session's whole batch
// settled, never replaces what is known now: one that began before a
// secret write records nothing, while one begun after it does; and of two
// overlapping starts, from two sessions, the one that ended last is kept,
// whichever batch records first.
// Owner: MCP server sightings.
#[test]
fn a_late_record_never_replaces_a_newer_start_or_a_secret_change() {
    use Step::*;
    let cases = [
        (
            "secret stored while a start ran",
            vec![Begin(0), Forget, End(0), Record(0, 1)],
            None,
        ),
        (
            "secret stored before the start",
            vec![Forget, Begin(0), End(0), Record(0, 1)],
            Some(connected(1)),
        ),
        (
            "secret stored after the start ended, before its batch recorded",
            vec![Begin(0), End(0), Forget, Record(0, 1)],
            None,
        ),
        (
            "the later end records first",
            vec![
                Begin(0),
                Begin(1),
                End(0),
                End(1),
                Record(1, 2),
                Record(0, 1),
            ],
            Some(connected(2)),
        ),
        (
            "the later end records last",
            vec![
                Begin(0),
                Begin(1),
                End(0),
                End(1),
                Record(0, 1),
                Record(1, 2),
            ],
            Some(connected(2)),
        ),
    ];
    for (name, steps, expected) in cases {
        let book = McpSightings::default();
        let mut begun = [None, None];
        let mut ended = [None, None];
        for step in steps {
            match step {
                Begin(start) => begun[start] = Some(book.begin("fs")),
                End(start) => ended[start] = Some(book.end(begun[start].take().unwrap())),
                Record(start, tools) => book.record(
                    "fs",
                    &server(),
                    connected(tools),
                    ended[start].take().unwrap(),
                ),
                Forget => book.forget("fs"),
            }
        }
        let seen = book.seen("fs", &server()).map(|seen| seen.outcome);
        assert_eq!(seen, expected, "{name}");
    }
}
