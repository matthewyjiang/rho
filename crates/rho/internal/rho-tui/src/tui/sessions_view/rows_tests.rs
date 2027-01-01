use std::collections::{HashMap, HashSet};

use pretty_assertions::assert_eq;
use rho_protocol::{JobState, JobSummary};

use super::super::{
    nodes::{nodes, tests::job, Node, Sources},
    Scope,
};
use super::rows;

fn joined(jobs: &[JobSummary]) -> Vec<Node> {
    nodes(&Sources {
        jobs,
        saved: &[],
        scope: &Scope::All,
        pull_requests: &HashMap::new(),
        followed: None,
    })
}

/// What it shows, the sessions, those unfolded, the filter, and the rows.
type Case<'a> = (
    &'a str,
    &'a [JobSummary],
    &'a [&'a str],
    &'a str,
    &'a [&'a str],
);

/// The rows as drawn: nesting, state, title, and how many are under it.
fn shown(jobs: &[JobSummary], unfolded: &[&str], filter: &str, kept: Option<&str>) -> Vec<String> {
    let nodes = joined(jobs);
    let unfolded: HashSet<String> = unfolded.iter().map(|key| (*key).to_owned()).collect();
    rows(&nodes, &unfolded, filter, kept)
        .iter()
        .map(|row| {
            let node = &nodes[row.node];
            let end = if row.last { "└" } else { "├" };
            let nesting = match row.depth {
                0 => String::new(),
                depth => format!("{}{end} ", "  ".repeat(depth - 1)),
            };
            format!(
                "{nesting}{}|{}|{}",
                node.state.label(),
                node.title,
                row.children
            )
        })
        .collect()
}

// Covers: sessions list by section, then newest first; what a session started
// is folded under it and says nothing when it ends, but one that needs the
// person shows, and brings its family to the top; the filter shows a match
// inside a fold with the row it hangs under, a child that failed by that
// word; and two sessions that name each
// other as their starter still show.
// Owner: the list's order, pure
#[test]
fn rows_go_by_state_and_fold_by_family() {
    let family = [
        job("rest", None, JobState::Cancelled, 90),
        job("older", None, JobState::Running, 10),
        job("newer", None, JobState::Running, 20),
        job("lead", None, JobState::Running, 5),
        job("helper", Some("lead"), JobState::Completed, 30),
        job("asker", Some("helper"), JobState::WaitingForInput, 6),
        job("failed", None, JobState::Failed, 1),
        job("done", None, JobState::Completed, 1),
    ];
    let quiet = [
        job("lead", None, JobState::Running, 5),
        job("one", Some("lead"), JobState::Running, 7),
        job("two", Some("lead"), JobState::Completed, 8),
        job("other", None, JobState::Queued, 9),
    ];
    let cycle = [
        job("a", Some("b"), JobState::Running, 2),
        job("b", Some("a"), JobState::Running, 1),
    ];
    let failed = [
        job("lead", None, JobState::Running, 5),
        job("helper", Some("lead"), JobState::Failed, 7),
    ];
    let cases: [Case<'_>; 7] = [
        (
            "an ask leads",
            &family,
            &[],
            "",
            &[
                "working|lead|2",
                "└ needs you|asker|0",
                "working|newer|0",
                "working|older|0",
                "|rest|0",
                "failed|failed|0",
                "done|done|0",
            ],
        ),
        (
            "folded",
            &quiet,
            &[],
            "",
            &["working|lead|2", "queued|other|0"],
        ),
        (
            "unfolded",
            &quiet,
            &["lead"],
            "",
            &[
                "working|lead|2",
                "├ working|one|0",
                "└ |two|0",
                "queued|other|0",
            ],
        ),
        (
            "found in a fold",
            &quiet,
            &[],
            "TWO parcel",
            &["working|lead|2", "└ |two|0"],
        ),
        (
            "a child that failed",
            &failed,
            &[],
            "failed",
            &["working|lead|1", "└ |helper|0"],
        ),
        ("not found", &quiet, &[], "three", &[]),
        ("a cycle", &cycle, &[], "", &["working|a|0", "working|b|0"]),
    ];
    for (case, jobs, unfolded, filter, expected) in cases {
        assert_eq!(
            shown(jobs, unfolded, filter, /*kept*/ None),
            expected,
            "{case}"
        );
    }
}

// Covers: the row that letters act on stays, though it was answered and so
// would fold away or no longer match the filter, and another ask would take
// its place under the next `y`.
// Owner: the list's order, pure
#[test]
fn the_kept_row_stays_when_its_ask_is_answered() {
    let jobs = [
        job("lead", None, JobState::Running, 5),
        job("answered", Some("lead"), JobState::Running, 7),
        job("asking", Some("lead"), JobState::WaitingForInput, 8),
    ];
    assert_eq!(
        shown(&jobs, &[], "needs", Some("answered")),
        [
            "working|lead|2",
            "├ needs you|asking|0",
            "└ working|answered|0",
        ]
    );
}

#[test]
fn filtering_channels_keeps_the_bot_and_pending_asks() {
    use super::super::nodes::Talk;
    let mut nodes = joined(&[
        job("bot", None, JobState::Completed, 1),
        job("support", Some("bot"), JobState::Completed, 2),
        job("general", Some("bot"), JobState::Completed, 3),
        job("deploy", Some("bot"), JobState::WaitingForInput, 4),
    ]);
    for node in &mut nodes {
        node.talk = Some(if node.parent.is_some() {
            Talk::Channel
        } else {
            Talk::Chat
        });
    }
    for (filter, expected) in [
        ("bot", &["bot", "deploy"][..]),
        ("support", &["bot", "deploy", "support"][..]),
    ] {
        let shown = rows(&nodes, &HashSet::new(), filter, /*kept*/ None)
            .into_iter()
            .map(|row| nodes[row.node].title.as_str())
            .collect::<Vec<_>>();
        assert_eq!(shown, expected, "{filter}");
    }
}
