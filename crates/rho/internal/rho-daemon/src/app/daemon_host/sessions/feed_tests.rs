use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, Cursor, Replay, Seq, StreamEvent};
use rho_sdk::model::Message;

use super::super::cost::Spend;
use super::{
    buffer::{REPLAY_BUFFER_BYTES, SAVED_REPLAY_BUFFER_BYTES},
    Feed, ReplayedFrom, ResumeFrom, TURN_START_EVICTED,
};
use rho_sessions::{
    app::{
        session_events::{LiveEvents, SavedTurn},
        session_runtime::SessionTools,
    },
    session::{
        settled_turn::TurnEnd,
        tree::{DisplayRowOrigin, NodeId, ProjectedMessage},
    },
    tools::sdk_registry::AppToolSet,
};

pub(super) fn notice(text: &str) -> wire::SessionEvent {
    wire::SessionEvent::Notice { text: text.into() }
}

fn notices(texts: &[&str]) -> Vec<wire::SessionEvent> {
    texts.iter().map(|text| notice(text)).collect()
}

/// When [`saved`]'s rows were saved, in unix milliseconds.
const SAVED_AT: u64 = 1_700_000_000_000;

/// `texts` saved as one save's display rows, a user message each, saved in
/// a node named after its text at [`SAVED_AT`].
pub(super) fn saved(texts: &[&str]) -> SavedTurn {
    capture(saved_texts(texts))
}

/// [`saved`], the rows of a turn that ended as `end`.
pub(super) fn saved_ended(texts: &[&str], end: TurnEnd) -> SavedTurn {
    let mut rows = saved_texts(texts);
    rows.last_mut().unwrap().settled = Some(end.into());
    capture(rows)
}

fn saved_texts(texts: &[&str]) -> Vec<ProjectedMessage> {
    texts
        .iter()
        .map(|text| ProjectedMessage {
            in_turn: true,
            message_origin: None,
            about: None,
            output: None,
            origin: Some(DisplayRowOrigin {
                node: NodeId::from_string(*text).unwrap(),
                row: 0,
            }),
            message: Message::user_text(*text),
            saved_at: Some(SAVED_AT),
            key: None,
            turn_end: None,
            settled: None,
            subagent: None,
        })
        .collect()
}

fn capture(rows: Vec<ProjectedMessage>) -> SavedTurn {
    let tool_set = AppToolSet::disabled();
    let tools = SessionTools::of_tool_set_for_tests(&tool_set);
    LiveEvents::new(Path::new("/work"), tools, /*configured_window*/ None)
        .replay(&rows, Path::new("/work"), tools)
        .unwrap()
}

/// The event a reset replays [`saved`]'s row of `text` as.
pub(super) fn shown(text: &str) -> wire::SessionEvent {
    wire::SessionEvent::UserMessage {
        message: wire::MessageId::new(format!("saved-{text}-0-0")),
        content: vec![wire::ContentBlock::Text { text: text.into() }],
        steer: None,
    }
}

/// `messages` saved as one turn, a display row each in the node `row`.
pub(super) fn saved_messages(messages: &[Message]) -> SavedTurn {
    let mut rows = saved_texts(&vec!["row"; messages.len()]);
    for (index, (row, message)) in rows.iter_mut().zip(messages).enumerate() {
        row.origin.as_mut().unwrap().row = index;
        row.message = message.clone();
    }
    capture(rows)
}

/// What a client sends for the page of `max_bytes` through `through`.
pub(super) fn asked(through: &wire::EntryId, max_bytes: u64) -> wire::SessionHistoryParams {
    wire::SessionHistoryParams::new(wire::SessionId::new("s"), through.clone(), max_bytes)
}

/// The agent [`idle_feed`]'s session runs as.
const AGENT: &str = "default";

fn agent(id: &str) -> wire::SessionEvent {
    wire::SessionEvent::Agent { id: id.into() }
}

/// The events an attach from `after` replays, and whether it resets; a
/// reset's after the agent and the started sessions' defaults it starts
/// with. Also checks the count the attach reports, which the client reads
/// before the lazily rendered events, and that a reset starts with those
/// two, the defaults as [`idle_feed`]'s session has none.
fn replay(feed: &Feed, after: Option<Cursor>) -> (Replay, Vec<(u64, wire::SessionEvent)>) {
    let super::Replayed { from, events, .. } =
        feed.state().replay_from(ResumeFrom::cursor(after.as_ref()));
    let replay = from.replay();
    let len = events.len;
    let mut events: Vec<_> = events
        .events
        .map(|event| (event.seq.0, event.event))
        .collect();
    assert_eq!(len, events.len(), "the reported replay length");
    if replay == Replay::Reset {
        let head: Vec<_> = events.drain(..2).map(|(_, event)| event).collect();
        assert_eq!(
            head,
            [
                agent(AGENT),
                wire::SessionEvent::StartedSessionDefaults(Default::default()),
            ],
            "a reset starts with the agent and the started sessions' defaults"
        );
    }
    (replay, events)
}

