use std::time::Duration;

use pretty_assertions::assert_eq;

use super::*;
use crate::tui::app_state::TurnUi;

// Covers: rail rows keep identity · activity  elapsed when they fit, use the
// pane width instead of a 52-col clamp, drop activity before chopping
// identity, and stay within the pane on narrow hover trailing.
// Owner: pure layout
#[test]
fn rail_row_layout_assembles_columns() {
    let row_style = Theme::activity_rail();
    struct Case {
        name: &'static str,
        identity: &'static [&'static str],
        activity: &'static str,
        trailing: &'static str,
        width: usize,
        identity_intact: bool,
        activity_shown: bool,
        trailing_intact: bool,
    }
    let cases = [
        Case {
            name: "columns pack when they fit",
            identity: &["sleep", " ", "aaaaaaaa"],
            activity: "running",
            trailing: "4s",
            width: 80,
            identity_intact: true,
            activity_shown: true,
            trailing_intact: true,
        },
        Case {
            name: "long identity uses the pane width",
            identity: &[
                "◉ ",
                "explorer",
                "  ",
                "TUI Redundancy and Simplification Audit",
            ],
            activity: "read",
            trailing: "12s",
            width: 80,
            identity_intact: true,
            activity_shown: true,
            trailing_intact: true,
        },
        Case {
            name: "narrow row drops activity and keeps elapsed",
            identity: &["very-long-command"],
            activity: "running",
            trailing: "12s",
            width: 18,
            identity_intact: false,
            activity_shown: false,
            trailing_intact: true,
        },
        Case {
            name: "narrow hover trailing stays within the pane",
            identity: &["explorer"],
            activity: "read",
            trailing: "attach · 4s",
            width: 10,
            identity_intact: false,
            activity_shown: false,
            trailing_intact: false,
        },
    ];
    for case in cases {
        let line = RailRow {
            connector: tree_connector(true),
            identity: case
                .identity
                .iter()
                .map(|text| Span::styled(*text, row_style))
                .collect(),
            activity: case.activity.into(),
            activity_style: Theme::text(),
            trailing: case.trailing.into(),
            trailing_style: Theme::dim(),
            row_style,
        }
        .into_line(case.width);
        let texts: Vec<&str> = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        let full: String = texts.concat();
        assert!(
            display_width(&full) <= case.width,
            "{}: {full:?} is {} cells",
            case.name,
            display_width(&full)
        );
        assert_eq!(
            (
                full.contains(&case.identity.concat()),
                texts.contains(&case.activity),
                full.trim_end().ends_with(case.trailing),
            ),
            (
                case.identity_intact,
                case.activity_shown,
                case.trailing_intact
            ),
            "{}: {full:?}",
            case.name
        );
    }
}

// Covers: the jump chip degrades full -> compact -> bare shortcut as width
// shrinks, for every attention state.
// Owner: pure unit (chip width degradation)
#[test]
fn jump_to_bottom_text_degrades_by_width() {
    let binding = "ctrl+e";
    let shortcut = format!("↓ {binding}");
    for state in [
        JumpChipState::Neutral,
        JumpChipState::ResponseReady,
        JumpChipState::ApprovalNeeded,
        JumpChipState::InputNeeded,
    ] {
        let (full_action, compact_action) = state.labels();
        let full = format!("↓ {full_action}  {binding}");
        let compact = format!("↓ {compact_action} {binding}");
        for (rung, width, expected) in [
            ("full", display_width(&full), &full),
            ("compact", display_width(&full) - 1, &compact),
            ("shortcut", display_width(&compact) - 1, &shortcut),
        ] {
            assert_eq!(
                &jump_to_bottom_text(width, Some(binding), false, state),
                expected,
                "{state:?} {rung}"
            );
        }
    }
}

fn responding_parent() -> (ActivityPhase, Option<PendingRetry>, RunningCalls) {
    (ActivityPhase::Responding, None, RunningCalls::default())
}

/// The key that lists the background work.
const HINT: Option<&str> = Some("Alt+J");

/// `working` agents beside `process_count` processes.
fn counts(working: usize, process_count: usize) -> BackgroundCounts {
    BackgroundCounts {
        agents: AgentCounts {
            working,
            ..AgentCounts::default()
        },
        process_count,
        workflow_count: 0,
    }
}

