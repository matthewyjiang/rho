use pretty_assertions::assert_eq;
use rho_protocol::TurnId;

use super::*;

fn call(id: &str, title: Option<&str>, status: ToolStatus) -> SessionEvent {
    SessionEvent::ToolCall(Box::new(ToolCallUpdate {
        id: ToolCallId::new(id),
        title: title.map(str::to_owned),
        kind: None,
        status: Some(status),
        raw_input: None,
        content: None,
        locations: None,
        display: None,
    }))
}

fn ended(stop: AnswerStop) -> SessionEvent {
    SessionEvent::TurnEnded {
        turn: TurnId::new("t"),
        outcome: TurnOutcome::Answered {
            text: "text".into(),
            stop,
        },
    }
}

// Covers: a silent turn that says nothing of it, one that sent a message or
// ran a command noted as silent, or a message of the turn before that counts
// Owner: tui daemon session events
#[test]
fn only_a_turn_that_sent_nothing_ends_unsent() {
    let past = || SessionEvent::PastTurnEnd {
        end: PastEnd::Answered,
        duration_ms: None,
        error: None,
    };
    let steps = [
        (ended(AnswerStop::EndTurn), true),
        (call("1", Some("bash"), ToolStatus::Completed), false),
        (call("2", Some(TOOL_NAME), ToolStatus::Failed), false),
        (ended(AnswerStop::EndTurn), true),
        (call("3", Some(TOOL_NAME), ToolStatus::InProgress), false),
        (call("3", None, ToolStatus::Completed), false),
        (past(), false),
        (past(), true),
        (ended(AnswerStop::Command), false),
    ];
    let mut turns = UnsentAnswer::default();
    for (at, (event, unsent)) in steps.into_iter().enumerate() {
        assert_eq!(turns.ends_unsent(&event), unsent, "step {at}");
    }
}