/// Options that differ only in their permission mode.
fn options(mode: wire::PermissionMode) -> wire::SessionOptions {
    wire::SessionOptions {
        model: wire::ModelOptions {
            auth: "api-key".into(),
            current: wire::ModelRef {
                provider: "test".into(),
                model: "model".into(),
            },
            available: Vec::new(),
        },
        reasoning: None,
        fast_mode: None,
        permission_mode: wire::PermissionModeOptions {
            current: mode,
            available: vec![wire::PermissionMode::Bypass, wire::PermissionMode::Plan],
        },
        commands: Vec::new(),
        added_dirs: Vec::new(),
    }
}

pub(super) fn idle_feed() -> Feed {
    Feed::new(
        wire::JobState::Idle,
        /*turn*/ None,
        /*title*/ None,
        options(wire::PermissionMode::Bypass),
        AGENT.into(),
    )
}

fn cursor(feed: &Feed, seq: u64) -> Option<Cursor> {
    Some(Cursor {
        stream: feed.state().stream.clone(),
        seq: Seq(seq),
    })
}

#[test]
fn attach_resumes_a_buffered_cursor_and_resets_anything_else() {
    // One saved turn, then a turn in progress.
    let feed = idle_feed();
    feed.publish(notices(&["live"]));
    feed.end_turn(saved(&["saved"]));
    feed.publish(notices(&["a", "b", "c"]));

    let other_stream = Some(Cursor {
        stream: rho_protocol::StreamId::new("an earlier daemon"),
        seq: Seq(1),
    });
    let reset = (
        Replay::Reset,
        vec![
            (1, shown("saved")),
            (2, notice("a")),
            (3, notice("b")),
            (4, notice("c")),
        ],
    );
    for (name, after, expected) in [
        ("no cursor", None, reset.clone()),
        ("another stream's cursor", other_stream, reset.clone()),
        ("a cursor past the stream", cursor(&feed, 5), reset.clone()),
        // What a client holds that left partway through a transcript.
        ("a cursor at 0", cursor(&feed, 0), reset.clone()),
        (
            "the transcript's end",
            cursor(&feed, 1),
            (
                Replay::Tail,
                vec![(2, notice("a")), (3, notice("b")), (4, notice("c"))],
            ),
        ),
        (
            "a buffered cursor",
            cursor(&feed, 2),
            (Replay::Tail, vec![(3, notice("b")), (4, notice("c"))]),
        ),
        (
            "the latest cursor",
            cursor(&feed, 4),
            (Replay::Tail, vec![]),
        ),
    ] {
        assert_eq!(replay(&feed, after), expected, "{name}");
    }
}

/// An event of a replay: its seq, the event, and the entry it is stamped
/// with.
type Stamped = (u64, wire::SessionEvent, Option<wire::EntryId>);

/// What an attach from `after`, or failing that from saved entry `entry`,
/// with a window of `max_bytes`, if any, replays: where it starts, and its
/// events.
fn resumed(
    feed: &Feed,
    after: Option<Cursor>,
    entry: Option<&str>,
    max_bytes: Option<u64>,
) -> (ReplayedFrom, Vec<Stamped>) {
    let entry = entry.map(wire::EntryId::new);
    let replayed = feed.state().replay_from(ResumeFrom {
        after: after.as_ref(),
        entry: entry.as_ref(),
        known_surfaces: None,
        window: max_bytes.map(wire::ReplayWindow::new),
        deferral: None,
    });
    let len = replayed.events.len;
    let events: Vec<_> = replayed
        .events
        .events
        .map(|event| (event.seq.0, event.event, event.after_entry))
        .collect();
    assert_eq!(len, events.len(), "the reported replay length");
    (replayed.from, events)
}

fn entry(id: &str) -> Option<wire::EntryId> {
    Some(wire::EntryId::new(id))
}

/// A replay that resumed after saved entry `id`.
fn after_entry(id: &str) -> ReplayedFrom {
    ReplayedFrom::Entry(wire::EntryId::new(id))
}

/// A replay from the transcript's start, or after `earlier`.
fn reset_after(earlier: Option<&str>) -> ReplayedFrom {
    ReplayedFrom::Reset {
        earlier: earlier.map(wire::EntryId::new),
    }
}