// Covers: idle with no background work must not keep an activity rail;
// parent vs background vs finished-only choose distinct variants.
// Owner: pure unit (status construction)
#[test]
fn from_parent_and_background_selects_variant() {
    let parent = Some(responding_parent());
    let (phase, retry, calls) = responding_parent();
    assert_eq!(
        ActivityStatus::from_parent_and_background(None, counts(0, 0), false),
        None
    );
    assert_eq!(
        ActivityStatus::from_parent_and_background(None, counts(0, 0), true),
        Some(ActivityStatus::FinishedRowsOnly)
    );
    let cases = [
        (
            parent,
            counts(0, 0),
            ActivityStatus::Parent {
                phase,
                retry,
                calls,
                background: counts(0, 0),
            },
        ),
        (
            parent,
            counts(2, 0),
            ActivityStatus::Parent {
                phase,
                retry,
                calls,
                background: counts(2, 0),
            },
        ),
        (
            parent,
            counts(0, 1),
            ActivityStatus::Parent {
                phase,
                retry,
                calls,
                background: counts(0, 1),
            },
        ),
        (
            parent,
            counts(2, 1),
            ActivityStatus::Parent {
                phase,
                retry,
                calls,
                background: counts(2, 1),
            },
        ),
        (None, counts(1, 0), ActivityStatus::Background(counts(1, 0))),
        (None, counts(0, 3), ActivityStatus::Background(counts(0, 3))),
        (None, counts(2, 1), ActivityStatus::Background(counts(2, 1))),
        (
            None,
            BackgroundCounts {
                workflow_count: 1,
                ..Default::default()
            },
            ActivityStatus::Background(BackgroundCounts {
                workflow_count: 1,
                ..Default::default()
            }),
        ),
    ];
    for (parent, background, expected) in cases {
        assert_eq!(
            ActivityStatus::from_parent_and_background(parent, background, false),
            Some(expected),
        );
    }
}

// Covers: a narrowing line drops the key hint first, then the turn's time,
// before the status degrades, and hints at the key only beside background
// work.
// Owner: pure unit (activity label assembly)
#[test]
fn activity_label_drops_the_hint_then_elapsed() {
    let elapsed = Some(Duration::from_secs(15));
    let status = |processes| ActivityStatus::Parent {
        phase: ActivityPhase::Responding,
        retry: None,
        calls: RunningCalls::default(),
        background: counts(0, processes),
    };
    let cases = [
        (status(1), "⠙ writing  ·  1 process · 15.0s · Alt+J"),
        (status(0), "⠙ writing · 15.0s"),
    ];
    for (status, full) in cases {
        let widest = activity_status_labels(status).remove(0);
        assert_eq!(activity_label(80, status, elapsed, HINT), full);
        assert_eq!(
            activity_label(display_width(&widest), status, elapsed, HINT),
            widest
        );
    }
    let full = "⠙ writing  ·  1 process · 15.0s · Alt+J";
    assert_eq!(
        activity_label(display_width(full) - 1, status(1), elapsed, HINT),
        "⠙ writing  ·  1 process · 15.0s"
    );
}

// Covers: with no turn under way the line shows no time, since the clock is
// not that of the work it counts, and no spinner once only finished rows
// are left.
// Owner: pure unit (activity label assembly)
#[test]
fn the_line_is_timed_and_spins_only_for_what_runs() {
    let elapsed = Some(Duration::from_secs(15));
    assert_eq!(
        [
            ActivityStatus::Background(counts(0, 1)),
            ActivityStatus::FinishedRowsOnly,
        ]
        .map(|status| activity_label(80, status, elapsed, HINT)),
        ["⠙ 1 process running · Alt+J", ""]
    );
}

// Covers: every status ladder shrinks strictly rung by rung and bottoms out at
// the bare spinner, so narrow panes always find a fitting label.
// Owner: pure unit (activity label assembly)
#[test]
fn activity_status_labels_shrink_to_bare_spinner() {
    let spinner = LoadingSpinner::FRAMES[0];
    let cases = [
        (
            ActivityStatus::Parent {
                phase: ActivityPhase::RunningTool,
                retry: None,
                calls: RunningCalls::default(),
                background: counts(2, 1),
            },
            4,
        ),
        (
            ActivityStatus::Parent {
                phase: ActivityPhase::RunningTool,
                retry: None,
                calls: RunningCalls::default(),
                background: counts(0, 3),
            },
            4,
        ),
        (ActivityStatus::Background(counts(1, 0)), 4),
        (ActivityStatus::Background(counts(0, 1)), 4),
        (ActivityStatus::Background(counts(2, 1)), 3),
        (
            ActivityStatus::Background(BackgroundCounts {
                workflow_count: 1,
                ..Default::default()
            }),
            4,
        ),
        (
            ActivityStatus::Background(BackgroundCounts {
                workflow_count: 1,
                ..counts(2, 1)
            }),
            3,
        ),
    ];
    for (status, rungs) in cases {
        let labels = activity_status_labels(status);
        assert_eq!(labels.len(), rungs, "{status:?}: {labels:?}");
        assert!(
            labels
                .windows(2)
                .all(|pair| display_width(&pair[1]) < display_width(&pair[0])),
            "{status:?}: {labels:?}"
        );
        assert_eq!(
            labels.last().map(String::as_str),
            Some(spinner),
            "{status:?}"
        );
    }
}

