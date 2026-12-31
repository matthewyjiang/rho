use pretty_assertions::assert_eq;
use rho_protocol::{
    AgentRuntime, CompactionCounts, CompactionId, CompactionStatus, CompactionTrigger,
    ContextHandoff, HandoffSide, ModelRef,
};

use super::DaemonCompactions;
use crate::tui::{
    daemon_events::DaemonView,
    handoff_display::{HandoffUiEnd, HandoffUiOutcome},
};
use rho_sessions::presentation::compaction::{CompactionDisplayFacts, CompactionUiOutcome};

/// What a session sends the mapper: a compaction's status, `replayed` or
/// live, a `handoff` event, the turn's prompt, or the turn's end.
enum Step {
    Status(&'static str, CompactionStatus, bool),
    Handoff(&'static str, ContextHandoff),
    Prompt(&'static str),
    TurnEnded,
}

fn side(model: &str) -> HandoffSide {
    HandoffSide::new(
        AgentRuntime::Rho,
        Some(ModelRef {
            provider: "openai".into(),
            model: model.into(),
        }),
    )
}

fn started(trigger: CompactionTrigger) -> CompactionStatus {
    CompactionStatus::Started {
        trigger: Some(trigger),
    }
}

fn counts() -> CompactionCounts {
    CompactionCounts {
        previous_messages: 12,
        current_messages: 3,
        previous_tokens: 9_000,
        current_tokens: 1_000,
        cost_usd_micros: None,
    }
}

fn ended(handoff: ContextHandoff, outcome: HandoffUiOutcome, replayed: bool) -> DaemonView {
    DaemonView::HandoffEnded {
        end: HandoffUiEnd {
            handoff: Box::new(handoff),
            outcome,
        },
        replayed,
    }
}

// Covers: a handoff's card opens once, on the first `handoff` event of the
// compaction under way, and closes as a handoff with the latest event's
// summary, live or replayed; only a handoff a `/handoff` prompt starts is
// its turn's command, which a turn's end forgets, and not one that merely
// keeps the model; a handoff never leaks into the next compaction.
// Owner: pure daemon compaction mapper
#[test]
fn a_handoff_opens_on_its_first_event_and_ends_with_its_latest() {
    let switch = ContextHandoff::new(side("gpt-a"), side("gpt-b"));
    let summarized = switch.clone().with_summary("the summary");
    let restart = ContextHandoff::new(side("gpt-a"), side("gpt-a"));
    let facts = CompactionDisplayFacts::from_wire(counts());
    let cases = [
        (
            "a live switch: the event sent again with the summary opens nothing",
            vec![
                Step::Status("c1", started(CompactionTrigger::Handoff), false),
                Step::Handoff("c1", switch.clone()),
                Step::Handoff("c1", summarized.clone()),
                Step::Status(
                    "c1",
                    CompactionStatus::Completed { counts: counts() },
                    false,
                ),
            ],
            vec![
                DaemonView::HandoffStarted {
                    handoff: Box::new(switch.clone()),
                    command: false,
                },
                ended(
                    summarized.clone(),
                    HandoffUiOutcome::HandedOff(facts),
                    false,
                ),
            ],
        ),
        (
            "a replayed handoff: its event, then its completion, with no start",
            vec![
                Step::Handoff("c1", summarized.clone()),
                Step::Status("c1", CompactionStatus::Completed { counts: counts() }, true),
            ],
            vec![ended(
                summarized.clone(),
                HandoffUiOutcome::HandedOff(facts),
                true,
            )],
        ),
        (
            "a failed /handoff, then a /compact",
            vec![
                Step::Prompt("/handoff keep the plan"),
                Step::Status("c1", started(CompactionTrigger::Handoff), false),
                Step::Handoff("c1", restart.clone()),
                Step::Status(
                    "c1",
                    CompactionStatus::Failed {
                        error: "rate limited".into(),
                    },
                    false,
                ),
                Step::Status("c2", started(CompactionTrigger::Command), false),
                Step::Status("c2", CompactionStatus::Cancelled, false),
            ],
            vec![
                DaemonView::HandoffStarted {
                    handoff: Box::new(restart.clone()),
                    command: true,
                },
                ended(
                    restart.clone(),
                    HandoffUiOutcome::Failed {
                        detail: "rate limited".into(),
                    },
                    false,
                ),
                DaemonView::CompactionStarted { command: true },
                DaemonView::CompactionEnded {
                    outcome: CompactionUiOutcome::Cancelled,
                    replayed: false,
                },
            ],
        ),
        (
            "a handoff before a prompt's turn, after a /handoff turn ended",
            vec![
                Step::Prompt("/handoff"),
                Step::TurnEnded,
                Step::Status("c1", started(CompactionTrigger::Handoff), false),
                Step::Handoff("c1", restart.clone()),
            ],
            vec![DaemonView::HandoffStarted {
                handoff: Box::new(restart.clone()),
                command: false,
            }],
        ),
    ];
    for (name, steps, expected) in cases {
        let mut compactions = DaemonCompactions::default();
        let views: Vec<_> = steps
            .into_iter()
            .flat_map(|step| match step {
                Step::Status(id, status, replayed) => {
                    compactions.status(CompactionId::new(id), status, replayed)
                }
                Step::Handoff(id, handoff) => compactions.handoff(CompactionId::new(id), handoff),
                Step::Prompt(text) => {
                    compactions.prompted(text);
                    Vec::new()
                }
                Step::TurnEnded => {
                    compactions.turn_ended();
                    Vec::new()
                }
            })
            .collect();
        assert_eq!(views, expected, "{name}");
    }
}