// Covers: once a client's seq cursor no longer resumes, as after an unload
// or a restart, the saved entry its stream last stamped resumes it with the
// transcript after that entry, numbered as a reset is, its first event
// stamped with the entry; a buffered cursor still wins, and an entry the
// transcript does not hold resets. Every replay stamps each saved entry on
// the event after it, the transcript's last one included, so the client
// always holds the stamp it cuts at.
// Owner: daemon session feed
#[test]
fn an_attach_resumes_after_a_saved_entry_once_its_cursor_does_not() {
    let feed = idle_feed();
    feed.end_turn(saved(&["one", "two"]));
    feed.publish(notices(&["between"]));
    feed.end_turn(saved(&["three"]));
    feed.publish(notices(&["live"]));
    let state = |seq| {
        [
            (0, agent(AGENT), None),
            (
                seq,
                wire::SessionEvent::StartedSessionDefaults(Default::default()),
                None,
            ),
        ]
    };
    let stale = Some(Cursor {
        stream: rho_protocol::StreamId::new("an unloaded stream"),
        seq: Seq(9),
    });
    let reset = (
        reset_after(None),
        [
            state(0).to_vec(),
            vec![
                (0, shown("one"), None),
                (0, shown("two"), entry("one/0")),
                (1, shown("three"), entry("two/0")),
                (2, notice("live"), entry("three/0")),
            ],
        ]
        .concat(),
    );
    for (name, after, from, expected) in [
        ("no entry", stale.clone(), None, reset.clone()),
        (
            "an entry no row has",
            stale.clone(),
            Some("gone/0"),
            reset.clone(),
        ),
        (
            "an entry before the last save",
            stale.clone(),
            Some("two/0"),
            (
                after_entry("two/0"),
                [
                    state(0).to_vec(),
                    vec![
                        (1, shown("three"), entry("two/0")),
                        (2, notice("live"), entry("three/0")),
                    ],
                ]
                .concat(),
            ),
        ),
        (
            "the transcript's last entry",
            stale.clone(),
            Some("three/0"),
            (
                after_entry("three/0"),
                [
                    state(1).to_vec(),
                    vec![(2, notice("live"), entry("three/0"))],
                ]
                .concat(),
            ),
        ),
        (
            "a buffered cursor",
            cursor(&feed, 1),
            Some("one/0"),
            (
                ReplayedFrom::Cursor,
                vec![(2, notice("live"), entry("three/0"))],
            ),
        ),
    ] {
        assert_eq!(
            resumed(&feed, after, from, /*max_bytes*/ None),
            expected,
            "{name}"
        );
    }
}

// Covers: a window bounds a reset to the newest whole saved entries whose
// events fit, at least the newest, and names the newest it left out as
// `earlier`, which the first saved event carries; the turn since the last
// save comes whole. A resume after an entry that would send more than that
// reset resets that way instead, and one that would not resumes, even past
// the window; a buffered cursor still wins. A client on a
// thin link would otherwise wait for the whole conversation before it
// sees the latest turn.
// Owner: daemon session feed
#[test]
fn a_window_replays_the_newest_saved_entries_that_fit() {
    let feed = idle_feed();
    feed.end_turn(saved(&["one", "two"]));
    feed.end_turn(saved(&["three"]));
    feed.publish(notices(&["live"]));
    // Each entry's events: one shown message.
    let (two, three) = {
        let state = feed.state();
        (
            state.transcript.bytes(1, 2, /*deferral*/ None),
            state.transcript.bytes(2, 3, /*deferral*/ None),
        )
    };
    let stale = Some(Cursor {
        stream: rho_protocol::StreamId::new("an unloaded stream"),
        seq: Seq(9),
    });
    let state = [
        (0, agent(AGENT), None),
        (
            0,
            wire::SessionEvent::StartedSessionDefaults(Default::default()),
            None,
        ),
    ]
    .to_vec();
    let from_three = (
        reset_after(Some("two/0")),
        [
            state.clone(),
            vec![
                (0, shown("three"), entry("two/0")),
                (1, notice("live"), entry("three/0")),
            ],
        ]
        .concat(),
    );
    for (name, after, from, max_bytes, expected) in [
        (
            "the newest two fit",
            stale.clone(),
            None,
            two + three,
            (
                reset_after(Some("one/0")),
                [
                    state.clone(),
                    vec![
                        (0, shown("two"), entry("one/0")),
                        (0, shown("three"), entry("two/0")),
                        (1, notice("live"), entry("three/0")),
                    ],
                ]
                .concat(),
            ),
        ),
        (
            "only the newest fits",
            stale.clone(),
            None,
            three,
            from_three.clone(),
        ),
        ("none fits", stale.clone(), None, 1, from_three.clone()),
        (
            "all fit",
            stale.clone(),
            None,
            u64::MAX,
            (
                reset_after(None),
                [
                    state.clone(),
                    vec![
                        (0, shown("one"), None),
                        (0, shown("two"), entry("one/0")),
                        (0, shown("three"), entry("two/0")),
                        (1, notice("live"), entry("three/0")),
                    ],
                ]
                .concat(),
            ),
        ),
        (
            "an entry whose rest fits",
            stale.clone(),
            Some("two/0"),
            three,
            (
                after_entry("two/0"),
                [
                    state.clone(),
                    vec![
                        (0, shown("three"), entry("two/0")),
                        (1, notice("live"), entry("three/0")),
                    ],
                ]
                .concat(),
            ),
        ),
        (
            "an entry whose rest is the newest entry, past the window",
            stale.clone(),
            Some("two/0"),
            1,
            (
                after_entry("two/0"),
                [
                    state.clone(),
                    vec![
                        (0, shown("three"), entry("two/0")),
                        (1, notice("live"), entry("three/0")),
                    ],
                ]
                .concat(),
            ),
        ),
        (
            "an entry whose rest does not fit",
            stale.clone(),
            Some("one/0"),
            three,
            from_three.clone(),
        ),
        (
            "a buffered cursor",
            cursor(&feed, 0).map(|cursor| Cursor {
                seq: Seq(1),
                ..cursor
            }),
            None,
            1,
            (ReplayedFrom::Cursor, vec![]),
        ),
    ] {
        assert_eq!(
            resumed(&feed, after, from, Some(max_bytes)),
            expected,
            "{name}"
        );
    }
}

