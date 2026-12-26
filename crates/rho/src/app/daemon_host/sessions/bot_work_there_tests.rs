use pretty_assertions::assert_eq;
use rho_protocol::{AnswerStop, BotAsker, BotChannelName, DiscordMessage, JobState, TurnOutcome};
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
    let green = || Looked::Over(WorkEnd::Answered("All green.".to_owned()));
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
        // It was cut off before one could.
        (
            Completed,
            true,
            Some(answer()),
            &no,
            Some("t1"),
            Looked::Unsure(WorkEnd::Stopped(WorkStop::Unknown)),
        ),
        // Nor is how that turn ended why the rest did.
        (
            JobState::Cancelled,
            true,
            Some(TurnOutcome::Cancelled),
            &no,
            Some("t1"),
            Looked::Unsure(WorkEnd::Stopped(WorkStop::Unknown)),
        ),
        (
            Interrupted,
            true,
            None,
            &no,
            None,
            Looked::Unsure(WorkEnd::Stopped(WorkStop::Interrupted)),
        ),
        (
            JobState::Cancelled,
            true,
            Some(TurnOutcome::Cancelled),
            &no,
            None,
            Looked::Over(WorkEnd::Stopped(WorkStop::Cancelled)),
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

// Covers: an end nobody saw come, told though more of the work was cut off
// after it; or an answer told as none, as the next look goes on past it
// Owner: pure unit
#[test]
fn an_end_first_seen_in_another_stream_is_read_again() {
    use JobState::{Cancelled, Completed, Failed};
    // As a session is attached to: what is past the cursor has no outcome.
    let look = |stream: &str, state, text: &str, after: Option<&str>| {
        let outcome = after.is_none().then(|| TurnOutcome::Answered {
            text: text.to_owned(),
            stop: AnswerStop::EndTurn,
        });
        let at = json!({
            "session": "s",
            "state": state,
            "done": true,
            "outcome": outcome,
            "turn": "t1",
            "inputs": [],
            "cursor": format!("{stream}:9"),
        });
        Look {
            at: serde_json::from_value(at).unwrap(),
            person_wrote: false,
            has_begun: true,
            stream: StreamId::new(stream),
        }
    };
    let green = || WorkEnd::Answered("All green.".to_owned());
    for (state, text, end, is_held) in [
        (Completed, "All green.", green(), true),
        (Completed, "", WorkEnd::Stopped(WorkStop::NoAnswer), true),
        (Failed, "", WorkEnd::Stopped(WorkStop::NoAnswer), true),
        // No Rho wakes that one again.
        (Cancelled, "", WorkEnd::Stopped(WorkStop::NoAnswer), false),
    ] {
        let mut last = LastLook::default();
        let mut seen = Vec::new();
        // Each stream of a session that isn't loaded there is a new one.
        for stream in ["a", "b", "b"] {
            let look = look(stream, state, text, last.cursor.as_deref());
            match last.then(look, /*went_on_after*/ None) {
                Looked::Unsure(end) => seen.push((true, end)),
                // Nothing looks again after that.
                Looked::Over(end) => {
                    seen.push((false, end));
                    break;
                }
                goes => panic!("it goes on: {goes:?}"),
            }
        }
        let ends = match is_held {
            true => vec![(true, end.clone()), (true, end.clone()), (false, end)],
            false => vec![(false, end)],
        };
        assert_eq!(seen, ends, "{state:?}");
    }
}

// Covers: work under way on a linked machine cancelled as its level is taken
// away, while it waits for a slot again or for a later turn
// Owner: pure unit
#[test]
fn only_work_whose_first_turn_waits_can_be_called_off() {
    use JobState::{Queued, Running};
    let look = |state: JobState, has_begun| Look {
        at: serde_json::from_value(json!({ "session": "s", "state": state, "done": false }))
            .unwrap(),
        person_wrote: false,
        has_begun,
        stream: StreamId::new("a"),
    };
    assert_eq!(
        [(Queued, false), (Queued, true), (Running, false)]
            .map(|(state, has_begun)| waits_to_begin(&look(state, has_begun))),
        [true, false, false]
    );
}

// Covers: work told as over before that machine's Rho could wake it, as the
// time it was away counted, or never
// Owner: pure unit
#[test]
fn an_end_counts_once_it_stayed_so_with_that_machine_there() {
    let unsure = || Some(Looked::Unsure(WorkEnd::Stopped(WorkStop::Unknown)));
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

// Covers: work told to a session whose mode was raised since the question
// Owner: pure unit
#[test]
fn the_task_carries_the_approved_mode() {
    let place = BotChannelName::new("100", "agents");
    let task = DiscordMessage::new("Pip", "Fix it", /*bot*/ true);
    let work = BotWorkFor::new(BotAsker::new("3", "john", place), task);
    let prompt = first_prompt("s", PermissionMode::Auto, work);
    let grant = CallerContext::from(prompt.params.grant.unwrap());
    assert_eq!(grant.scope.max_mode, Some(ModeCap(PermissionMode::Auto)));
}
