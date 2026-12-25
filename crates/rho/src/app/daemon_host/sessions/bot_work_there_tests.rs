use pretty_assertions::assert_eq;
use rho_protocol::{AnswerStop, JobState, TurnOutcome};
use serde_json::json;

use super::*;

// Covers: work on a linked machine that is told as finished though its Rho
// ended in the middle, or as over while it waits for a person there
// Owner: pure unit
#[test]
fn only_work_that_ran_to_its_end_has_an_answer() {
    use JobState::{Completed, Idle, Interrupted, Running, WaitingForInput};
    let answer = || TurnOutcome::Answered {
        text: "All green.".to_owned(),
        stop: AnswerStop::EndTurn,
    };
    let question = json!([{"id": 0, "ask": {"kind": "question", "title": "", "questions": []}}]);
    let no = json!([]);
    let over = Looked::Over;
    let green = || over(Some("All green.".to_owned()));
    for (state, done, outcome, inputs, went_on_after, seen) in [
        (Running, false, None, &no, None, Looked::Goes),
        (Idle, false, None, &no, None, Looked::Goes),
        (Completed, true, Some(answer()), &no, None, green()),
        // It asks a person, in its turn or from what runs beside it.
        (WaitingForInput, true, None, &question, None, Looked::Goes),
        (
            Completed,
            true,
            Some(answer()),
            &question,
            None,
            Looked::Goes,
        ),
        // Something of it runs on, then a turn takes that in.
        (
            Completed,
            false,
            Some(answer()),
            &no,
            None,
            Looked::GoesOnAfter("t1".to_owned()),
        ),
        (
            Completed,
            false,
            Some(answer()),
            &no,
            Some("t1"),
            Looked::Goes,
        ),
        (Completed, true, Some(answer()), &no, Some("t0"), green()),
        // That Rho ended before one could.
        (Completed, true, Some(answer()), &no, Some("t1"), over(None)),
        (Interrupted, true, None, &no, None, over(None)),
        (
            JobState::Cancelled,
            true,
            Some(TurnOutcome::Cancelled),
            &no,
            None,
            over(None),
        ),
    ] {
        let at: WaitResult = serde_json::from_value(json!({
            "session": "s",
            "state": state,
            "done": done,
            "outcome": outcome,
            "turn": "t1",
            "inputs": inputs,
        }))
        .unwrap();
        assert_eq!(judged(&at, went_on_after), seen, "{at:?} {went_on_after:?}");
    }
}