// Covers: the first live event after a save carries its entry, even when
// a turn starting on a settled session says `active` first. A client that
// kept no stamp from the save would resume from an older entry.
// Owner: daemon session feed
#[test]
fn the_first_live_event_after_a_save_carries_its_entry() {
    let activity = |state| wire::SessionEvent::Activity { state };
    let running = wire::SessionEvent::State {
        state: wire::JobState::Running,
        turn: Some(wire::TurnId::new("t1")),
    };
    let feed = idle_feed();
    feed.update_activity(|| false);
    feed.end_turn(saved(&["one"]));
    feed.publish([running.clone()]);

    assert_eq!(
        resumed(&feed, cursor(&feed, 1), None, /*max_bytes*/ None),
        (
            ReplayedFrom::Cursor,
            vec![
                (2, activity(wire::SessionActivity::Active), entry("one/0")),
                (3, running, None),
                (3, activity(wire::SessionActivity::Active), None),
            ]
        )
    );
}

// Covers: every event a client is sent says when it happened: a live one
// when the feed took it, kept for a tail and a reset alike, a saved one when
// its row was saved, and the state a reset starts with none. A miss shows a
// reattached client a buffered event at its replay time, or a saved one at
// none.
// Owner: daemon session feed
#[test]
fn replays_carry_when_each_event_happened() {
    let feed = idle_feed();
    // The turn's live event, which its saved row replaces.
    feed.publish(notices(&["saving"]));
    feed.end_turn(saved(&["saved"]));
    feed.publish(notices(&["live"]));

    let tail = feed.replay_for_tests(cursor(&feed, 1).as_ref());
    let live_at = tail[0].at.expect("a live event is timed");
    let times = |events: Vec<StreamEvent>| -> Vec<(wire::SessionEvent, Option<u64>)> {
        events
            .into_iter()
            .map(|event| (event.event, event.at))
            .collect()
    };
    assert_eq!(times(tail), [(notice("live"), Some(live_at))]);
    assert_eq!(
        times(feed.replay_for_tests(None)),
        [
            (agent(AGENT), None),
            (
                wire::SessionEvent::StartedSessionDefaults(Default::default()),
                None
            ),
            (shown("saved"), Some(SAVED_AT)),
            (notice("live"), Some(live_at)),
        ]
    );
}

#[test]
fn a_saved_turn_moves_into_the_transcript_without_repeating_or_dropping_events() {
    let feed = idle_feed();
    feed.publish(notices(&["first live"]));
    feed.end_turn(saved(&["first turn"]));
    feed.publish(notices(&["live prompt", "live reply"]));
    // The turn's replay from its saved rows joins the transcript, and its
    // live events stop being part of a reset.
    feed.end_turn(saved(&["saved prompt", "saved reply"]));
    feed.publish(notices(&["next prompt"]));

    assert_eq!(
        replay(&feed, None),
        (
            Replay::Reset,
            vec![
                (0, shown("first turn")),
                (0, shown("saved prompt")),
                (3, shown("saved reply")),
                (4, notice("next prompt")),
            ]
        ),
    );
    // A client that saw the live turn still resumes from the buffer.
    assert_eq!(
        replay(&feed, cursor(&feed, 2)),
        (
            Replay::Tail,
            vec![(3, notice("live reply")), (4, notice("next prompt"))]
        ),
    );
}

// Covers: a turn whose saved rows could not be read must not vanish from
// resets once the next turn starts.
#[test]
fn a_turn_that_did_not_save_replays_live_until_a_later_turn_saves_it() {
    let feed = idle_feed();
    feed.publish(notices(&["unsaved turn"]));
    feed.publish(notices(&["next turn"]));
    assert_eq!(
        replay(&feed, None),
        (
            Replay::Reset,
            vec![(1, notice("unsaved turn")), (2, notice("next turn"))]
        ),
    );

    feed.end_turn(saved(&["both turns saved"]));
    assert_eq!(
        replay(&feed, None),
        (Replay::Reset, vec![(2, shown("both turns saved"))]),
    );
}

#[test]
fn a_turn_larger_than_the_buffer_resets_with_a_notice_instead_of_its_start() {
    let feed = idle_feed();
    let large = "x".repeat(REPLAY_BUFFER_BYTES / 4);
    feed.publish(std::iter::repeat_with(|| notice(&large)).take(5));
    feed.publish(notices(&["latest"]));

    let (kind, events) = replay(&feed, None);
    let seqs: Vec<_> = events.iter().map(|(seq, _)| *seq).collect();
    assert_eq!(kind, Replay::Reset);
    assert_eq!(events[0], (0, notice(TURN_START_EVICTED)));
    assert_eq!(events.last(), Some(&(6, notice("latest"))));
    assert!(
        seqs[1] > 1,
        "the turn's first events were evicted: {seqs:?}"
    );
    // The evicted start can no longer be resumed from.
    assert_eq!(replay(&feed, cursor(&feed, 1)).0, Replay::Reset);
}

