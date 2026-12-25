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
    let over = |answer: Option<String>| Looked::Over(answer.into());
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
            Looked::GoesOnAfter("t1".to_owned()),
        ),
        (
            Completed,
            true,
            Some(answer()),
            &question,
            Some("t1"),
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
        (
            Completed,
            true,
            Some(answer()),
            &no,
            Some("t1"),
            Looked::Unsure(WorkEnd::Stopped),
        ),
        (
            Interrupted,
            true,
            None,
            &no,
            None,
            Looked::Unsure(WorkEnd::Stopped),
        ),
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
        let is_answer = seen == green();
        let went_on = judged(&at, /*went_on*/ true, went_on_after);
        assert_eq!(went_on, seen, "{at:?}");
        // Something may have run on after that turn, and been cut off unseen.
        let unseen = match is_answer {
            true => Looked::Unsure(WorkEnd::Answered("All green.".to_owned())),
            false => seen,
        };
        let missed = judged(&at, /*went_on*/ false, went_on_after);
        assert_eq!(missed, unseen, "{at:?}");
    }
}

// Covers: an answer that was there at the first look already told as none, as
// the next look goes on past it
// Owner: pure unit
#[test]
fn an_end_it_is_not_sure_of_is_read_again() {
    // As a session is attached to: what is past the cursor has no outcome.
    let look = |stream: &str, after: Option<&str>| {
        let outcome = after.is_none().then(|| TurnOutcome::Answered {
            text: "All green.".to_owned(),
            stop: AnswerStop::EndTurn,
        });
        let at = json!({
            "session": "s",
            "state": JobState::Completed,
            "done": true,
            "outcome": outcome,
            "turn": "t1",
            "inputs": [],
            "cursor": format!("{stream}:9"),
        });
        Look {
            at: serde_json::from_value(at).unwrap(),
            person_wrote: false,
            stream: StreamId::new(stream),
        }
    };
    let answer = || WorkEnd::Answered("All green.".to_owned());
    let mut last = LastLook::default();
    let mut seen = Vec::new();
    // Each stream of a session that isn't loaded there is a new one.
    for stream in ["a", "b", "b"] {
        let look = look(stream, last.cursor.as_deref());
        seen.push(last.then(look, /*went_on_after*/ None));
    }
    let unsure = || Looked::Unsure(answer());
    assert_eq!(seen, [unsure(), unsure(), Looked::Over(answer())]);
}

// Covers: work told as over before that machine's Rho could wake it, as the
// time it was away counted, or never
// Owner: pure unit
#[test]
fn an_end_counts_once_it_stayed_so_with_that_machine_there() {
    let unsure = || Some(Looked::Unsure(WorkEnd::Stopped));
    let start = Instant::now();
    let mut held = Unsure::default();
    let mut at = |minutes: u32, looked| {
        let now = start + UNLOAD_IDLE_AFTER * minutes;
        held.end(looked, now).is_some()
    };
    let ended = [
        at(0, unsure()),
        at(1, None),
        at(10, unsure()),
        at(11, unsure()),
        at(12, Some(Looked::Goes)),
        at(13, unsure()),
        at(15, unsure()),
    ];
    assert_eq!(ended, [false, false, false, false, false, false, true]);
}
