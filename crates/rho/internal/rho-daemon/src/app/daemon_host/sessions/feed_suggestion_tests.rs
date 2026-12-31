use pretty_assertions::assert_eq;
use rho_protocol as wire;

use super::super::tests::{idle_feed, notice, saved, shown};
use crate::app::daemon_host::sessions::feed::Feed;
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_sessions::app::{session_events::FeedEvent, session_runtime::IMPLEMENT_PLAN};

fn turn(id: &str) -> wire::TurnId {
    wire::TurnId::new(id)
}

fn state(state: wire::JobState, id: &str) -> wire::SessionEvent {
    wire::SessionEvent::State {
        state,
        turn: Some(turn(id)),
    }
}

fn suggestion(text: Option<&str>) -> wire::SessionEvent {
    wire::SessionEvent::Suggestion {
        text: text.map(str::to_owned),
    }
}

/// A feed whose turn `t` completed.
fn after_turn() -> Feed {
    let feed = idle_feed();
    feed.publish([state(wire::JobState::Completed, "t")]);
    feed
}

/// The suggestion events of `events`.
fn suggestions(events: Vec<wire::SessionEvent>) -> Vec<wire::SessionEvent> {
    events
        .into_iter()
        .filter(|event| matches!(event, wire::SessionEvent::Suggestion { .. }))
        .collect()
}

/// A queue with one message.
fn waiting() -> wire::SessionQueue {
    let message = wire::QueuedMessage::new(
        turn("next"),
        "next",
        /*attachments*/ 0,
        /*from*/ None,
    );
    wire::SessionQueue::new(/*held*/ true, vec![message], /*problem*/ None)
}

/// What moves a session on from a suggestion.
#[derive(Clone, Copy, Debug)]
enum Moves {
    Turn,
    /// A message came into the queue, as one that a stop held.
    Queued,
    Compaction,
    Rewind,
    FilesRewound,
    SwitchOff,
    Close,
}

// Covers: whatever moves the session on withdraws the suggestion clients
// show, once, and drops one still being asked for: its answer, come late,
// shows nothing, and its request learns it is not wanted.
// Owner: the feed's suggestion.
#[test]
fn a_session_that_moves_on_withdraws_its_suggestion() {
    for moves in [
        Moves::Turn,
        Moves::Queued,
        Moves::Compaction,
        Moves::Rewind,
        Moves::FilesRewound,
        Moves::SwitchOff,
        Moves::Close,
    ] {
        for shown in [true, false] {
            let feed = after_turn();
            let ask = feed.ask_suggestion(&turn("t")).unwrap();
            if shown {
                feed.show_suggestion(&ask.withdrawn, "commit it".into());
            }
            let before = feed.buffered_for_tests().len();
            match moves {
                Moves::Turn => feed.publish([state(wire::JobState::Running, "next")]),
                Moves::Queued => feed.update_queue(waiting),
                Moves::Compaction => feed.publish([wire::SessionEvent::Compaction {
                    id: wire::CompactionId::new("c"),
                    status: wire::CompactionStatus::Started { trigger: None },
                }]),
                Moves::Rewind => feed.restart(None, || [notice("moved")]),
                Moves::FilesRewound => feed.outdate_suggestion(),
                Moves::SwitchOff => feed.withdraw_suggestion(&ask.withdrawn),
                Moves::Close => feed.close(wire::DetachReason::DaemonStopping),
            }
            feed.show_suggestion(&ask.withdrawn, "too late".into());

            // A rewind starts a new stream.
            let since = if matches!(moves, Moves::Rewind) {
                0
            } else {
                before
            };
            let told = suggestions(feed.buffered_for_tests().split_off(since));
            let expected = if shown {
                vec![suggestion(None)]
            } else {
                Vec::new()
            };
            assert_eq!(
                (told, ask.withdrawn.is_cancelled()),
                (expected, true),
                "{moves:?}, shown: {shown}"
            );
        }
    }
}

// Covers: no suggestion is asked for once the session left the turn it
// would follow, while a turn runs, or after the feed closed.
// Owner: the feed's suggestion.
#[test]
fn only_a_session_at_rest_after_the_turn_asks() {
    let running = after_turn();
    running.publish([state(wire::JobState::Running, "t")]);
    let closed = after_turn();
    closed.close(wire::DetachReason::DaemonStopping);
    let later = after_turn();
    later.publish([state(wire::JobState::Completed, "later")]);

    for (name, feed, asks) in [
        ("at rest", after_turn(), true),
        ("running", running, false),
        ("closed", closed, false),
        ("after a later turn", later, false),
    ] {
        assert_eq!(feed.ask_suggestion(&turn("t")).is_some(), asks, "{name}");
    }
}

// Covers: a suggestion is asked for with the person's own last three
// messages, saved or not, and none of another session's nor the one Rho
// starts an approved plan with.
// Owner: the feed's suggestion.
#[test]
fn a_suggestion_is_asked_for_with_the_persons_own_messages() {
    let feed = after_turn();
    feed.end_turn(saved(&["one", "two", "three", IMPLEMENT_PLAN]));
    let said = |text: &str, origin| {
        let mut event = FeedEvent::from(wire::SessionEvent::UserMessage {
            message: wire::MessageId::new(text),
            content: vec![wire::ContentBlock::Text { text: text.into() }],
            steer: None,
        });
        event.origin = origin;
        event
    };
    feed.publish([
        said("four", None),
        said(
            "from another session",
            Some(wire::MessageOrigin::rho(wire::RhoNotice::Notification)),
        ),
    ]);

    let ask = feed.ask_suggestion(&turn("t")).unwrap();
    assert_eq!(ask.person, ["two", "three", "four"]);
}

// Covers: a session another runtime runs, whose earlier messages do not say
// who wrote them, sends only the prompts the person sent since it loaded,
// even when none has text yet.
// Owner: the feed's suggestion.
#[test]
fn another_runtimes_session_sends_only_what_the_person_sent_since() {
    for (sent, expected) in [
        (vec![""], vec![]),
        (vec!["a", "", "b", "c", "d"], vec!["b", "c", "d"]),
    ] {
        let feed = after_turn();
        feed.seed_engine(AgentRuntime::ClaudeCli.into());
        feed.publish([shown("maybe another session's")]);
        for text in sent {
            feed.keep_person_prompt(text.to_owned());
        }
        assert_eq!(feed.ask_suggestion(&turn("t")).unwrap().person, expected);
    }
}