// Covers: a saved turn's events stay in every loaded session's buffer, up to
// 16 MiB each, though the transcript holds them; and, once they leave it, a
// client that comes back misses part of the turn or gets it twice. It left
// partway through the turn, and comes back while the turn runs, or once it
// is saved, with its last event still buffered or no longer.
// Owner: daemon session feed
#[test]
fn a_client_back_after_a_save_gets_the_conversation_once_though_most_of_the_turn_left_the_buffer() {
    let feed = idle_feed();
    feed.end_turn(saved(&["earlier"]));
    // Two of these fit what a save keeps, and all eight fit the buffer.
    let large = |n: u32| notice(&format!("{n}{}", "x".repeat(SAVED_REPLAY_BUFFER_BYTES / 3)));
    feed.publish((1..=8).map(large));
    let left_early = || cursor(&feed, 2);
    let left_late = || cursor(&feed, 7);

    let while_it_runs: Vec<_> = (3..=8).map(|n| (u64::from(n), large(n))).collect();
    assert_eq!(replay(&feed, left_early()), (Replay::Tail, while_it_runs));

    feed.end_turn(saved(&["the turn"]));
    feed.publish(notices(&["next"]));

    assert_eq!(
        replay(&feed, left_late()),
        (Replay::Tail, vec![(8, large(8)), (9, notice("next"))]),
    );
    assert_eq!(
        replay(&feed, left_early()),
        (
            Replay::Reset,
            vec![
                (0, shown("earlier")),
                (8, shown("the turn")),
                (9, notice("next")),
            ]
        ),
    );
    let (from, events) = resumed(
        &feed,
        left_early(),
        Some("earlier/0"),
        /*max_bytes*/ None,
    );
    assert_eq!(from, after_entry("earlier/0"));
    assert_eq!(
        events[2..],
        [
            (8, shown("the turn"), entry("earlier/0")),
            (9, notice("next"), entry("the turn/0")),
        ],
    );
}

// Covers: once a session's conversation moved to another node of its tree,
// the feed replays that conversation to everyone: a cursor from before the
// move resets instead of tailing the branch left behind, what is published
// after the move follows the new transcript, and the clients attached at
// the move are no longer subscribed, so they attach again.
// Owner: daemon session feed.
#[test]
fn a_restart_replays_the_moved_conversation_to_every_cursor() {
    let feed = idle_feed();
    feed.publish(notices(&["live"]));
    feed.end_turn(saved(&["first saved", "second saved"]));
    let before = cursor(&feed, 1);
    let _attached = feed.attach(ResumeFrom::cursor(before.as_ref()));

    feed.restart(Some(saved(&["first saved"])), || {
        notices(&["told with the move"])
    });
    feed.publish(notices(&["told after"]));

    let moved = (
        Replay::Reset,
        vec![
            (0, shown("first saved")),
            (1, notice("told with the move")),
            (2, notice("told after")),
        ],
    );
    assert_eq!(
        (replay(&feed, before), replay(&feed, None), feed.followed()),
        (moved.clone(), moved, false)
    );
}

#[test]
fn an_attach_reports_the_job_state_its_replay_ends_in_and_its_turn() {
    let feed = idle_feed();
    let idle = feed.attach(ResumeFrom::default());
    assert_eq!((idle.job, idle.turn), (wire::JobState::Idle, None));
    let turn = wire::TurnId::new("t1");
    feed.publish([wire::SessionEvent::State {
        state: wire::JobState::Running,
        turn: Some(turn.clone()),
    }]);
    feed.publish(notices(&["a reply"]));
    let running = feed.attach(ResumeFrom::default());
    assert_eq!(
        (running.job, running.turn),
        (wire::JobState::Running, Some(turn))
    );
}

// Covers: a turn's time goes on while it is queued and while it waits for
// input, so a client that counts it itself stays right with no message.
// Owner: daemon session feed.
#[test]
fn a_turns_time_goes_on_while_it_is_queued_or_waits() {
    let feed = idle_feed();
    let since = |state, turn: &str| {
        feed.publish([wire::SessionEvent::State {
            state,
            turn: Some(wire::TurnId::new(turn)),
        }]);
        feed.state().turn_since
    };
    let started = since(wire::JobState::Queued, "t1");
    assert!(started.is_some());
    assert_eq!(
        [
            since(wire::JobState::Running, "t1"),
            since(wire::JobState::WaitingForInput, "t1"),
            since(wire::JobState::Running, "t1"),
            since(wire::JobState::Completed, "t1"),
        ],
        [started, started, started, None]
    );
}

// Covers: an attach reports the session's title, the saved one a reopened
// session starts with until a title change replaces it, since no saved
// transcript holds a title (#1670).
// Owner: daemon session feed.
#[test]
fn an_attach_reports_the_saved_title_until_a_title_change() {
    let feed = Feed::new(
        wire::JobState::Idle,
        /*turn*/ None,
        Some("Saved title".into()),
        options(wire::PermissionMode::Bypass),
        AGENT.into(),
    );
    assert_eq!(
        feed.attach(ResumeFrom::default()).title,
        Some("Saved title".into())
    );
    feed.publish([wire::SessionEvent::TitleChanged {
        title: "New title".into(),
    }]);
    assert_eq!(
        feed.attach(ResumeFrom::default()).title,
        Some("New title".into())
    );
}