// Covers: agents that wait are told apart from those that work, and on a
// narrow line the ones that need an answer outlast every other count.
// Owner: pure unit (activity label assembly)
#[test]
fn waiting_agents_are_not_counted_as_working() {
    let mixed = BackgroundCounts {
        agents: AgentCounts {
            needs_input: 1,
            working: 2,
            asks_session: 1,
            queued: 1,
        },
        process_count: 1,
        workflow_count: 0,
    };
    let only = |agents| BackgroundCounts {
        agents,
        ..BackgroundCounts::default()
    };
    let queued = only(AgentCounts {
        queued: 2,
        ..AgentCounts::default()
    });
    let asking = only(AgentCounts {
        needs_input: 2,
        ..AgentCounts::default()
    });
    let parent = ActivityStatus::Parent {
        phase: ActivityPhase::Thinking,
        retry: None,
        calls: RunningCalls::default(),
        background: mixed,
    };
    for (status, expected) in [
        (
            ActivityStatus::Background(mixed),
            &[
                "⠙ 1 needs input · 2 agents working · 1 asks a session · 1 queued · 1 process",
                "⠙ 1 needs input",
                "⠙",
            ][..],
        ),
        (
            parent,
            &[
                "⠙ thinking  ·  1 needs input · 2 agents working · 1 asks a session · 1 queued · 1 process",
                "⠙ thinking · 1 needs input",
                "⠙ 1 needs input",
                "⠙",
            ],
        ),
        (
            ActivityStatus::Background(queued),
            &["⠙ 2 agents queued", "⠙ 2", "⠙"],
        ),
        (
            ActivityStatus::Background(asking),
            &["⠙ 2 need input", "⠙"],
        ),
    ] {
        assert_eq!(activity_status_labels(status), expected);
    }
}

// Covers: rail overflow keeps live rows, then finished failures, in original order.
// Owner: pure unit (rail row selection)
#[test]
fn select_capped_rail_rows_prioritizes_live_then_failures() {
    #[derive(Debug, PartialEq, Eq)]
    struct Row {
        id: &'static str,
        live: bool,
        fail: bool,
    }
    let rows = [
        Row {
            id: "ok-finished",
            live: false,
            fail: false,
        },
        Row {
            id: "live-a",
            live: true,
            fail: false,
        },
        Row {
            id: "fail-finished",
            live: false,
            fail: true,
        },
        Row {
            id: "live-b",
            live: true,
            fail: false,
        },
    ];
    let (indices, hidden) = select_capped_rail_rows(&rows, 8, |row| row.live, |row| row.fail);
    assert_eq!(indices, [1]);
    assert_eq!(hidden, Some(3));
    assert_eq!(rows[indices[0]].id, "live-a");

    let finished = [
        Row {
            id: "ok",
            live: false,
            fail: false,
        },
        Row {
            id: "fail",
            live: false,
            fail: true,
        },
        Row {
            id: "ok-2",
            live: false,
            fail: false,
        },
    ];
    let (indices, hidden) = select_capped_rail_rows(&finished, 8, |row| row.live, |row| row.fail);
    assert_eq!(indices, [1]);
    assert_eq!(hidden, Some(2));
}

// Covers: the rail counts a retry's wait down to the retry, in whole seconds
// that end at 1s, and names none once the wait is over or when the daemon
// named none.
// Owner: pure unit (a countdown no PTY can hold still)
#[test]
fn a_retry_counts_its_wait_down() {
    let now = Instant::now();
    let after = |millis| now + Duration::from_millis(millis);
    let wait = Some(Duration::from_secs(72));
    let cases = [
        (
            ProviderErrorKind::RateLimit,
            wait,
            now,
            "rate limited · retrying in 1m 12s",
        ),
        (
            ProviderErrorKind::Other,
            wait,
            after(60_500),
            "retrying in 12s",
        ),
        (
            ProviderErrorKind::Other,
            wait,
            after(71_900),
            "retrying in 1s",
        ),
        (
            ProviderErrorKind::Other,
            wait,
            after(72_000),
            "retrying provider response",
        ),
        (
            ProviderErrorKind::RateLimit,
            None,
            now,
            "rate limited · retrying",
        ),
    ];
    for (kind, wait, at, expected) in cases {
        let mut turn = TurnUi::default();
        turn.set_activity_phase(ActivityPhase::RetryingProvider);
        let reason = ProviderStreamResetReason::RetryableFailure {
            kind,
            retry_after: None,
        };
        turn.set_provider_retry(ProviderRetryHint { reason, wait }, now);
        assert_eq!(
            phase_label(
                turn.activity_phase(),
                turn.provider_retry_at(at),
                RunningCalls::default(),
            ),
            expected
        );
    }
}
