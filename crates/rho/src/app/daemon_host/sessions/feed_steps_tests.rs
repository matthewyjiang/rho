use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, Cursor, EntryId, ReplayWindow, Seq};

use crate::app::daemon_host::sessions::feed::{
    replay::ReplayedFrom,
    tests::{idle_feed, notice, saved, shown},
    Feed, ResumeFrom, REPLAY_BUFFER_BYTES, TURN_START_EVICTED,
};

fn running() -> wire::SessionEvent {
    wire::SessionEvent::State {
        state: wire::JobState::Running,
        turn: Some(wire::TurnId::new("turn")),
    }
}

fn usage(used_tokens: u64) -> wire::SessionEvent {
    wire::SessionEvent::Usage {
        used_tokens,
        window_tokens: None,
        cost_usd_micros: None,
    }
}

fn plan(step: &str) -> wire::SessionEvent {
    wire::SessionEvent::Plan {
        entries: vec![wire::PlanEntry {
            content: step.into(),
            status: wire::PlanStatus::Pending,
        }],
    }
}

/// Where the replay of a client resuming from `resume` starts, and its
/// events, those of a reset or an entry resume after the two that say what
/// the session runs as.
fn replayed(feed: &Feed, resume: ResumeFrom<'_>) -> (ReplayedFrom, Vec<(u64, wire::SessionEvent)>) {
    let replayed = feed.state().replay_from(resume);
    let head = match replayed.from {
        ReplayedFrom::Cursor => 0,
        ReplayedFrom::Entry(_) | ReplayedFrom::Reset { .. } => 2,
    };
    let len = replayed.events.len;
    let events: Vec<_> = replayed.events.events.collect();
    assert_eq!(len, events.len(), "the reported replay length");
    let events = events.into_iter().skip(head);
    (
        replayed.from,
        events.map(|event| (event.seq.0, event.event)).collect(),
    )
}

/// A feed whose turn sent its second request after its first step, which it
/// then saved, and went on.
fn stepped() -> Feed {
    let feed = idle_feed();
    feed.end_turn(saved(&["old"]));
    feed.publish([
        running(),
        wire::SessionEvent::ProviderRequest,
        notice("asked"),
        notice("one"),
        usage(1),
        plan("first"),
        wire::SessionEvent::ProviderRequest,
    ]);
    feed.publish([notice("two"), usage(2), plan("second")]);
    feed.save_step(saved(&["asked", "one"]), Seq(6));
    feed
}

// Covers: once a turn saved a step, a client that attaches gets it from the
// transcript, so a window bounds it and older pages reach it, then the
// usage, plan and state, which no row holds, then only the rest of the turn.
// A cursor from before the step still resumes with what follows it. Without
// the state a client would take the saved rows for a finished turn, and
// without the plan it would show none.
// Owner: daemon session feed
#[test]
fn a_replay_inside_a_turn_continues_from_its_last_saved_step() {
    let feed = stepped();
    let tail = [
        (7, wire::SessionEvent::ProviderRequest),
        (8, notice("two")),
        (9, usage(2)),
        (10, plan("second")),
    ];
    let step = [(0, usage(2)), (0, plan("second")), (6, running())];
    let after = |rows: &[&str]| -> Vec<_> {
        rows.iter()
            .map(|row| (0, shown(row)))
            .chain(step.clone())
            .chain(tail.clone())
            .collect()
    };
    let stream = feed.state().stream.clone();
    let cursor = Cursor {
        stream,
        seq: Seq(4),
    };
    let old = EntryId::new("old/0");
    for (name, resume, from, events) in [
        (
            "a reset",
            ResumeFrom::default(),
            ReplayedFrom::Reset { earlier: None },
            after(&["old", "asked", "one"]),
        ),
        (
            "a window of one entry",
            ResumeFrom {
                window: Some(ReplayWindow::new(1)),
                ..ResumeFrom::default()
            },
            ReplayedFrom::Reset {
                earlier: Some(EntryId::new("asked/0")),
            },
            after(&["one"]),
        ),
        (
            "the entry before the turn",
            ResumeFrom {
                entry: Some(&old),
                ..ResumeFrom::default()
            },
            ReplayedFrom::Entry(old.clone()),
            after(&["asked", "one"]),
        ),
        (
            "a cursor within the step",
            ResumeFrom::cursor(Some(&cursor)),
            ReplayedFrom::Cursor,
            [(5, usage(1)), (6, plan("first"))]
                .into_iter()
                .chain(tail.clone())
                .collect(),
        ),
    ] {
        assert_eq!(replayed(&feed, resume), (from, events), "{name}");
    }
    let page = feed
        .history(&EntryId::new("asked/0"), 1, /*deferral*/ None)
        .unwrap()
        .render();
    let events: Vec<_> = page.events.into_iter().map(|event| event.event).collect();
    assert_eq!((events, page.earlier), (vec![shown("asked")], Some(old)));
}

// Covers: no live event after a saved step claims its last entry, as the
// client may have been shown more than that by then and would lose it on an
// entry resume; the turn's end claims all of it, and a reset then replays
// no state of the turn's.
// Owner: daemon session feed
#[test]
fn only_a_turns_end_stamps_a_live_event_with_its_last_entry() {
    let feed = stepped();
    let after_entry = |text: &str| {
        feed.publish([notice(text)]);
        let state = feed.state();
        state.buffer.back().unwrap().event.after_entry.clone()
    };
    assert_eq!(after_entry("three"), None);
    feed.end_turn(saved(&["two"]));
    assert_eq!(after_entry("next"), Some(EntryId::new("two/0")));
    assert_eq!(
        replayed(&feed, ResumeFrom::default()).1,
        [
            (0, shown("old")),
            (0, shown("asked")),
            (0, shown("one")),
            (0, shown("two")),
            (11, usage(2)),
            (12, notice("next")),
        ]
    );
}

// Covers: a turn whose start the buffer dropped replays whole again once a
// step saved past what it dropped, and still says so when it did not. A
// client would else be told text is missing that it was sent, or not told.
// Owner: daemon session feed
#[test]
fn a_saved_step_brings_back_a_turn_start_the_buffer_dropped() {
    let large = "x".repeat(REPLAY_BUFFER_BYTES / 2);
    for (before, after, missing) in [(2, 0, false), (0, 2, true)] {
        let feed = idle_feed();
        let publish = |count| feed.publish(std::iter::repeat_with(|| notice(&large)).take(count));
        publish(before);
        let start = feed.last();
        publish(after);
        let says_missing = || {
            replayed(&feed, ResumeFrom::default())
                .1
                .contains(&(0, notice(TURN_START_EVICTED)))
        };
        assert!(says_missing(), "{before} before, {after} after, unsaved");
        feed.save_step(saved(&["step"]), start);
        assert_eq!(says_missing(), missing, "{before} before, {after} after");
    }
}