// Covers: an attach reports the input requests open as they stand after
// its replay: resolved ones gone, a held one without the timeout it opened
// with, and a queued one whose clock started with its deadline and which
// moved to the session that holds it now, so a late client neither shows a
// countdown it should not nor misses one, and shows the question as asking
// whoever holds it.
// Owner: daemon session feed.
#[test]
fn an_attach_reports_open_requests_as_they_stand() {
    let request = |id: u64| wire::InputRequest {
        id: wire::InputRequestId(id),
        ask: wire::Ask::PlanApproval(wire::PlanApprovalAsk {
            plan: "the plan".into(),
            modes: vec![wire::PermissionMode::Auto],
        }),
        tool_call: None,
        timeout: Some(wire::InputTimeout {
            deadline_ms: 1,
            queued: true,
            answer: wire::InputAnswer::KeepPlanning { feedback: None },
            reason: "safe".into(),
            assumption: None,
        }),
        asker: Default::default(),
        subagent: None,
        told_starter: false,
        held_by: None,
    };
    let feed = idle_feed();
    feed.publish([
        wire::SessionEvent::InputRequested {
            request: Box::new(request(0)),
        },
        wire::SessionEvent::InputRequested {
            request: Box::new(request(1)),
        },
        wire::SessionEvent::InputRequested {
            request: Box::new(request(2)),
        },
        wire::SessionEvent::InputHeld {
            id: wire::InputRequestId(0),
        },
        wire::SessionEvent::InputResolved {
            id: wire::InputRequestId(1),
            resolution: wire::Resolution::TimedOut,
        },
        wire::SessionEvent::InputTimeoutStarted {
            id: wire::InputRequestId(2),
            deadline_ms: 9,
        },
        wire::SessionEvent::InputHolderChanged {
            id: wire::InputRequestId(2),
            held_by: Some(wire::SessionId::new("orchestrator")),
        },
        wire::SessionEvent::InputHolderChanged {
            id: wire::InputRequestId(2),
            held_by: Some(wire::SessionId::new("lead")),
        },
    ]);
    let held = wire::InputRequest {
        timeout: None,
        ..request(0)
    };
    let mut started = request(2);
    started.timeout = started.timeout.map(|timeout| wire::InputTimeout {
        deadline_ms: 9,
        queued: false,
        ..timeout
    });
    started.held_by = Some(wire::SessionId::new("lead"));
    started.told_starter = true;
    assert_eq!(
        feed.attach(ResumeFrom::default()).inputs,
        vec![held, started]
    );
}

// Covers: clients hear of an options change once, and an attach reports the
// options as they stand, so a configure that changes nothing sends nothing.
// Owner: daemon session feed
#[test]
fn options_reach_clients_only_when_they_change() {
    let feed = idle_feed();
    feed.update_options(options(wire::PermissionMode::Bypass));
    feed.update_options(options(wire::PermissionMode::Plan));
    feed.update_options(options(wire::PermissionMode::Plan));

    let changed = wire::SessionEvent::OptionsChanged {
        options: Box::new(options(wire::PermissionMode::Plan)),
    };
    assert_eq!(replay(&feed, None), (Replay::Reset, vec![(1, changed)]));
    assert_eq!(
        feed.attach(ResumeFrom::default()).options,
        options(wire::PermissionMode::Plan)
    );
}

// Covers: a reset starts with the agent the session runs as, which no saved
// row holds: the one it opened as until an `/agent:` rebind changes it, and
// clients hear of that change once.
// Owner: daemon session feed.
#[test]
fn a_reset_starts_with_the_agent_a_rebind_last_named() {
    let feed = idle_feed();
    let opened = feed.reset_replay_for_tests().first().cloned();
    feed.update_agent(AGENT);
    feed.update_agent("archivist");
    feed.update_agent("archivist");

    assert_eq!(
        (
            opened,
            feed.buffered_for_tests(),
            feed.reset_replay_for_tests().first().cloned(),
        ),
        (
            Some(agent(AGENT)),
            vec![agent("archivist")],
            Some(agent("archivist")),
        ),
    );
}

