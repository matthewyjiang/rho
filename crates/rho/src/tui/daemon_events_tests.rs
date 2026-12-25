use std::{collections::BTreeMap, path::PathBuf, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{
    display::{Presentation, ToolCard, ToolCardStatus, ToolFact, ToolFamily, ToolHeader},
    AnswerStop, ApprovalAsk, ApprovalSource, Ask, Choice, CompactionId, CompactionStatus,
    CompactionTrigger, ContentBlock, InputAnswer, InputRequest, InputRequestId, InputTimeout,
    JobState, MessageId, Operation, PastEnd, PathScope, Question, QuestionAsk, Replay, Resolution,
    RetryReason, Selection, SessionEvent, SessionId, SteerId, ToolCallId as WireCallId,
    ToolCallUpdate, ToolKind, ToolStatus, TurnError, TurnErrorKind, TurnId, TurnOutcome,
};
use rho_sdk::{ProviderErrorKind, ProviderStreamResetReason, SteeringId, ToolCallId};

use super::{DaemonEvents, DaemonView, Rest, TurnState};
use crate::tui::{
    activity::ProviderRetryHint,
    daemon_inputs::AnswerRefusal,
    turn_end::{PastTurn, TurnEnd},
    StreamKind,
};

// Covers: context tokens and cumulative spend have different meanings; a
// later unknown price must clear spend rather than reusing the prior total.
// Title events must survive mapping, including successive renames; a
// replayed rename sets the title without a notice.
// Owner: pure daemon event mapper
#[test]
fn usage_and_title_updates_keep_their_independent_values() {
    let views = map(vec![
        Step::Attached(Vec::new(), JobState::Idle),
        Step::Event(SessionEvent::TitleChanged {
            title: "Replayed title".into(),
        }),
        Step::ReplayEnded,
        Step::Event(SessionEvent::Usage {
            used_tokens: 1200,
            window_tokens: Some(8000),
            cost_usd_micros: Some(4321),
        }),
        Step::Event(SessionEvent::TitleChanged {
            title: "First title".into(),
        }),
        Step::Event(SessionEvent::Usage {
            used_tokens: 900,
            window_tokens: None,
            cost_usd_micros: None,
        }),
        Step::Event(SessionEvent::TitleChanged {
            title: "Renamed live".into(),
        }),
    ]);
    // Compare the state updates, and count the notices rather than lock
    // their UI copy: only the two live renames say so.
    let notices = views
        .iter()
        .filter(|view| matches!(view, DaemonView::Notice(_)))
        .count();
    assert_eq!(notices, 2);
    let updates: Vec<_> = views
        .into_iter()
        .filter(|view| !matches!(view, DaemonView::Notice(_)))
        .collect();
    assert_eq!(
        updates,
        vec![
            DaemonView::Title("Replayed title".into()),
            resting(Rest::Ready),
            DaemonView::Context {
                used_tokens: 1200,
                window_tokens: Some(8000)
            },
            DaemonView::Spend(Some(4321)),
            DaemonView::Title("First title".into()),
            DaemonView::Context {
                used_tokens: 900,
                window_tokens: None
            },
            DaemonView::Spend(None),
            DaemonView::Title("Renamed live".into()),
        ]
    );
}

// Covers: the daemon names a session seconds into its first turn. The TUI
// takes the title at once but says so only once the turn rests: a notice
// amid the turn's rows would land wherever the title model's answer raced
// the turn to. A rename the TUI missed while detached, replayed before the
// rest, is the title the held notice says.
// Owner: pure daemon event mapper
#[test]
fn a_title_that_lands_mid_turn_is_said_once_the_turn_rests() {
    let titled = |title: &str| {
        Step::Event(SessionEvent::TitleChanged {
            title: title.into(),
        })
    };
    let cases = [
        (
            "held until the rest",
            vec![
                state(JobState::Running),
                titled("Generated"),
                reply("m1", "answer"),
                answered("answer"),
                state(JobState::Idle),
            ],
            vec![
                "running",
                "title Generated",
                "text",
                "rest",
                "notice of Generated",
            ],
        ),
        (
            "a replayed rename replaces the held title",
            vec![
                state(JobState::Running),
                titled("Generated"),
                Step::Tail,
                Step::Attached(Vec::new(), JobState::Running),
                titled("Renamed"),
                Step::ReplayEnded,
                state(JobState::Idle),
            ],
            vec![
                "running",
                "title Generated",
                "other",
                "title Renamed",
                "running",
                "rest",
                "notice of Renamed",
            ],
        ),
    ];
    for (case, steps, expected) in cases {
        let order: Vec<_> = map(steps)
            .into_iter()
            .map(|view| match view {
                DaemonView::Turn(TurnState::Running) => "running".to_owned(),
                DaemonView::Title(title) => format!("title {title}"),
                DaemonView::Text { .. } => "text".to_owned(),
                DaemonView::Turn(TurnState::Resting(..)) => "rest".to_owned(),
                // Which title the notice names, not how it says so.
                DaemonView::Notice(text) => {
                    let named = ["Generated", "Renamed"]
                        .into_iter()
                        .find(|title| text.ends_with(title));
                    format!("notice of {}", named.unwrap_or("neither"))
                }
                _ => "other".to_owned(),
            })
            .collect();
        assert_eq!(order, expected, "{case}");
    }
}

/// What the session hands the mapper: an event, a reset replay's start, an
/// attach's open requests and its replay's end, or what came of an answer
/// the TUI sent.
enum Step {
    Event(SessionEvent),
    Reset,
    Tail,
    /// An attach that lists these requests open, whose replay ends with the
    /// job in this state, of turn [`TURN`].
    Attached(Vec<InputRequest>, JobState),
    ReplayEnded,
    Answering(InputRequestId),
    Refused(InputRequestId, AnswerRefusal),
    /// This terminal stops the turn that shows.
    Stop,
}

/// The turn the steps' states and ends are of, unless they name another.
const TURN: &str = "t1";

/// The views one session's mapper makes of `steps`.
fn map(steps: Vec<Step>) -> Vec<DaemonView> {
    let mut events = DaemonEvents::default();
    let mut views = Vec::new();
    for step in steps {
        match step {
            Step::Event(event) => views.extend(events.map(event, /*origin*/ None)),
            Step::Reset => views.push(events.replay(Replay::Reset)),
            Step::Tail => views.push(events.replay(Replay::Tail)),
            Step::Attached(inputs, state) => {
                events.attached(
                    inputs,
                    state,
                    Some(TurnId::new(TURN)),
                    /*turn_since*/ None,
                    /*launch*/ None,
                );
            }
            Step::ReplayEnded => views.extend(events.end_replay()),
            Step::Answering(id) => events.answering(id),
            Step::Refused(id, refusal) => views.extend(events.answer_refused(id, refusal)),
            Step::Stop => events.stopping(events.turn_shown().cloned()),
        }
    }
    // The tables compare what text shows, not when it was said; the test
    // below owns `replayed`.
    for view in &mut views {
        if let DaemonView::Text { replayed, .. } = view {
            *replayed = false;
        }
    }
    views
}

// Covers: text the daemon replays is marked as said before, so the TUI
// writes it as history; text after the replay ends is live.
// Owner: tui daemon session events
#[test]
fn replayed_text_is_marked_until_the_replay_ends() {
    let mut events = DaemonEvents::default();
    let chunk = |message: &str| SessionEvent::AgentMessageChunk {
        message: MessageId::new(message),
        text: "text".into(),
    };
    let replayed = |views: Vec<DaemonView>| match views.as_slice() {
        [DaemonView::Text { replayed, .. }] => *replayed,
        other => panic!("expected one text view: {other:?}"),
    };
    events.replay(Replay::Reset);
    events.attached(
        Vec::new(),
        JobState::Running,
        Some(TurnId::new(TURN)),
        /*turn_since*/ None,
        /*launch*/ None,
    );
    let during = replayed(events.map(chunk("m1"), /*origin*/ None));
    events.end_replay();

    assert_eq!(
        (during, replayed(events.map(chunk("m2"), /*origin*/ None))),
        (true, false)
    );
}

// Covers: a Stop while a replay arrives names no turn, so it stops whichever
// runs by then; a Stop too late for its turn counts for the next one, which
// another client stops, so this terminal takes a message out of the queue.
// Owner: tui daemon session events
#[test]
fn only_the_turn_that_showed_counts_as_stopped_here() {
    let cases = [
        (
            "live",
            vec![
                state(JobState::Running),
                Step::Stop,
                state(JobState::Cancelled),
            ],
            true,
        ),
        (
            "during a replay",
            vec![
                state(JobState::Running),
                Step::Reset,
                Step::Stop,
                Step::Attached(Vec::new(), JobState::Cancelled),
                Step::ReplayEnded,
            ],
            true,
        ),
        (
            "too late, and the next turn stopped elsewhere",
            vec![
                state_of("t0", JobState::Running),
                Step::Reset,
                Step::Stop,
                Step::Attached(Vec::new(), JobState::Running),
                Step::ReplayEnded,
                state(JobState::Cancelled),
            ],
            false,
        ),
        (
            "completed first",
            vec![
                state(JobState::Running),
                Step::Stop,
                state(JobState::Completed),
            ],
            false,
        ),
    ];
    for (case, steps, stopped_here) in cases {
        let views = map(steps);
        assert_eq!(
            views.last() == Some(&DaemonView::StoppedHere),
            stopped_here,
            "{case}: {views:?}"
        );
    }
}

// Covers: a `/compact` turn is over once its job rests or the next prompt
// arrives, replayed or live, so the TUI stops showing what follows as part
// of it. A reset replays a rested turn's state as history, with no rest to
// show: a later turn's reply was dropped along with the `/compact` reply,
// and a turn the TUI still showed busy must stay a `/compact` turn until the
// replay's end rests it. An automatic compaction starts no such turn.
// Owner: tui daemon session events
#[test]
fn a_compact_turn_is_over_when_its_job_rests_or_the_next_prompt_arrives() {
    let started = |trigger| {
        Step::Event(SessionEvent::Compaction {
            id: CompactionId::new("c1"),
            status: CompactionStatus::Started {
                trigger: Some(trigger),
            },
        })
    };
    let command = || started(CompactionTrigger::Command);
    let opened = |command| DaemonView::CompactionStarted { command };
    let attached = || Step::Attached(Vec::new(), JobState::Idle);
    let cases = [
        (
            "replayed to its rest, which the replay's end shows",
            vec![
                Step::Reset,
                attached(),
                command(),
                state(JobState::Completed),
                Step::ReplayEnded,
            ],
            vec![
                DaemonView::Clear,
                opened(true),
                resting(Rest::Ready),
                DaemonView::CompactTurnOver,
            ],
        ),
        (
            "replayed, a later turn follows its rest",
            vec![
                Step::Reset,
                attached(),
                command(),
                state(JobState::Completed),
                reply("m1", "later"),
            ],
            vec![
                DaemonView::Clear,
                opened(true),
                DaemonView::CompactTurnOver,
                text(StreamKind::Assistant, "later", true),
            ],
        ),
        (
            "replayed, cut short of the rest",
            vec![Step::Reset, attached(), command(), user("next")],
            vec![
                DaemonView::Clear,
                opened(true),
                DaemonView::CompactTurnOver,
                DaemonView::User("next".into()),
            ],
        ),
        (
            "live, after the rest it shows",
            vec![
                command(),
                state(JobState::Running),
                state(JobState::Completed),
            ],
            vec![
                opened(true),
                DaemonView::Turn(TurnState::Running),
                resting(Rest::Ready),
                DaemonView::CompactTurnOver,
            ],
        ),
        (
            "an automatic compaction",
            vec![
                started(CompactionTrigger::Automatic),
                state(JobState::Completed),
            ],
            vec![opened(false), resting(Rest::Ready)],
        ),
    ];
    for (name, steps, views) in cases {
        assert_eq!(map(steps), views, "{name}");
    }
}

// Covers: a live retry says why with the retry hint, a request the provider
// only sends again says just that it retries, and a replayed retry, which is
// history, changes nothing.
// Owner: tui daemon session events
#[test]
fn a_live_retry_says_why_and_a_replayed_one_nothing() {
    let retry = |reason, retry_after_ms| SessionEvent::ProviderRetry {
        reason,
        retry_after_ms,
    };
    let hint = |kind, wait| {
        let reason = ProviderStreamResetReason::RetryableFailure {
            kind,
            retry_after: None,
        };
        DaemonView::Retrying(Some(ProviderRetryHint { reason, wait }))
    };
    let mut events = DaemonEvents::default();
    events.replay(Replay::Reset);
    events.attached(
        Vec::new(),
        JobState::Running,
        Some(TurnId::new(TURN)),
        /*turn_since*/ None,
        /*launch*/ None,
    );
    let replayed = events.map(retry(RetryReason::RateLimit, None), /*origin*/ None);
    events.end_replay();
    let live: Vec<_> = [
        retry(RetryReason::RateLimit, Some(5_000)),
        retry(RetryReason::ProviderError, None),
        retry(RetryReason::RequestFailed, None),
    ]
    .into_iter()
    .flat_map(|event| events.map(event, /*origin*/ None))
    .collect();

    assert_eq!(
        (replayed, live),
        (
            Vec::new(),
            vec![
                hint(ProviderErrorKind::RateLimit, Some(Duration::from_secs(5))),
                hint(ProviderErrorKind::Other, None),
                DaemonView::Retrying(None),
            ]
        )
    );
}

fn user(text: &str) -> Step {
    Step::Event(SessionEvent::UserMessage {
        message: MessageId::new("u1"),
        content: vec![ContentBlock::Text { text: text.into() }],
        steer: None,
    })
}

fn reply(message: &str, text: &str) -> Step {
    Step::Event(SessionEvent::AgentMessageChunk {
        message: MessageId::new(message),
        text: text.into(),
    })
}

fn thought(message: &str, text: &str) -> Step {
    Step::Event(SessionEvent::ThoughtChunk {
        message: MessageId::new(message),
        text: text.into(),
    })
}

fn tool(status: ToolStatus, display: Option<Presentation>) -> Step {
    Step::Event(SessionEvent::tool_call(tool_update(status, display)))
}

fn tool_update(status: ToolStatus, display: Option<Presentation>) -> ToolCallUpdate {
    ToolCallUpdate {
        id: WireCallId::new("call-1"),
        title: None,
        kind: None,
        status: Some(status),
        raw_input: None,
        content: None,
        locations: None,
        display,
    }
}

fn answered(text: &str) -> Step {
    Step::Event(SessionEvent::TurnEnded {
        turn: TurnId::new(TURN),
        outcome: TurnOutcome::Answered {
            text: text.into(),
            stop: AnswerStop::EndTurn,
        },
    })
}

fn state(state: JobState) -> Step {
    state_of(TURN, state)
}

/// Turn `turn`'s job is in `state`.
fn state_of(turn: &str, state: JobState) -> Step {
    Step::Event(SessionEvent::State {
        state,
        turn: Some(TurnId::new(turn)),
    })
}

fn ended(outcome: TurnOutcome) -> Step {
    Step::Event(SessionEvent::TurnEnded {
        turn: TurnId::new(TURN),
        outcome,
    })
}

fn provider_failed(message: &str) -> TurnOutcome {
    TurnOutcome::Failed {
        error: TurnError {
            kind: TurnErrorKind::Provider,
            message: message.into(),
        },
    }
}

/// A turn at rest whose receipt says what `rest` alone does.
fn resting(rest: Rest) -> DaemonView {
    let end = TurnEnd::of_rest(&rest);
    rested(rest, end)
}

fn rested(rest: Rest, end: Option<TurnEnd>) -> DaemonView {
    DaemonView::Turn(TurnState::Resting(rest, end))
}

fn steer() -> SteeringId {
    SteeringId::from_string("s1").unwrap()
}

fn read_card(status: ToolCardStatus) -> ToolCard {
    ToolCard::new(
        status,
        ToolFamily::Default,
        ToolHeader::call("read", Some("src/lib.rs".into())),
    )
}

fn text(kind: StreamKind, text: &str, opens: bool) -> DaemonView {
    DaemonView::Text {
        kind,
        text: text.into(),
        opens,
        replayed: false,
    }
}

fn call() -> ToolCallId {
    ToolCallId::from_string("call-1").unwrap()
}

// Covers: a daemon session's replayed or live events reach the transcript as
// rows: one row per message, the daemon's tool cards running then finished, a
// call cut off shown interrupted, an answer completing missing chunks, a tail
// preserving partial rows and cards, and a reset replay starting the session
// over.
// Owner: tui daemon event mapping
#[test]
fn session_events_map_to_transcript_views() {
    // Its "no timeout" is there for the clock, which stops with the call.
    let clocked =
        read_card(ToolCardStatus::Running).with_facts(vec![ToolFact::Timeout { seconds: None }]);
    let cases = [
        (
            "tail replay finishes the open reply without duplicating its row or answer",
            vec![
                user("hello"),
                reply("m1", "Good "),
                Step::Tail,
                Step::Attached(Vec::new(), JobState::Completed),
                reply("m1", "morning."),
                answered("Good morning."),
                Step::ReplayEnded,
            ],
            vec![
                DaemonView::User("hello".into()),
                text(StreamKind::Assistant, "Good ", true),
                DaemonView::InputsReset,
                text(StreamKind::Assistant, "morning.", false),
                resting(Rest::Ready),
            ],
        ),
        (
            "an empty tail preserves an open call until its live interruption",
            vec![
                tool(
                    ToolStatus::Pending,
                    Some(Presentation::Card(clocked.clone())),
                ),
                Step::Tail,
                Step::Attached(Vec::new(), JobState::Running),
                Step::ReplayEnded,
                tool(ToolStatus::Failed, None),
            ],
            vec![
                DaemonView::ToolRunning {
                    call: call(),
                    kind: ToolKind::Other,
                    card: clocked.clone(),
                },
                DaemonView::InputsReset,
                DaemonView::Turn(TurnState::Running),
                DaemonView::ToolFinished {
                    call: call(),
                    presentation: read_card(ToolCardStatus::Interrupted).into(),
                },
            ],
        ),
        (
            "replayed turn with a tool card",
            vec![
                Step::Reset,
                user("read lib.rs"),
                thought("m1", "planning"),
                reply("m2", "Let me "),
                reply("m2", "read it."),
                tool(
                    ToolStatus::Pending,
                    Some(Presentation::Card(read_card(ToolCardStatus::Running))),
                ),
                tool(
                    ToolStatus::Completed,
                    Some(Presentation::Card(read_card(ToolCardStatus::Ok))),
                ),
                reply("m3", "Done."),
                answered("Done."),
            ],
            vec![
                DaemonView::Clear,
                DaemonView::User("read lib.rs".into()),
                text(StreamKind::Reasoning, "planning", true),
                text(StreamKind::Assistant, "Let me ", true),
                text(StreamKind::Assistant, "read it.", false),
                DaemonView::ToolRunning {
                    call: call(),
                    kind: ToolKind::Other,
                    card: read_card(ToolCardStatus::Running),
                },
                DaemonView::ToolFinished {
                    call: call(),
                    presentation: Presentation::Card(read_card(ToolCardStatus::Ok)),
                },
                text(StreamKind::Assistant, "Done.", true),
            ],
        ),
        (
            "a call that closes failed without a card was interrupted",
            vec![
                tool(
                    ToolStatus::InProgress,
                    Some(Presentation::Card(read_card(ToolCardStatus::Running))),
                ),
                tool(ToolStatus::Failed, /*display*/ None),
            ],
            vec![
                DaemonView::ToolRunning {
                    call: call(),
                    kind: ToolKind::Other,
                    card: read_card(ToolCardStatus::Running),
                },
                DaemonView::ToolFinished {
                    call: call(),
                    presentation: Presentation::Card(read_card(ToolCardStatus::Interrupted)),
                },
            ],
        ),
        (
            "the answer completes a reply whose last chunks went missing",
            vec![reply("m1", "Hel"), answered("Hello")],
            vec![
                text(StreamKind::Assistant, "Hel", true),
                text(StreamKind::Assistant, "lo", false),
            ],
        ),
        (
            "the answer completes the reply after the last call, not before",
            vec![
                reply("m1", "Let me read it."),
                tool(
                    ToolStatus::Completed,
                    Some(Presentation::Card(read_card(ToolCardStatus::Ok))),
                ),
                answered("Done."),
            ],
            vec![
                text(StreamKind::Assistant, "Let me read it.", true),
                DaemonView::ToolFinished {
                    call: call(),
                    presentation: Presentation::Card(read_card(ToolCardStatus::Ok)),
                },
                text(StreamKind::Assistant, "Done.", true),
            ],
        ),
        (
            "an answer that is the text before the last call shows once",
            vec![
                reply("m1", "Reading it."),
                tool(
                    ToolStatus::Completed,
                    Some(Presentation::Card(read_card(ToolCardStatus::Ok))),
                ),
                Step::Event(SessionEvent::TurnEnded {
                    turn: TurnId::new(TURN),
                    outcome: TurnOutcome::MaxSteps {
                        text: "Reading it.".into(),
                    },
                }),
            ],
            vec![
                text(StreamKind::Assistant, "Reading it.", true),
                DaemonView::ToolFinished {
                    call: call(),
                    presentation: Presentation::Card(read_card(ToolCardStatus::Ok)),
                },
            ],
        ),
        (
            "an empty answer after calls adds no row",
            vec![
                reply("m1", "Reading it."),
                tool(
                    ToolStatus::Completed,
                    Some(Presentation::Card(read_card(ToolCardStatus::Ok))),
                ),
                Step::Event(SessionEvent::TurnEnded {
                    turn: TurnId::new(TURN),
                    outcome: TurnOutcome::MaxSteps {
                        text: String::new(),
                    },
                }),
            ],
            vec![
                text(StreamKind::Assistant, "Reading it.", true),
                DaemonView::ToolFinished {
                    call: call(),
                    presentation: Presentation::Card(read_card(ToolCardStatus::Ok)),
                },
            ],
        ),
        (
            "a reset replay forgets the open message and running cards",
            vec![
                reply("m1", "old"),
                tool(
                    ToolStatus::InProgress,
                    Some(Presentation::Card(read_card(ToolCardStatus::Running))),
                ),
                Step::Reset,
                // No card survives the reset to close.
                tool(ToolStatus::Failed, /*display*/ None),
                reply("m1", "new"),
            ],
            vec![
                text(StreamKind::Assistant, "old", true),
                DaemonView::ToolRunning {
                    call: call(),
                    kind: ToolKind::Other,
                    card: read_card(ToolCardStatus::Running),
                },
                DaemonView::Clear,
                text(StreamKind::Assistant, "new", true),
            ],
        ),
    ];

    for (name, steps, expected) in cases {
        assert_eq!(map(steps), expected, "{name}");
    }
}

// Covers: the job's state drives the TUI's busy state, a failed turn rests
// with its own reason and never another turn's, a replayed state is history
// unless it is of the turn the replay ends under way (#1777), and a steer's
// delivery and echo carry the id the pending panel keys it by, ahead of its
// user row.
// Owner: tui daemon event mapping
#[test]
fn job_states_and_steers_map_to_turn_views() {
    let cases = [
        (
            // With no status of its own before the rest, which puts queued
            // work back in the composer first (#2712).
            "a cancelled turn rests interrupted",
            vec![
                state(JobState::Running),
                reply("m1", "partial"),
                ended(TurnOutcome::Cancelled),
                state(JobState::Cancelled),
            ],
            vec![
                DaemonView::Turn(TurnState::Running),
                text(StreamKind::Assistant, "partial", true),
                resting(Rest::Interrupted),
            ],
        ),
        (
            "a failed turn rests with its reason",
            vec![
                state(JobState::Running),
                ended(provider_failed("provider refused the request")),
                state(JobState::Failed),
            ],
            vec![
                DaemonView::Turn(TurnState::Running),
                DaemonView::Error("provider refused the request".into()),
                resting(Rest::Failed {
                    error: "provider refused the request".into(),
                }),
            ],
        ),
        (
            "a failure's reason does not outlive its turn",
            vec![
                ended(provider_failed("provider refused the request")),
                state_of("t2", JobState::Queued),
                state_of("t2", JobState::Failed),
            ],
            vec![
                DaemonView::Error("provider refused the request".into()),
                DaemonView::Turn(TurnState::Queued),
                resting(Rest::Failed {
                    error: "the turn failed".into(),
                }),
            ],
        ),
        (
            "a turn waits for input, then completes",
            vec![
                state(JobState::WaitingForInput),
                state(JobState::Running),
                state(JobState::Completed),
                state(JobState::Idle),
            ],
            vec![
                DaemonView::Turn(TurnState::WaitingForInput),
                DaemonView::Turn(TurnState::Running),
                resting(Rest::Ready),
                resting(Rest::Ready),
            ],
        ),
        (
            "a reset's turn that ran and ended shows only where the replay ends",
            vec![
                Step::Reset,
                Step::Attached(Vec::new(), JobState::Completed),
                state(JobState::Running),
                state(JobState::WaitingForInput),
                state(JobState::Completed),
                Step::ReplayEnded,
            ],
            vec![DaemonView::Clear, resting(Rest::Ready)],
        ),
        (
            "a tail's states are news: the turn the TUI watched ends before another's shows",
            vec![
                state(JobState::Running),
                Step::Tail,
                Step::Attached(Vec::new(), JobState::Running),
                state(JobState::Completed),
                state_of("t2", JobState::Running),
                Step::ReplayEnded,
            ],
            vec![
                DaemonView::Turn(TurnState::Running),
                DaemonView::InputsReset,
                resting(Rest::Ready),
                DaemonView::Turn(TurnState::Running),
                DaemonView::Turn(TurnState::Running),
            ],
        ),
        (
            "a reset shows the turn it ends under way from where its rows start, and no earlier turn",
            vec![
                Step::Reset,
                Step::Attached(Vec::new(), JobState::Running),
                state_of("t0", JobState::Running),
                state_of("t0", JobState::Completed),
                state(JobState::Running),
                user("now"),
                Step::ReplayEnded,
            ],
            vec![
                DaemonView::Clear,
                DaemonView::Turn(TurnState::Running),
                DaemonView::User("now".into()),
                DaemonView::Turn(TurnState::Running),
            ],
        ),
        (
            "a steer is delivered, then applies as a user row",
            vec![
                Step::Event(SessionEvent::SteeringDelivered {
                    id: SteerId::new("s1"),
                }),
                Step::Event(SessionEvent::UserMessage {
                    message: MessageId::new("u2"),
                    content: vec![ContentBlock::Text {
                        text: "check the tests too".into(),
                    }],
                    steer: Some(SteerId::new("s1")),
                }),
            ],
            vec![
                DaemonView::SteerDelivered(steer()),
                DaemonView::SteerApplied(steer()),
                DaemonView::User("check the tests too".into()),
            ],
        ),
    ];

    for (name, steps, expected) in cases {
        assert_eq!(map(steps), expected, "{name}");
    }
}

// Covers: a reply the provider cut off, the model refused or the step limit
// ended does not read as a finished one, live or once its session opens
// again; a reopened session says each end once, under that turn's rows, also
// when a later turn runs, and says nothing of one that answered, whose time
// the replay lacks.
// Owner: tui daemon event mapping
#[test]
fn a_turn_that_ended_early_says_so_once() {
    let cut = |stop| TurnOutcome::Answered {
        text: String::new(),
        stop,
    };
    let steps = TurnOutcome::MaxSteps {
        text: String::new(),
    };
    let outcomes = [
        (cut(AnswerStop::EndTurn), JobState::Completed, None),
        (
            cut(AnswerStop::MaxTokens),
            JobState::Completed,
            Some(TurnEnd::TokenLimit),
        ),
        (
            cut(AnswerStop::Refusal),
            JobState::Completed,
            Some(TurnEnd::Refused),
        ),
        (steps, JobState::Completed, Some(TurnEnd::StepLimit)),
        (
            TurnOutcome::Cancelled,
            JobState::Cancelled,
            Some(TurnEnd::Stopped),
        ),
    ];
    for (outcome, job, early) in outcomes {
        let rest = || match job {
            JobState::Cancelled => Rest::Interrupted,
            _ => Rest::Ready,
        };
        let name = format!("{outcome:?}");
        let live = map(vec![ended(outcome.clone()), state(job)]);
        assert_eq!(live, vec![rested(rest(), early)], "live {name}");

        let past = early.map(|end| DaemonView::PastTurnEnd(PastTurn { end, took: None }));
        let reopened = map(vec![
            Step::Reset,
            Step::Attached(Vec::new(), job),
            ended(outcome.clone()),
            state(job),
            Step::ReplayEnded,
        ]);
        let mut expected = vec![DaemonView::Clear];
        expected.extend(past.clone());
        expected.push(rested(rest(), /*end*/ None));
        assert_eq!(reopened, expected, "reopened {name}");

        let followed = map(vec![
            Step::Reset,
            Step::Attached(Vec::new(), JobState::Running),
            Step::Event(SessionEvent::TurnEnded {
                turn: TurnId::new("t0"),
                outcome,
            }),
            user("next"),
            Step::ReplayEnded,
            state(JobState::Completed),
        ]);
        let mut expected = vec![DaemonView::Clear];
        expected.extend(past);
        expected.extend([
            DaemonView::User("next".into()),
            DaemonView::Turn(TurnState::Running),
            resting(Rest::Ready),
        ]);
        assert_eq!(followed, expected, "a later turn after {name}");
    }

    // The daemon tells no outcome of a turn its own stop cut off.
    let interrupted = map(vec![
        Step::Reset,
        Step::Attached(Vec::new(), JobState::Interrupted),
        Step::ReplayEnded,
    ]);
    assert_eq!(
        interrupted,
        vec![
            DaemonView::Clear,
            past(TurnEnd::Stopped, /*seconds*/ None),
            rested(Rest::Interrupted, /*end*/ None),
        ]
    );
}

/// The row of a past turn that ended as `end` after `seconds`.
fn past(end: TurnEnd, seconds: Option<u64>) -> DaemonView {
    DaemonView::PastTurnEnd(PastTurn {
        end,
        took: seconds.map(Duration::from_secs),
    })
}

// Covers: a call keeps the kind its first update said, for the line that says
// what runs, while later updates replace its card without one.
// Owner: tui daemon event mapping
#[test]
fn an_open_call_keeps_its_kind() {
    let shown = Presentation::Card(read_card(ToolCardStatus::Running));
    let mut opened = ToolCallUpdate {
        kind: Some(ToolKind::Read),
        ..tool_update(ToolStatus::Pending, Some(shown))
    };
    let running = DaemonView::ToolRunning {
        call: call(),
        kind: ToolKind::Read,
        card: read_card(ToolCardStatus::Running),
    };
    let first = opened.clone();
    opened.kind = None;
    opened.status = None;
    let update = |update| Step::Event(SessionEvent::tool_call(update));
    let views = map(vec![update(first), update(opened)]);
    assert_eq!(views, vec![running.clone(), running]);
}

// Covers: a replay that tells how its saved turns ended shows each end
// once, a failed one under its own reason, from those alone: the job's last
// end, which older clients read, may be of a turn that saved nothing, as a
// failed `/compact`, or come after rows added between turns. A turn the
// replay holds live, as another runtime's, still ends as its own end says.
// Owner: daemon event mapping
#[test]
fn a_replay_closes_each_saved_turn_once() {
    let closed = |end, error: Option<&str>| {
        Step::Event(SessionEvent::PastTurnEnd {
            end,
            duration_ms: Some(4000),
            error: error.map(|message| TurnError {
                kind: TurnErrorKind::Provider,
                message: message.into(),
            }),
        })
    };
    let user_row = |text: &str| DaemonView::User(text.into());
    let failure = |text: &str| DaemonView::Error(text.into());
    let rested = |rest| rested(rest, /*end*/ None);
    let failed = |error: &str| Rest::Failed {
        error: error.into(),
    };
    let cases = [
        (
            "each turn, the last told again",
            JobState::Failed,
            vec![
                user("one"),
                closed(PastEnd::Answered, None),
                user("two"),
                closed(PastEnd::Failed, Some("overloaded")),
                user("three"),
                closed(PastEnd::TimedOut, None),
                user("four"),
                closed(PastEnd::Failed, Some("provider down")),
                ended(provider_failed("provider down")),
            ],
            vec![
                user_row("one"),
                user_row("two"),
                failure("overloaded"),
                past(TurnEnd::Failed, Some(4)),
                user_row("three"),
                past(TurnEnd::TimeLimit, Some(4)),
                user_row("four"),
                failure("provider down"),
                past(TurnEnd::Failed, Some(4)),
            ],
            rested(failed("provider down")),
        ),
        (
            "a failed `/compact` after a failed turn",
            JobState::Failed,
            vec![
                user("one"),
                closed(PastEnd::Failed, Some("provider down")),
                ended(provider_failed("nothing to compact")),
            ],
            vec![
                user_row("one"),
                failure("provider down"),
                past(TurnEnd::Failed, Some(4)),
            ],
            rested(failed("nothing to compact")),
        ),
        (
            "a shell command after a turn the daemon's stop cut off",
            JobState::Interrupted,
            vec![user("one"), closed(PastEnd::Stopped, None), user("! ls")],
            vec![
                user_row("one"),
                past(TurnEnd::Stopped, Some(4)),
                user_row("! ls"),
            ],
            rested(Rest::Interrupted),
        ),
        (
            "a later turn the replay holds live",
            JobState::Cancelled,
            vec![
                user("one"),
                closed(PastEnd::Stopped, None),
                state(JobState::Running),
                user("two"),
                ended(TurnOutcome::Cancelled),
            ],
            vec![
                user_row("one"),
                past(TurnEnd::Stopped, Some(4)),
                user_row("two"),
                past(TurnEnd::Stopped, /*seconds*/ None),
            ],
            rested(Rest::Interrupted),
        ),
    ];
    for (name, job, replayed, rows, rest) in cases {
        let mut steps = vec![Step::Reset, Step::Attached(Vec::new(), job)];
        steps.extend(replayed);
        steps.push(Step::ReplayEnded);
        let mut expected = vec![DaemonView::Clear];
        expected.extend(rows);
        expected.push(rest);
        assert_eq!(map(steps), expected, "{name}");
    }
}

/// A write approval, request `id`.
fn approval(id: u64) -> InputRequest {
    InputRequest {
        id: InputRequestId(id),
        ask: Ask::Approval(ApprovalAsk {
            source: ApprovalSource::BuiltInTool {
                name: "write".into(),
            },
            operation: Operation::WritePath {
                path: PathBuf::from("notes.md"),
                scope: PathScope::Workspace,
            },
            reason: String::new(),
        }),
        tool_call: None,
        timeout: None,
        asker: Default::default(),
        subagent: None,
        told_starter: false,
        held_by: None,
    }
}

/// A question, request `id`, that the daemon answers at a timeout.
fn timed_question(id: u64) -> InputRequest {
    InputRequest {
        id: InputRequestId(id),
        ask: Ask::Question(QuestionAsk {
            title: "Colour".into(),
            reason: None,
            questions: vec![Question {
                id: "colour".into(),
                prompt: "Pick a colour".into(),
                header: None,
                choices: vec![Choice {
                    value: "red".into(),
                    label: "Red".into(),
                    description: None,
                }],
                selection: Selection::One,
                allow_other: false,
                help: None,
                default: None,
                required: true,
            }],
        }),
        tool_call: None,
        timeout: Some(InputTimeout {
            deadline_ms: 1,
            queued: false,
            answer: InputAnswer::Answers {
                answers: BTreeMap::from([("colour".to_owned(), vec!["red".to_owned()])]),
            },
            reason: "red keeps the build going".into(),
            assumption: Some("red keeps the build going".into()),
        }),
        asker: Default::default(),
        subagent: None,
        told_starter: false,
        held_by: None,
    }
}

fn requested(request: InputRequest) -> Step {
    Step::Event(SessionEvent::InputRequested {
        request: Box::new(request),
    })
}

fn resolved(id: u64, resolution: Resolution) -> Step {
    Step::Event(SessionEvent::InputResolved {
        id: InputRequestId(id),
        resolution,
    })
}

fn opened(request: InputRequest) -> DaemonView {
    DaemonView::InputOpened(Box::new(request))
}

// Covers: an input request shows once, whether it opened live or the replay
// left it open (listed by the attach, repeated by the replay, or neither),
// and never when the replay opened and closed it; one another client
// answered, the turn withdrew, or the daemon answered at its timeout closes
// with a notice, one the TUI answered closes silently, and a refused answer
// shows the request again only while it is still open. A queued timeout
// whose clock starts reaches the TUI with its deadline, and a question
// that moves to another holder shows as that holder's.
// Owner: tui daemon event mapping
#[test]
fn input_requests_show_once_and_close_as_resolved() {
    let held = InputRequest {
        timeout: None,
        ..timed_question(3)
    };
    let clocked = |id: u64, queued: bool, deadline_ms: u64| {
        let mut request = timed_question(id);
        if let Some(timeout) = request.timeout.as_mut() {
            timeout.queued = queued;
            timeout.deadline_ms = deadline_ms;
        }
        request
    };
    let started = |id: u64, deadline_ms: u64| SessionEvent::InputTimeoutStarted {
        id: InputRequestId(id),
        deadline_ms,
    };
    let held_by = |id: u64, holder: Option<&str>| InputRequest {
        held_by: holder.map(SessionId::new),
        told_starter: holder.is_some(),
        ..timed_question(id)
    };
    let moved = |id: u64, holder: Option<&str>| SessionEvent::InputHolderChanged {
        id: InputRequestId(id),
        held_by: holder.map(SessionId::new),
    };
    let cases = [
        (
            "a tail replaces stale requests and shows each still-open request once",
            vec![
                requested(approval(1)),
                requested(approval(2)),
                Step::Tail,
                Step::Attached(vec![approval(3)], JobState::WaitingForInput),
                resolved(1, Resolution::Answered),
                requested(approval(3)),
                requested(approval(4)),
                resolved(4, Resolution::Withdrawn),
                Step::ReplayEnded,
            ],
            vec![
                opened(approval(1)),
                opened(approval(2)),
                DaemonView::InputsReset,
                DaemonView::Turn(TurnState::WaitingForInput),
                opened(approval(3)),
            ],
        ),
        (
            "the replay leaves a request open: it shows once the replay ends",
            vec![
                Step::Attached(vec![approval(1)], JobState::WaitingForInput),
                requested(approval(1)),
                requested(approval(2)),
                Step::ReplayEnded,
            ],
            vec![
                DaemonView::Turn(TurnState::WaitingForInput),
                opened(approval(1)),
                opened(approval(2)),
            ],
        ),
        (
            "the replay opens and closes a request: it never shows",
            vec![
                Step::Attached(Vec::new(), JobState::Running),
                requested(approval(1)),
                resolved(1, Resolution::Answered),
                Step::ReplayEnded,
            ],
            vec![DaemonView::Turn(TurnState::Running)],
        ),
        (
            "a request held during the replay shows without its timeout",
            vec![
                Step::Attached(vec![timed_question(3)], JobState::WaitingForInput),
                Step::Event(SessionEvent::InputHeld {
                    id: InputRequestId(3),
                }),
                Step::ReplayEnded,
            ],
            vec![DaemonView::Turn(TurnState::WaitingForInput), opened(held)],
        ),
        (
            "a queued clock started during the replay shows its deadline; one started live is told",
            vec![
                Step::Attached(vec![clocked(3, true, 1)], JobState::WaitingForInput),
                Step::Event(started(3, 9)),
                Step::ReplayEnded,
                requested(clocked(4, true, 1)),
                Step::Event(started(4, 10)),
            ],
            vec![
                DaemonView::Turn(TurnState::WaitingForInput),
                opened(clocked(3, false, 9)),
                opened(clocked(4, true, 1)),
                DaemonView::InputTimeoutStarted {
                    id: InputRequestId(4),
                    deadline_ms: 10,
                },
            ],
        ),
        (
            "a question moved during the replay shows as its holder's; one moved live is told",
            vec![
                Step::Attached(
                    vec![held_by(3, Some("orchestrator"))],
                    JobState::WaitingForInput,
                ),
                Step::Event(moved(3, Some("lead"))),
                Step::ReplayEnded,
                requested(held_by(4, Some("lead"))),
                Step::Event(moved(4, None)),
            ],
            vec![
                DaemonView::Turn(TurnState::WaitingForInput),
                opened(held_by(3, Some("lead"))),
                opened(held_by(4, Some("lead"))),
                DaemonView::InputHolderChanged {
                    id: InputRequestId(4),
                    held_by: None,
                },
            ],
        ),
        (
            "live requests close as resolved elsewhere",
            vec![
                requested(approval(1)),
                requested(approval(1)),
                resolved(1, Resolution::Answered),
                requested(approval(2)),
                resolved(2, Resolution::Withdrawn),
                requested(timed_question(3)),
                resolved(3, Resolution::TimedOut),
            ],
            vec![
                opened(approval(1)),
                DaemonView::InputClosed {
                    id: InputRequestId(1),
                    notice: "another client answered the approval".into(),
                },
                opened(approval(2)),
                DaemonView::InputClosed {
                    id: InputRequestId(2),
                    notice: "the turn withdrew the approval".into(),
                },
                opened(timed_question(3)),
                DaemonView::InputClosed {
                    id: InputRequestId(3),
                    notice: "no answer in time; the agent carries on: red keeps the build going"
                        .into(),
                },
            ],
        ),
        (
            "a request the TUI answered closes silently",
            vec![
                requested(approval(1)),
                Step::Answering(InputRequestId(1)),
                resolved(1, Resolution::Answered),
            ],
            vec![opened(approval(1))],
        ),
        (
            "a refused answer asks again; one no longer open does not",
            vec![
                requested(approval(1)),
                Step::Answering(InputRequestId(1)),
                Step::Refused(
                    InputRequestId(1),
                    AnswerRefusal::Failed("the daemon is busy".into()),
                ),
                requested(approval(2)),
                Step::Answering(InputRequestId(2)),
                Step::Refused(InputRequestId(2), AnswerRefusal::NotOpen),
                resolved(2, Resolution::Answered),
            ],
            vec![
                opened(approval(1)),
                DaemonView::Error("could not answer the request: the daemon is busy".into()),
                opened(approval(1)),
                opened(approval(2)),
                DaemonView::Error("could not answer the request: it is no longer open".into()),
            ],
        ),
    ];

    for (name, steps, expected) in cases {
        assert_eq!(map(steps), expected, "{name}");
    }
}