// Covers: an event JSON cannot hold, live or saved, never reaches a reset or
// a subscriber, whose forwarder relies on every event encoding.
#[cfg(unix)]
#[test]
fn events_json_cannot_hold_are_dropped_live_and_saved() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::PathBuf};

    let unencodable = || {
        wire::SessionEvent::tool_call(wire::ToolCallUpdate {
            id: wire::ToolCallId::new("call"),
            title: None,
            kind: None,
            status: None,
            raw_input: None,
            content: None,
            locations: Some(vec![wire::Location {
                path: PathBuf::from(OsStr::from_bytes(b"/work/\xff")),
                line: None,
            }]),
            display: None,
        })
    };
    let feed = idle_feed();
    feed.publish([unencodable(), notice("live")]);
    assert_eq!(
        replay(&feed, None),
        (Replay::Reset, vec![(1, notice("live"))])
    );

    // A saved read in a workspace whose path is not UTF-8 opens with a
    // location JSON cannot hold.
    let config = rho_sessions::config::Config::default();
    let tool_set = AppToolSet::new(
        crate::tools::sessions::host(crate::usage::ledger(cfg!(test))),
        &config,
        rho_sessions::diagnostics::RuntimeDiagnostics::new(
            &config,
            crate::usage::ledger(cfg!(test)),
        ),
        rho_sessions::tools::sdk_registry::ToolSetOptions::new(
            rho_sessions::agent::AgentCapabilities::new(
                [rho_sessions::agent::ToolCapability::ReadFile].into(),
            ),
        ),
    );
    let workspace = PathBuf::from(OsStr::from_bytes(b"/work/\xff"));
    let read = |id: &str| {
        rho_sdk::model::ToolCall::new(
            id.into(),
            "read_file".into(),
            serde_json::json!({ "path": "src/lib.rs" }),
        )
    };
    let unsaved = |message| ProjectedMessage {
        in_turn: true,
        message_origin: None,
        about: None,
        output: None,
        origin: None,
        message,
        saved_at: None,
        key: None,
        turn_end: None,
        settled: None,
        subagent: None,
    };
    let rows = [
        ProjectedMessage {
            in_turn: true,
            message_origin: None,
            about: None,
            output: None,
            origin: Some(DisplayRowOrigin {
                node: NodeId::from_string("saved").unwrap(),
                row: 0,
            }),
            message: Message::user_text("saved"),
            saved_at: None,
            key: None,
            turn_end: None,
            settled: None,
            subagent: None,
        },
        unsaved(Message::Assistant(
            vec![rho_sdk::model::ContentBlock::ToolCall(read("read"))].into(),
        )),
        unsaved(Message::Assistant(
            vec![rho_sdk::model::ContentBlock::ToolCall(read("finished"))].into(),
        )),
        unsaved(Message::ToolResult(
            rho_sdk::model::ToolResult::succeeded("finished", "fn main() {}").into(),
        )),
    ];
    let tools = SessionTools::of_tool_set_for_tests(&tool_set);
    let turn = LiveEvents::new(&workspace, tools, /*configured_window*/ None)
        .replay(&rows, &workspace, tools)
        .unwrap();
    feed.end_turn(turn);
    // Each read opens with that location, so its opening is dropped. The
    // replay still sends a finished read's result, which the opening does
    // not go with, and closes the call it left without one.
    let (reset, events) = replay(&feed, None);
    let [(0, saved), (0, wire::SessionEvent::ToolCall(result)), (1, last)] = &events[..] else {
        panic!("{events:#?}");
    };
    assert_eq!(
        (&result.id, result.status, &result.title, &result.locations),
        (
            &wire::ToolCallId::new("finished"),
            Some(wire::ToolStatus::Completed),
            &None,
            &None
        )
    );
    let closed = wire::SessionEvent::tool_call(wire::ToolCallUpdate {
        id: wire::ToolCallId::new("read"),
        title: None,
        kind: None,
        status: Some(wire::ToolStatus::Failed),
        raw_input: None,
        content: None,
        locations: None,
        display: None,
    });
    assert_eq!(
        (reset, saved, last),
        (Replay::Reset, &shown("saved"), &closed)
    );
}

// Covers: the job list's usage starts as what a reopened session was
// seeded with, its cost so far included, and a turn's usage, which holds the session's cost, replaces
// it.
// Owner: daemon session feed.
#[test]
fn the_listed_usage_is_the_seeded_one_until_a_turn_reports_it() {
    let usage = |used_tokens, cost_usd_micros| wire::SessionEvent::Usage {
        used_tokens,
        window_tokens: Some(1_000),
        cost_usd_micros,
    };
    let listed = |used_tokens, cost_usd_micros| {
        Some(wire::JobUsage {
            used_tokens,
            window_tokens: Some(1_000),
            cost_usd_micros,
        })
    };
    let feed = idle_feed();
    let new = feed.live().usage;
    feed.seed_usage(&usage(10, None));
    feed.seed_spend(Spend {
        cost_usd_micros: Some(3),
        ..Spend::default()
    });
    let reopened = feed.live().usage;
    feed.publish([usage(20, Some(5))]);
    let live = feed.live().usage;

    assert_eq!(
        (new, reopened, live, feed.buffered_for_tests().len()),
        (None, listed(10, Some(3)), listed(20, Some(5)), 1)
    );
}

// Covers: a client that attaches to a session, as `rho --resume` and
// `/jobs` do, shows its context and spend at once. Saved rows hold no usage,
// so a reset that replays only them left the gauges blank until the next
// turn. The replayed usage is the one as of the last save, a reopened
// session's seed included; the turn in progress replays its own after it.
// Owner: daemon session feed.
#[test]
fn a_reset_replays_the_usage_as_of_the_last_save() {
    let usage = |used_tokens| wire::SessionEvent::Usage {
        used_tokens,
        window_tokens: Some(1_000),
        cost_usd_micros: Some(5),
    };
    let used = |output_tokens| {
        let mut tokens = wire::TokenUsage::default();
        tokens.output_tokens = Some(output_tokens);
        tokens
    };
    let tokens = |output_tokens| wire::SessionEvent::TokenUsage(used(output_tokens));
    let reopened = idle_feed();
    reopened.seed_usage(&usage(10));
    reopened.seed_spend(Spend {
        cost_usd_micros: Some(5),
        tokens: used(1),
    });
    reopened.end_turn(saved(&["saved prompt"]));
    let loaded = idle_feed();
    loaded.publish([
        notice("prompt"),
        usage(10),
        tokens(1),
        notice("reply"),
        usage(20),
        tokens(2),
    ]);
    loaded.end_turn(saved(&["saved prompt", "saved reply"]));
    loaded.publish([notice("next prompt"), usage(30), tokens(3)]);

    assert_eq!(
        (replay(&reopened, None), replay(&loaded, None)),
        (
            (
                Replay::Reset,
                vec![(0, shown("saved prompt")), (0, usage(10)), (0, tokens(1))]
            ),
            (
                Replay::Reset,
                vec![
                    (0, shown("saved prompt")),
                    (0, shown("saved reply")),
                    (0, usage(20)),
                    (6, tokens(2)),
                    (7, notice("next prompt")),
                    (8, usage(30)),
                    (9, tokens(3)),
                ]
            ),
        ),
    );
}

// Covers: once the feed reports activity, every attach's replay, tail or
// reset, ends with the current level, counted in its length, said once
// when the replay already ends with the event that said it; and a turn
// starting on a settled session says `active` before its `running`. A
// late observer that missed the level would wait on a session that already
// settled, or return before a turn starts.
// Owner: daemon session feed.
#[test]
fn replays_end_with_the_activity_and_active_precedes_a_running_state() {
    let activity = |state| wire::SessionEvent::Activity { state };
    let state = |state| wire::SessionEvent::State {
        state,
        turn: Some(wire::TurnId::new("t1")),
    };
    let unreported = idle_feed();
    unreported.publish([state(wire::JobState::Running)]);
    let feed = idle_feed();
    feed.update_activity(|| false);
    feed.publish([state(wire::JobState::Running), notice("reply")]);
    let busy = replay(&feed, cursor(&feed, 1));
    feed.publish([state(wire::JobState::Completed)]);
    feed.update_activity(|| false);
    // Already settled: no second event.
    feed.update_activity(|| false);

    assert_eq!(
        (
            replay(&unreported, None),
            busy,
            replay(&feed, None),
            replay(&feed, cursor(&feed, 6)),
        ),
        (
            (Replay::Reset, vec![(1, state(wire::JobState::Running))]),
            (
                Replay::Tail,
                vec![
                    (2, activity(wire::SessionActivity::Active)),
                    (3, state(wire::JobState::Running)),
                    (4, notice("reply")),
                    (4, activity(wire::SessionActivity::Active)),
                ]
            ),
            (
                Replay::Reset,
                vec![
                    (1, activity(wire::SessionActivity::Settled)),
                    (2, activity(wire::SessionActivity::Active)),
                    (3, state(wire::JobState::Running)),
                    (4, notice("reply")),
                    (5, state(wire::JobState::Completed)),
                    (6, activity(wire::SessionActivity::Settled)),
                ]
            ),
            (
                Replay::Tail,
                vec![(6, activity(wire::SessionActivity::Settled))]
            ),
        )
    );
}

// Covers: once a session's browser was reported, every attach's replay,
// tail or reset, ends with the current browser and then the activity
// again, both counted in its length; and a browser event is sent only
// when the browser changed. A client attaching late would show no browser,
// or an old one, until the browser next changed.
// Owner: daemon session feed.
#[test]
fn replays_end_with_the_browser_then_the_activity() {
    let settled = wire::SessionEvent::Activity {
        state: wire::SessionActivity::Settled,
    };
    let running = wire::SessionBrowser::new(
        wire::BrowserState::Running,
        vec![wire::BrowserTab::new(
            "tab-1",
            "Example Domain",
            "https://example.com/",
            false,
        )],
        Some("tab-1".into()),
        wire::BrowserDriver::Agent,
    );
    let browser = wire::SessionEvent::Browser {
        browser: Box::new(running.clone()),
    };
    let feed = idle_feed();
    feed.update_activity(|| false);
    feed.update_browser(running.clone());
    feed.update_browser(running);

    assert_eq!(
        (replay(&feed, None), replay(&feed, cursor(&feed, 2))),
        (
            (
                Replay::Reset,
                vec![
                    (1, settled.clone()),
                    (2, browser.clone()),
                    (2, browser.clone()),
                    (2, settled.clone()),
                ]
            ),
            (Replay::Tail, vec![(2, browser), (2, settled)]),
        )
    );
}

// Covers: an untitled session is named by its first message's first line
// as plain text, as the job list shows an untitled child, saved or in the
// turn under way, an image alone naming none, until a title replaces it:
// what names a started session in its starter's notices.
// Owner: daemon session feed.
#[test]
fn a_session_is_named_by_its_title_else_its_first_message() {
    let user = |content: Vec<wire::ContentBlock>| wire::SessionEvent::UserMessage {
        message: wire::MessageId::new("m"),
        content,
        steer: None,
    };
    let text = |text: &str| wire::ContentBlock::Text { text: text.into() };
    let live = idle_feed();
    let before = live.name();
    live.publish([
        user(vec![wire::ContentBlock::Image {
            mime_type: "image/png".into(),
            data: String::new(),
        }]),
        user(vec![text("\n  # Fix the **login** bug  \nin `auth.rs`")]),
        user(vec![text("then asked")]),
    ]);
    let in_turn = live.name();
    live.publish([wire::SessionEvent::TitleChanged {
        title: "Titled".into(),
    }]);
    let titled = live.name();
    let reopened = idle_feed();
    reopened.end_turn(saved(&["first saved", "second saved"]));

    assert_eq!(
        (before, in_turn, titled, reopened.name()),
        (
            None,
            Some("Fix the login bug".to_owned()),
            Some("Titled".to_owned()),
            Some("first saved".to_owned()),
        )
    );
}
