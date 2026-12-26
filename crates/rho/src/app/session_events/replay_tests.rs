use std::{path::Path, sync::Arc};

use pretty_assertions::assert_eq;
use rho_protocol::{
    CardTone, CompactionCounts, CompactionId, CompactionStatus, ContentBlock, MessageId,
    MessageOrigin, PlanEntry, PlanStatus, RhoNotice, SessionEvent as WireEvent, SubagentRef,
    ToolCallId, ToolCallUpdate, ToolContent, ToolKind, ToolStatus,
};
use rho_sdk::{
    model::{self, AbortedAssistant, AssistantMessage, Message, ToolResult},
    tool::{ToolMetadata, ToolOutput},
    ContextEstimate, RunEvent, ToolCompletion, ToolExecution, UserInput,
};
use serde_json::json;

use super::{Boundary, SavedTranscript, SavedTurn, TurnEvents};
use crate::{
    agent::{AgentCapabilities, ToolCapability},
    app::{
        attach::TextView,
        session_events::{
            test_support::{
                canonical_messages, closed, finished, opened, origin, rendered, shell_call, text,
                updated, without_display, Placement,
            },
            CallIds, FeedEvent, LiveEvents, RESUME_NOTE,
        },
        session_runtime::{InsertedMessage, SessionEvent, SessionTools, TurnKeys},
    },
    config::Config,
    diagnostics::RuntimeDiagnostics,
    display_transcript::{DisplayRow, DisplayTranscript, INSTRUCTIONS_UPDATED},
    session::{
        settled_turn::{TurnEnd, TurnMark, TurnSave},
        tree::{DisplayMarks, ProjectedMessage, SubagentLink},
    },
    tools::{
        sdk_registry::{AppToolSet, ToolSetOptions},
        todo::{TodoItem, TodoList, TodoStatus},
    },
};

/// `messages` as display rows, each saved as its own row.
fn saved_rows(messages: &[Message]) -> Vec<ProjectedMessage> {
    messages
        .iter()
        .enumerate()
        .map(|(row, message)| ProjectedMessage {
            in_turn: true,
            message_origin: None,
            output: None,
            origin: Some(origin(row)),
            message: message.clone(),
            saved_at: None,
            key: None,
            turn_end: None,
            settled: None,
            subagent: None,
        })
        .collect()
}

/// The events a client that resets replays once `messages` saved as one
/// turn with the tools of `tool_set`.
fn replay_with(tool_set: &AppToolSet, messages: &[Message]) -> Vec<WireEvent> {
    let mut transcript = SavedTranscript::default();
    transcript.push(SavedTurn::capture(
        &saved_rows(messages),
        Path::new("/work"),
        SessionTools::of_tool_set_for_tests(tool_set),
        &mut CallIds::default(),
    ));
    transcript.events().map(|event| event.event).collect()
}

fn replay_messages(messages: &[Message]) -> Vec<WireEvent> {
    replay_with(&AppToolSet::disabled(), messages)
}

/// What a replay renders of `messages` saved as one turn, and what it
/// sends: before and after [`FinishedCalls`] joins each finished call's open
/// and result. Before, each open goes as its call opens, as live sends it.
fn replay_stages(messages: &[Message]) -> (Vec<FeedEvent>, Vec<FeedEvent>) {
    let tool_set = AppToolSet::disabled();
    let mut transcript = SavedTranscript::default();
    transcript.push(SavedTurn::capture(
        &saved_rows(messages),
        Path::new("/work"),
        SessionTools::of_tool_set_for_tests(&tool_set),
        &mut CallIds::default(),
    ));
    let joined: Vec<_> = transcript.events().collect();
    assert_eq!(joined.len(), transcript.len());
    (
        TurnEvents::new(Arc::clone(&transcript.turns[0])).collect(),
        joined,
    )
}

/// What a replay renders of `messages` saved as one turn, before
/// [`FinishedCalls`] joins each finished call's open and result.
fn rendered_rows(messages: &[Message]) -> Vec<FeedEvent> {
    replay_stages(messages).0
}

fn wire(events: Vec<FeedEvent>) -> Vec<WireEvent> {
    events.into_iter().map(|event| event.event).collect()
}

fn call_block(id: &str) -> model::ContentBlock {
    model::ContentBlock::ToolCall(shell_call(id, "ls"))
}

fn saved_id(row: usize, part: u32) -> MessageId {
    MessageId::new(format!("saved-node-{row}-{part}"))
}

fn user(message: MessageId, text: &str) -> WireEvent {
    WireEvent::UserMessage {
        message,
        content: vec![ContentBlock::Text { text: text.into() }],
        steer: None,
    }
}

fn saved_agent(message: MessageId, text: &str) -> WireEvent {
    WireEvent::AgentMessageChunk {
        message,
        text: text.into(),
    }
}

fn image() -> model::ImageContent {
    model::ImageContent {
        data: "YWJj".into(),
        mime_type: "image/png".into(),
    }
}

fn image_content() -> ToolContent {
    ToolContent::Image {
        mime_type: "image/png".into(),
        data: "YWJj".into(),
    }
}

fn background_transcript() -> DisplayTranscript {
    DisplayTranscript(vec![DisplayRow::Notice("Background done\nall good".into())])
}

/// The conversation both the replay and the agreement tests use, as saved.
fn saved_conversation() -> Vec<Message> {
    vec![
        Message::user_text("list files"),
        Message::Assistant(
            vec![
                model::ContentBlock::Text("Let me look.".into()),
                call_block("call-1"),
            ]
            .into(),
        ),
        Message::ToolResult(ToolResult::succeeded("call-1", "a.rs").into()),
        background_transcript().display_message(),
        Message::assistant_text("Found a.rs."),
    ]
}

// Covers: a saved conversation replays whole messages with ids from the
// rows they were saved in, a finished call with its provider id as one
// event at its result, and a background result's rows as cards, in saved
// order.
// Owner: session event replay
#[test]
fn a_saved_conversation_replays_messages_calls_and_cards() {
    assert_eq!(
        without_display(replay_messages(&saved_conversation())),
        vec![
            user(saved_id(0, 0), "list files"),
            saved_agent(saved_id(1, 0), "Let me look."),
            finished("call-1", "ls", ToolStatus::Completed, vec![text("a.rs")]),
            WireEvent::Card {
                title: "Background done".into(),
                markdown: "all good".into(),
                plain: "all good".into(),
                tone: CardTone::Neutral,
                display: None,
            },
            saved_agent(saved_id(4, 0), "Found a.rs."),
        ]
    );
}

// Covers: a transcript's boundaries fall after each saved row, but not a
// row whose call open waits for its result row, which goes out later, and
// the turn's last row's falls at the turn's end; a resume starts at its
// entry's boundary, and a row with none resumes nothing. A boundary placed
// before a row's events all went out would make a resumed client skip them.
// Owner: session event replay
#[test]
fn a_transcript_marks_where_its_replay_passes_each_saved_row() {
    let tool_set = AppToolSet::disabled();
    let mut transcript = SavedTranscript::default();
    for _ in 0..2 {
        transcript.push(SavedTurn::capture(
            &saved_rows(&saved_conversation()),
            Path::new("/work"),
            SessionTools::of_tool_set_for_tests(&tool_set),
            &mut CallIds::default(),
        ));
    }
    let boundary = |index, row: usize| Boundary {
        index,
        entry: rho_protocol::EntryId::new(format!("node/{row}")),
    };

    // Each turn sends the user message, the agent's text, the call once
    // its result came, the card, and the agent's answer. Both turns save
    // the same rows, so the same entries; only their boundaries move.
    let turn = [
        boundary(1, 0),
        boundary(3, 2),
        boundary(4, 3),
        boundary(5, 4),
    ];
    let expected: Vec<_> = turn
        .iter()
        .cloned()
        .chain(turn.iter().map(|b| Boundary {
            index: b.index + 5,
            entry: b.entry.clone(),
        }))
        .collect();
    assert_eq!(transcript.boundaries(), expected);
    assert_eq!(transcript.final_entry(), Some(expected[7].entry.clone()));
    let all: Vec<_> = transcript.events().map(|event| event.event).collect();
    let from_second_turn_card: Vec<_> =
        transcript.events_from(8).map(|event| event.event).collect();
    assert_eq!(from_second_turn_card, all[8..]);
    assert_eq!(
        transcript.start_of(&boundary(0, 1).entry),
        None,
        "the row whose call waited"
    );

    // A load that finds no result for the call adds an interrupted one,
    // which no row saved: the call's row ends where that settles it.
    let mut rows = saved_rows(&saved_conversation());
    rows[2].origin = None;
    rows[2].message = Message::ToolResult(ToolResult::interrupted("call-1").into());
    let mut reloaded = SavedTranscript::default();
    reloaded.push(SavedTurn::capture(
        &rows,
        Path::new("/work"),
        SessionTools::of_tool_set_for_tests(&tool_set),
        &mut CallIds::default(),
    ));
    assert_eq!(
        reloaded.boundaries(),
        [
            boundary(1, 0),
            boundary(3, 1),
            boundary(4, 3),
            boundary(5, 4)
        ]
    );
}

// Covers: a compaction replays where its row sits as the completed
// compaction event a live one ends with, carrying its counts, under an id
// from its row that stays the same on every load, rather than as agent text
// a markdown client runs together into one line; the line that it updated
// the session's instructions replays as the notice it was live, not a card.
// Owner: session event replay
#[test]
fn a_saved_compaction_replays_as_a_completed_compaction() {
    let counts = CompactionCounts {
        previous_messages: 263,
        current_messages: 65,
        previous_tokens: 247_276,
        current_tokens: 54_798,
        cost_usd_micros: Some(12_345),
    };
    assert_eq!(
        replay_messages(&[
            Message::user_text("long talk"),
            DisplayTranscript(vec![DisplayRow::Compaction(counts)]).display_message(),
            DisplayTranscript(vec![DisplayRow::InstructionsUpdated]).display_message(),
            Message::user_text("after"),
        ]),
        vec![
            user(saved_id(0, 0), "long talk"),
            WireEvent::Compaction {
                id: CompactionId::new("saved-compaction-node-1"),
                status: CompactionStatus::Completed { counts },
            },
            WireEvent::Notice {
                text: INSTRUCTIONS_UPDATED.into(),
            },
            user(saved_id(3, 0), "after"),
        ]
    );
}

// Covers: a client sees the same conversation live and replayed: the same
// messages (the user message under the same id), the same cards and the
// same calls, drawn with the same TUI cards, apart from how live text was
// chunked, the usage only live steps report, and the finished calls a
// replay joins (`held_opens_show_as_the_opens_and_results_did`).
// Owner: session event live and replay mapping
#[test]
fn live_and_replayed_turns_agree() {
    let tool_set = AppToolSet::disabled();
    let mut live = LiveEvents::new(
        Path::new("/work"),
        SessionTools::of_tool_set_for_tests(&tool_set),
        /*configured_window*/ None,
    );
    live.prompt(&UserInput::text("list files"), /*origin*/ None);
    let step = || {
        SessionEvent::Run(RunEvent::StepStarted {
            step: 0,
            context_estimate: ContextEstimate::from_estimated_tokens(10),
        })
    };
    let delta = |text: &str| SessionEvent::Run(RunEvent::AssistantTextDelta { text: text.into() });
    let call_id = rho_sdk::ToolCallId::from_string("call-1").unwrap();
    let events = [
        SessionEvent::MessageInserted(InsertedMessage::Saved(origin(0))),
        SessionEvent::RunStarted {
            keys: TurnKeys::for_tests("turn"),
        },
        step(),
        delta("Let me "),
        delta("look."),
        SessionEvent::Run(RunEvent::ToolProposed {
            call: shell_call("call-1", "ls"),
        }),
        SessionEvent::Run(RunEvent::ToolStarted {
            call_id: call_id.clone(),
            name: "bash".into(),
            metadata: ToolMetadata::new(),
            execution: ToolExecution::Attached,
        }),
        SessionEvent::Run(RunEvent::ToolFinished {
            call_id,
            result: ToolCompletion::Completed(ToolOutput::text("a.rs")),
        }),
        SessionEvent::BoundaryApplied {
            transcript: background_transcript(),
        },
        step(),
        delta("Found "),
        delta("a.rs."),
        SessionEvent::RunClosed,
        SessionEvent::RunFinished {
            context: ContextEstimate::from_estimated_tokens(10),
        },
    ];
    let live_events: Vec<_> = events
        .iter()
        .flat_map(|event| live.map(event))
        .map(|event| event.event)
        .collect();
    let replayed = wire(rendered_rows(&saved_conversation()));

    let users = |events: &[WireEvent]| -> Vec<WireEvent> {
        events
            .iter()
            .filter(|event| matches!(event, WireEvent::UserMessage { .. }))
            .cloned()
            .collect()
    };
    assert_eq!(users(&live_events), users(&replayed));
    let live_conversation = live_events
        .into_iter()
        .filter(|event| !matches!(event, WireEvent::Usage { .. } | WireEvent::ProviderRequest))
        .collect();
    assert_eq!(
        canonical_messages(merged_chunks(live_conversation)),
        canonical_messages(replayed)
    );
}

/// What `rho attach` prints of `events`.
fn attach_text(events: &[WireEvent]) -> String {
    let mut out = Vec::new();
    let mut view = TextView::new(&mut out, std::io::sink());
    for event in events {
        view.show(event).unwrap();
    }
    drop(view);
    String::from_utf8(out).unwrap()
}

// Covers: a finished call replays as one event, and every client shows the
// replay as it showed the one that sent each open as its call opened:
// wherever it places a call (its first event, where it closes), and in
// `rho attach`'s text, which prints a title line at the first and a
// failure line at the close.
// Owner: session event replay
#[test]
fn held_opens_show_as_the_opens_and_results_did() {
    let ok = |id: &str| Message::ToolResult(ToolResult::succeeded(id, format!("{id}.rs")).into());
    let failed = |id: &str| Message::ToolResult(ToolResult::failed(id, "denied").into());
    let assistant = |blocks: Vec<model::ContentBlock>| Message::Assistant(blocks.into());
    let said = |text: &str| model::ContentBlock::Text(text.into());
    let reasoned = Message::assistant(AssistantMessage {
        reasoning_summary: Some("why".into()),
        ..AssistantMessage::from_content(vec![said("before"), call_block("a"), said("after")])
    });
    // Each conversation, and how many of its calls go as one event.
    let cases = [
        (
            vec![
                Message::user_text("look"),
                assistant(vec![said("Both."), call_block("a"), call_block("b")]),
                ok("a"),
                failed("b"),
                assistant(vec![call_block("c"), model::ContentBlock::Image(image())]),
                ok("c"),
            ],
            3,
        ),
        // A failure line printed before the next call's title would pass it.
        (
            vec![
                assistant(vec![call_block("a"), call_block("b")]),
                failed("a"),
                ok("b"),
            ],
            0,
        ),
        // A call placed where it closes would pass the call opened before it.
        (
            vec![
                assistant(vec![call_block("a"), call_block("b")]),
                ok("b"),
                ok("a"),
            ],
            0,
        ),
        (
            vec![
                assistant(vec![call_block("a"), said("between"), call_block("b")]),
                failed("b"),
                ok("a"),
            ],
            1,
        ),
        (vec![reasoned, ok("a")], 0),
        (
            vec![
                assistant(vec![call_block("reused")]),
                assistant(vec![call_block("reused")]),
                failed("reused"),
                assistant(vec![call_block("left")]),
                ok("orphan"),
            ],
            1,
        ),
    ];
    for (messages, merged) in cases {
        let (before, joined) = replay_stages(&messages);
        let sent = wire(before);
        let held = wire(joined);
        for placement in [Placement::FirstEvent, Placement::Close] {
            assert_eq!(
                rendered(held.clone(), placement),
                rendered(sent.clone(), placement),
                "{placement:?} {messages:?}"
            );
        }
        assert_eq!(attach_text(&held), attach_text(&sent), "{messages:?}");
        assert_eq!(sent.len() - held.len(), merged, "{messages:?}");
    }
}

// Covers: a message keeps its id live and replayed: the reasoning, each
// stretch of a reply's text (every chunk of one under one id, text after a
// call a new message, whether or not the call showed yet), a steer whether
// its record or its application reaches the daemon first, and the next
// step's reply, once saved under the keys the turn's saves give them.
// Owner: session event live and replay mapping
#[test]
fn a_message_keeps_its_live_id_when_replayed() {
    let turn = TurnKeys::for_tests("turn");
    let step = |step| {
        SessionEvent::Run(RunEvent::StepStarted {
            step,
            context_estimate: ContextEstimate::from_estimated_tokens(10),
        })
    };
    let delta = |text: &str| SessionEvent::Run(RunEvent::AssistantTextDelta { text: text.into() });
    let steer = rho_sdk::SteeringId::new();
    let applied = SessionEvent::Run(RunEvent::SteeringApplied {
        ids: vec![steer.clone()],
    });
    let call_id = rho_sdk::ToolCallId::from_string("call-1").unwrap();
    let first_step = |call_arguments: &str| {
        [
            SessionEvent::MessageInserted(InsertedMessage::Saved(origin(0))),
            SessionEvent::RunStarted { keys: turn.clone() },
            step(1),
            SessionEvent::Run(RunEvent::ReasoningDelta { text: "why".into() }),
            delta("Let me "),
            delta("look."),
            SessionEvent::Run(RunEvent::ToolCallUpdated {
                index: 0,
                id: Some("call-1".into()),
                name: Some("bash".into()),
                arguments_delta: call_arguments.into(),
            }),
            delta(" Then "),
            delta("this."),
            SessionEvent::Run(RunEvent::ToolProposed {
                call: shell_call("call-1", "ls"),
            }),
            SessionEvent::Run(RunEvent::ToolStarted {
                call_id: call_id.clone(),
                name: "bash".into(),
                metadata: ToolMetadata::new(),
                execution: ToolExecution::Attached,
            }),
            SessionEvent::Run(RunEvent::ToolFinished {
                call_id: call_id.clone(),
                result: ToolCompletion::Completed(ToolOutput::text("a.rs")),
            }),
        ]
    };
    let next_step = [
        step(2),
        delta("Found "),
        delta("a.rs."),
        SessionEvent::RunClosed,
        SessionEvent::RunFinished {
            context: ContextEstimate::from_estimated_tokens(10),
        },
    ];
    let reply = AssistantMessage {
        reasoning_summary: Some("why".into()),
        ..AssistantMessage::from_content(vec![
            model::ContentBlock::Text("Let me look.".into()),
            call_block("call-1"),
            model::ContentBlock::Text(" Then this.".into()),
        ])
    };
    let mut saved = saved_rows(&[
        Message::user_text("list files"),
        Message::assistant(reply),
        Message::ToolResult(ToolResult::succeeded("call-1", "a.rs").into()),
        Message::user_text("use tabs"),
        Message::assistant(AssistantMessage::from_content(vec![
            model::ContentBlock::Text("Found a.rs.".into()),
        ])),
    ]);
    saved[1].key = Some(turn.reply(1));
    saved[3].key = Some(turn.steer(1));
    saved[4].key = Some(turn.reply(2));
    let tool_set = AppToolSet::disabled();
    let tools = || SessionTools::of_tool_set_for_tests(&tool_set);
    let mut transcript = SavedTranscript::default();
    transcript.push(SavedTurn::capture(
        &saved,
        Path::new("/work"),
        tools(),
        &mut CallIds::default(),
    ));
    let replayed = messages(transcript.events().map(|event| event.event).collect());

    for (name, call_arguments, recorded_first) in [
        (
            "a call shown as it streams; a steer recorded before it applies",
            r#"{"command":"ls"}"#,
            true,
        ),
        (
            "a call not shown until it starts; a steer applied before the daemon records it",
            "",
            false,
        ),
    ] {
        let mut live =
            LiveEvents::new(Path::new("/work"), tools(), /*configured_window*/ None);
        live.prompt(&UserInput::text("list files"), /*origin*/ None);
        let mut events: Vec<_> = first_step(call_arguments)
            .iter()
            .flat_map(|event| live.map(event))
            .map(|event| event.event)
            .collect();
        if recorded_first {
            live.steered(
                steer.clone(),
                &UserInput::text("use tabs"),
                /*origin*/ None,
            );
            events.extend(live.map(&applied).into_iter().map(|event| event.event));
        } else {
            events.extend(live.map(&applied).into_iter().map(|event| event.event));
            live.steered(
                steer.clone(),
                &UserInput::text("use tabs"),
                /*origin*/ None,
            );
        }
        events.extend(
            next_step
                .iter()
                .flat_map(|event| live.map(event))
                .map(|event| event.event),
        );
        assert_eq!(messages(events), replayed, "{name}");
    }
}

/// The messages of `events`: each one's kind, id and whole text, its
/// chunks joined.
fn messages(events: Vec<WireEvent>) -> Vec<(&'static str, MessageId, String)> {
    merged_chunks(events)
        .into_iter()
        .filter_map(|event| match event {
            WireEvent::UserMessage {
                message, content, ..
            } => {
                let text = content
                    .into_iter()
                    .map(|block| match block {
                        ContentBlock::Text { text } => text,
                        other => panic!("unexpected block {other:?}"),
                    })
                    .collect();
                Some(("user", message, text))
            }
            WireEvent::AgentMessageChunk { message, text } => Some(("agent", message, text)),
            WireEvent::ThoughtChunk { message, text } => Some(("thought", message, text)),
            _ => None,
        })
        .collect()
}

/// `events` with consecutive chunks of one message joined into one.
fn merged_chunks(events: Vec<WireEvent>) -> Vec<WireEvent> {
    let mut merged: Vec<WireEvent> = Vec::new();
    for event in events {
        let extends_last = match (merged.last_mut(), &event) {
            (
                Some(WireEvent::AgentMessageChunk { message, text }),
                WireEvent::AgentMessageChunk {
                    message: next,
                    text: more,
                },
            )
            | (
                Some(WireEvent::ThoughtChunk { message, text }),
                WireEvent::ThoughtChunk {
                    message: next,
                    text: more,
                },
            ) if message == next => {
                text.push_str(more);
                true
            }
            _ => false,
        };
        if !extends_last {
            merged.push(event);
        }
    }
    merged
}

// Covers: parallel calls keep their ids and order, a result lands on its own
// call whatever order results arrive in, and its images follow its output.
// Owner: session event replay
#[test]
fn replay_pairs_out_of_order_results_with_their_images() {
    for (result, status) in [
        (ToolResult::succeeded("b", "output"), ToolStatus::Completed),
        (ToolResult::failed("b", "output"), ToolStatus::Failed),
    ] {
        let messages = vec![
            Message::user_text("read images"),
            Message::Assistant(
                vec![
                    call_block("a"),
                    model::ContentBlock::Text("between".into()),
                    call_block("b"),
                ]
                .into(),
            ),
            Message::ToolResult(result.with_images(vec![image()]).into()),
            Message::ToolResult(ToolResult::succeeded("a", String::new()).into()),
        ];
        assert_eq!(
            without_display(replay_messages(&messages)),
            vec![
                user(saved_id(0, 0), "read images"),
                opened("a", "ls"),
                saved_agent(saved_id(1, 0), "between"),
                finished("b", "ls", status, vec![text("output"), image_content()]),
                updated("a", ToolStatus::Completed, Vec::new()),
            ]
        );
    }
}

// Covers: history a killed process left without results does not leave
// calls running, whichever kind of assistant message holds them, and a
// result without its call still opens a complete card.
// Owner: session event replay
#[test]
fn replay_closes_incomplete_calls_and_opens_orphan_results() {
    for message in [
        Message::Assistant(vec![call_block("a")].into()),
        Message::EnrichedAssistant(Arc::new(AssistantMessage::from_content(vec![call_block(
            "a",
        )]))),
        Message::AbortedAssistant(Arc::new(AbortedAssistant {
            content: vec![call_block("a")],
            ..Default::default()
        })),
    ] {
        assert_eq!(
            without_display(replay_messages(&[message])),
            vec![opened("a", "ls"), closed("a")]
        );
    }
    for (result, status) in [
        (
            ToolResult::succeeded("orphan", "output"),
            ToolStatus::Completed,
        ),
        (ToolResult::failed("orphan", "output"), ToolStatus::Failed),
    ] {
        assert_eq!(
            without_display(replay_messages(&[Message::ToolResult(result.into())])),
            vec![WireEvent::tool_call(ToolCallUpdate {
                id: ToolCallId::new("orphan"),
                title: Some("tool".into()),
                kind: Some(ToolKind::Other),
                status: Some(status),
                raw_input: None,
                content: Some(vec![text("output")]),
                locations: None,
                display: None,
            })]
        );
    }
}

// Covers: a saved result shows how its call ended live: one a cancelled
// turn interrupted `cancelled`, as live closed it; an interruption in a turn
// that failed, or one a load or an earlier rho saved, and a real failure in
// a cancelled turn, `failed`.
// Owner: session event replay
#[test]
fn a_saved_result_replays_how_its_call_ended() {
    let interrupted = ToolResult::interrupted("a");
    let denied = ToolResult::failed("a", "denied");
    let done = ToolResult::succeeded("a", "done");
    let cases = [
        (
            Some(TurnEnd::Cancelled),
            &interrupted,
            ToolStatus::Cancelled,
        ),
        (Some(TurnEnd::TimedOut), &interrupted, ToolStatus::Cancelled),
        (Some(TurnEnd::Failed), &interrupted, ToolStatus::Failed),
        (Some(TurnEnd::Unknown), &interrupted, ToolStatus::Failed),
        (None, &interrupted, ToolStatus::Failed),
        (Some(TurnEnd::Cancelled), &denied, ToolStatus::Failed),
        (Some(TurnEnd::Cancelled), &done, ToolStatus::Completed),
    ];
    for (turn_end, result, status) in cases {
        // A step's save holds the call; the turn's settling save, the result.
        let mut rows = saved_rows(&[
            Message::Assistant(vec![call_block("a")].into()),
            Message::ToolResult(result.clone().into()),
        ]);
        rows[1].turn_end = turn_end;
        let mut transcript = SavedTranscript::default();
        transcript.push(SavedTurn::capture(
            &rows,
            Path::new("/work"),
            SessionTools::of_tool_set_for_tests(&AppToolSet::disabled()),
            &mut CallIds::default(),
        ));
        // A cancelled call stays opened, then updated: rho-ui shows
        // `cancelled` only on a call it saw running.
        let sent = if status == ToolStatus::Cancelled {
            vec![
                opened("a", "ls"),
                updated("a", status, vec![text(&result.content)]),
            ]
        } else {
            vec![finished("a", "ls", status, vec![text(&result.content)])]
        };
        assert_eq!(
            without_display(transcript.events().map(|event| event.event).collect()),
            sent,
            "{turn_end:?} {result:?}"
        );
    }
}

// Covers: a replayed event carries when the row it shows was saved, and a
// call the replay closes itself, superseded or left open at the end,
// carries no time. A miss dates a closing the session never saved at the
// next row's time.
// Owner: session event replay
#[test]
fn replayed_events_carry_their_rows_time_and_closings_none() {
    let rows: Vec<_> = [
        (1_000, Message::Assistant(vec![call_block("reused")].into())),
        (2_000, Message::Assistant(vec![call_block("reused")].into())),
    ]
    .into_iter()
    .enumerate()
    .map(|(row, (saved_at, message))| ProjectedMessage {
        in_turn: true,
        message_origin: None,
        output: None,
        origin: Some(origin(row)),
        message,
        saved_at: Some(saved_at),
        key: None,
        turn_end: None,
        settled: None,
        subagent: None,
    })
    .collect();
    let mut transcript = SavedTranscript::default();
    transcript.push(SavedTurn::capture(
        &rows,
        Path::new("/work"),
        SessionTools::of_tool_set_for_tests(&AppToolSet::disabled()),
        &mut CallIds::default(),
    ));

    let (events, times): (Vec<_>, Vec<_>) = transcript
        .events()
        .map(|event| (event.event, event.at))
        .unzip();
    assert_eq!(
        (without_display(events), times),
        (
            vec![
                opened("reused", "ls"),
                closed("reused"),
                opened("reused#2", "ls"),
                closed("reused#2"),
            ],
            vec![Some(1_000), None, Some(2_000), None],
        )
    );
}

// Covers: a provider id reused across turns opens a new call rather than
// updating the earlier one, an unfinished occurrence it supersedes closes,
// and later results and end-of-history closing reach the newest call.
// Owner: session event replay
#[test]
fn replay_gives_reused_provider_ids_their_own_calls() {
    let messages = vec![
        Message::Assistant(vec![call_block("reused")].into()),
        Message::Assistant(vec![call_block("reused")].into()),
        Message::ToolResult(
            ToolResult::failed("reused", "second output")
                .with_images(vec![image()])
                .into(),
        ),
        Message::Assistant(vec![call_block("reused")].into()),
    ];
    assert_eq!(
        without_display(replay_messages(&messages)),
        vec![
            opened("reused", "ls"),
            closed("reused"),
            finished(
                "reused#2",
                "ls",
                ToolStatus::Failed,
                vec![text("second output"), image_content()]
            ),
            opened("reused#3", "ls"),
            closed("reused#3"),
        ]
    );
}

// Covers: replayed messages split where live ones do (text after a tool
// call, a reasoning summary), come in live order (the summary before the
// text it led to), and take ids from their saved row, so equal text saved
// twice is two messages.
// Owner: session event replay
#[test]
fn replayed_messages_split_where_live_ones_do() {
    let assistant = AssistantMessage {
        reasoning_summary: Some("why".into()),
        ..AssistantMessage::from_content(vec![
            model::ContentBlock::Text("before".into()),
            call_block("a"),
            model::ContentBlock::Text("after".into()),
            model::ContentBlock::Text(" more".into()),
        ])
    };
    let messages = vec![
        Message::user_text("continue"),
        Message::assistant(assistant),
        Message::ToolResult(ToolResult::succeeded("a", String::new()).into()),
        Message::user_text("continue"),
    ];
    assert_eq!(
        without_display(replay_messages(&messages)),
        vec![
            user(saved_id(0, 0), "continue"),
            WireEvent::ThoughtChunk {
                message: saved_id(1, 0),
                text: "why".into(),
            },
            saved_agent(saved_id(1, 1), "before"),
            opened("a", "ls"),
            saved_agent(saved_id(1, 2), "after more"),
            updated("a", ToolStatus::Completed, Vec::new()),
            user(saved_id(3, 0), "continue"),
        ]
    );
}

// Covers: a replayed call of a registered tool gets the kind its tool
// reports at start, as a live call does, including a tool that builds its
// metadata while preparing (`sessions`); an unknown tool stays `other`.
// Owner: session event replay; saved history keeps no tool metadata.
#[test]
fn replayed_calls_take_their_kind_from_the_session_tools() {
    let config = Config::default();
    let tool_set = AppToolSet::new(
        &config,
        RuntimeDiagnostics::new(&config),
        ToolSetOptions::new(AgentCapabilities::new(
            [
                ToolCapability::ReadFile,
                ToolCapability::Grep,
                ToolCapability::Sessions,
            ]
            .into(),
        )),
    );
    let call = |id: &str, name: &str, arguments| {
        model::ContentBlock::ToolCall(model::ToolCall::new(id.into(), name.into(), arguments))
    };
    let messages = [Message::assistant(AssistantMessage::from_content(vec![
        call("a", "read_file", json!({"path": "src/lib.rs"})),
        call("b", "grep", json!({"pattern": "fn main"})),
        call("s", "sessions", json!({"action": "search", "query": "x"})),
        call("c", "not_a_tool", json!({})),
    ]))];
    let kinds: Vec<_> = replay_with(&tool_set, &messages)
        .into_iter()
        .filter_map(|event| match event {
            WireEvent::ToolCall(update) => update.kind,
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            ToolKind::Read,
            ToolKind::Search,
            ToolKind::Other,
            ToolKind::Other
        ]
    );
}

// Covers: a sessions call's title names its action and target without the
// card header's tense verb: a new session by its quoted first prompt and
// the agent it runs as, though its card's header leads with the agent.
// Owner: session event titles, through the registered sessions tool.
#[test]
fn sessions_calls_are_titled_by_action_and_target() {
    let config = Config::default();
    let tool_set = AppToolSet::new(
        &config,
        RuntimeDiagnostics::new(&config),
        ToolSetOptions::new(AgentCapabilities::new([ToolCapability::Sessions].into())),
    );
    let call = |id: &str, arguments| {
        model::ContentBlock::ToolCall(model::ToolCall::new(
            id.into(),
            "sessions".into(),
            arguments,
        ))
    };
    let messages = [Message::assistant(AssistantMessage::from_content(vec![
        call(
            "a",
            json!({"action": "new", "workspace": "/w", "prompt": "Fix it\nthen test"}),
        ),
        call(
            "b",
            json!({"action": "new", "workspace": "/w", "prompt": "Port it", "agent": "worker"}),
        ),
        call(
            "c",
            json!({"action": "wait", "session": "1a2b3c4d-0000-4000-8000-000000000000"}),
        ),
    ]))];
    let titles: Vec<_> = replay_with(&tool_set, &messages)
        .into_iter()
        .filter_map(|event| match event {
            WireEvent::ToolCall(update) => update.title,
            _ => None,
        })
        .collect();
    assert_eq!(
        titles,
        [
            "new \"Fix it\"",
            "new \"Port it\" (worker)",
            "wait 1a2b3c4d"
        ]
    );
}

// Covers: a process call's title says what it runs, as a shell call's does:
// a start is titled by its bare command, which Zed shows as an execute
// card's command, and a poll or stop names the process it acts on. Replay
// and live calls share the title, from the metadata the real tool reports.
// Owner: session event replay titles, through the registered process tool
#[test]
fn process_call_titles_name_what_they_run() {
    let config = Config::default();
    let tool_set = AppToolSet::new(
        &config,
        RuntimeDiagnostics::new(&config),
        ToolSetOptions::new(AgentCapabilities::new([ToolCapability::Process].into())),
    );
    let call = |id: &str, arguments| {
        model::ContentBlock::ToolCall(model::ToolCall::new(id.into(), "process".into(), arguments))
    };
    let command = "cd /work/app && .venv/bin/python -m unittest tests.test_app";
    let messages = [Message::assistant(AssistantMessage::from_content(vec![
        call("a", json!({"action": "start", "command": command})),
        call("b", json!({"action": "poll", "process_id": "process-1"})),
        call("c", json!({"action": "stop", "process_id": "process-1"})),
    ]))];
    let titles: Vec<_> = replay_with(&tool_set, &messages)
        .into_iter()
        .filter_map(|event| match event {
            // Only a call's opening carries its title; replay then closes
            // these result-less calls with status-only updates.
            WireEvent::ToolCall(update) => update.title.map(|title| (update.kind, title)),
            _ => None,
        })
        .collect();
    assert_eq!(
        titles,
        vec![
            (Some(ToolKind::Execute), command.to_owned()),
            (
                Some(ToolKind::Execute),
                "process(poll process-1)".to_owned()
            ),
            (
                Some(ToolKind::Execute),
                "process(stop process-1)".to_owned()
            ),
        ]
    );
}

// Covers: a replay ends with the session's checklist, so a client that
// attaches sees the plan the live mapper counts as sent.
// Owner: session event replay
#[test]
fn replay_ends_with_the_current_plan() {
    let tool_set = AppToolSet::disabled();
    tool_set.todo_state().replace(Some(TodoList {
        todos: vec![TodoItem {
            content: "read".into(),
            status: TodoStatus::InProgress,
        }],
    }));
    assert_eq!(
        replay_with(&tool_set, &[Message::user_text("go")]),
        vec![
            user(saved_id(0, 0), "go"),
            WireEvent::Plan {
                entries: vec![PlanEntry {
                    content: "read".into(),
                    status: PlanStatus::InProgress,
                }],
            },
        ]
    );
}

// Covers: replaying the saved rows again after a turn that saved nothing
// yields nothing, so the daemon keeps that turn's live events in resets
// instead of cutting them for an empty save.
// Owner: session event live and replay mapping
#[test]
fn a_replay_with_no_new_rows_reports_nothing_saved() {
    let tool_set = AppToolSet::disabled();
    let tools = || SessionTools::of_tool_set_for_tests(&tool_set);
    let rows = saved_rows(&[Message::Assistant(vec![call_block("call")].into())]);
    let mut live = LiveEvents::new(Path::new("/work"), tools(), /*configured_window*/ None);
    assert!(live.replay(&rows, Path::new("/work"), tools()).is_some());
    assert!(live.replay(&rows, Path::new("/work"), tools()).is_none());
}

// Covers: a call replayed as interrupted, as a load closes one its rows left
// open, does not hide the rows saved next once its result is among them: a
// mapper that counted rows would skip the first of those.
// Owner: session event live and replay mapping
#[test]
fn a_replay_goes_on_after_the_last_saved_row_it_replayed() {
    let tool_set = AppToolSet::disabled();
    let tools = || SessionTools::of_tool_set_for_tests(&tool_set);
    let saved = saved_rows(&[
        Message::Assistant(vec![call_block("call")].into()),
        Message::ToolResult(ToolResult::succeeded("call", "a.rs").into()),
        Message::user_text("next"),
    ]);
    let placeholder = ProjectedMessage {
        origin: None,
        message: Message::ToolResult(ToolResult::interrupted("call").into()),
        ..saved[1].clone()
    };
    let mut live = LiveEvents::new(Path::new("/work"), tools(), /*configured_window*/ None);
    let sent = |turn: Option<SavedTurn>| {
        let mut transcript = SavedTranscript::default();
        transcript.push(turn.expect("rows not replayed yet"));
        transcript.len()
    };

    let loaded = [saved[0].clone(), placeholder];
    assert_eq!(sent(live.replay(&loaded, Path::new("/work"), tools())), 1);
    assert!(live.replay(&loaded, Path::new("/work"), tools()).is_none());
    assert_eq!(sent(live.replay(&saved, Path::new("/work"), tools())), 2);
}

// Covers: a provider id the saved transcript already used is numbered live
// as replay numbers it, so the live call opens its own card rather than
// updating the saved one, and a client reset after the turn saves sees the
// same id and the same TUI cards.
// Owner: session event live and replay mapping
#[test]
fn live_calls_continue_the_numbering_of_the_saved_transcript() {
    let tool_set = AppToolSet::disabled();
    let tools = || SessionTools::of_tool_set_for_tests(&tool_set);
    let saved = vec![
        Message::Assistant(vec![call_block("reused")].into()),
        Message::ToolResult(ToolResult::succeeded("reused", "a.rs").into()),
    ];
    let mut live = LiveEvents::new(Path::new("/work"), tools(), /*configured_window*/ None);
    live.replay(&saved_rows(&saved), Path::new("/work"), tools());
    live.prompt(&UserInput::text("again"), /*origin*/ None);
    let call_id = rho_sdk::ToolCallId::from_string("reused").unwrap();
    let live_calls: Vec<_> = [
        SessionEvent::Run(RunEvent::ToolProposed {
            call: shell_call("reused", "ls"),
        }),
        SessionEvent::Run(RunEvent::ToolStarted {
            call_id: call_id.clone(),
            name: "bash".into(),
            metadata: ToolMetadata::new(),
            execution: ToolExecution::Attached,
        }),
        SessionEvent::Run(RunEvent::ToolFinished {
            call_id,
            result: ToolCompletion::Completed(ToolOutput::text("b.rs")),
        }),
    ]
    .iter()
    .flat_map(|event| live.map(event))
    .map(|event| event.event)
    .collect();

    let mut whole = saved;
    whole.extend([
        Message::Assistant(vec![call_block("reused")].into()),
        Message::ToolResult(ToolResult::succeeded("reused", "b.rs").into()),
    ]);
    let replayed_tail = wire(rendered_rows(&whole)).split_off(2);
    assert_eq!(
        without_display(live_calls.clone()),
        vec![
            opened("reused#2", "ls"),
            updated("reused#2", ToolStatus::Completed, vec![text("b.rs")]),
        ]
    );
    assert_eq!(live_calls, replayed_tail);
}

// Covers: a saved transcript built a save at a time numbers a call id the
// provider reused in a later save as its own call, as a replay of every row
// at once does, and replays the same events each time a client resets. The
// daemon renders a reset from the saved rows again for each client, so a
// numbering that restarted per save would update the earlier call's card.
// Owner: session event replay
#[test]
fn a_transcript_saved_turn_by_turn_replays_as_one_and_the_same_each_time() {
    let tool_set = AppToolSet::disabled();
    let tools = || SessionTools::of_tool_set_for_tests(&tool_set);
    let first = vec![
        Message::Assistant(vec![call_block("reused")].into()),
        Message::ToolResult(ToolResult::succeeded("reused", "a.rs").into()),
    ];
    let mut whole = first.clone();
    whole.extend([
        Message::Assistant(vec![call_block("reused")].into()),
        Message::ToolResult(ToolResult::succeeded("reused", "b.rs").into()),
    ]);
    let mut live = LiveEvents::new(Path::new("/work"), tools(), /*configured_window*/ None);
    let mut transcript = SavedTranscript::default();
    for saved in [&first, &whole] {
        let turn = live.replay(&saved_rows(saved), Path::new("/work"), tools());
        transcript.push(turn.expect("each save adds rows"));
    }

    let rendered: Vec<_> = transcript.events().map(|event| event.event).collect();
    let ids: Vec<_> = rendered
        .iter()
        .filter_map(|event| match event {
            WireEvent::ToolCall(update) => Some(update.id.as_str().to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(ids, ["reused", "reused#2"]);
    assert_eq!(rendered, replay_messages(&whole));
    assert_eq!(
        rendered,
        transcript
            .events()
            .map(|event| event.event)
            .collect::<Vec<_>>()
    );
    assert_eq!(rendered.len(), transcript.len());
}

// Covers: an `agent` call's replay links the subagent its save wrote with
// its result, titled as live showed it, read back from the session file by
// a replay whose session knows no subagents, as after a daemon restart.
// Owner: session event replay of saved calls
#[test]
fn an_agent_call_replays_the_subagent_saved_with_it() {
    let root = tempfile::tempdir().unwrap();
    let session = crate::session::Session::create_in_root(root.path(), root.path()).unwrap();
    let rows = [
        Message::user_text("delegate"),
        Message::Assistant(
            vec![model::ContentBlock::ToolCall(model::ToolCall::new(
                "call-1".into(),
                "agent".into(),
                json!({"prompt": "Fix the parser"}),
            ))]
            .into(),
        ),
        Message::ToolResult(ToolResult::succeeded("call-1", "started run-1").into()),
    ];
    let snapshot = rho_sdk::SessionSnapshot::new(
        rho_sdk::SessionId::from_string(session.id().to_owned()).unwrap(),
        rho_sdk::Revision::from_u64(1),
        rows.to_vec(),
        model::ModelIdentity::new("provider", "api", "model"),
        rho_sdk::CompactionState::default(),
    );
    let marks = DisplayMarks {
        subagents: vec![(
            2,
            SubagentLink {
                run: "run-1".into(),
                session: Some("child-1".into()),
                title: Some("Fix the parser".into()),
            },
        )],
        ..DisplayMarks::default()
    };
    session
        .save_turn(
            &snapshot,
            &rows,
            marks,
            TurnMark::settling(TurnSave::Start, TurnEnd::Completed.into()),
        )
        .unwrap();

    let tool_set = AppToolSet::disabled();
    let mut transcript = SavedTranscript::default();
    transcript.push(SavedTurn::capture(
        &session.active_display_history().unwrap(),
        Path::new("/work"),
        SessionTools::of_tool_set_for_tests(&tool_set),
        &mut CallIds::default(),
    ));
    let content = transcript
        .events()
        .filter_map(|event| match event.event {
            WireEvent::ToolCall(update) => update.content,
            _ => None,
        })
        .last();
    assert_eq!(
        content,
        Some(vec![
            text("started run-1"),
            ToolContent::Subagent(
                SubagentRef::new("run-1", Some(rho_protocol::SessionId::new("child-1")))
                    .titled("Fix the parser")
            ),
        ])
    );
}

// Covers: a replay of a whole session at once, as after a daemon restart,
// links each `agent` call to the subagent saved with its own result, though
// a provider reused the call's id: for a call a cancel cut off before its
// result, for another `agent` call, and for a later call of another tool,
// which links none.
// Owner: session event replay of saved calls
#[test]
fn a_saved_subagent_survives_calls_reusing_its_id() {
    let call = |name: &str| {
        vec![model::ContentBlock::ToolCall(model::ToolCall::new(
            "x".into(),
            name.into(),
            json!({}),
        ))]
    };
    let link = |run: &str, title: &str| SubagentLink {
        run: run.into(),
        session: None,
        title: Some(title.into()),
    };
    let mut rows = saved_rows(&[
        Message::user_text("look"),
        Message::AbortedAssistant(Arc::new(AbortedAssistant {
            content: call("read_file"),
            ..Default::default()
        })),
        Message::user_text("delegate"),
        Message::Assistant(call("agent").into()),
        Message::ToolResult(ToolResult::succeeded("x", "started run-1").into()),
        Message::Assistant(call("agent").into()),
        Message::ToolResult(ToolResult::succeeded("x", "started run-2").into()),
        Message::assistant_text("delegated"),
        Message::user_text("read it"),
        Message::Assistant(call("read_file").into()),
        Message::ToolResult(ToolResult::succeeded("x", "file").into()),
    ]);
    rows[4].subagent = Some(link("run-1", "Fix the parser"));
    rows[6].subagent = Some(link("run-2", "Test the parser"));

    let tool_set = AppToolSet::disabled();
    let mut transcript = SavedTranscript::default();
    transcript.push(SavedTurn::capture(
        &rows,
        Path::new("/work"),
        SessionTools::of_tool_set_for_tests(&tool_set),
        &mut CallIds::default(),
    ));
    let contents: Vec<_> = transcript
        .events()
        .filter_map(|event| match event.event {
            WireEvent::ToolCall(update) => update.content,
            _ => None,
        })
        .collect();
    let subagent =
        |run: &str, title: &str| ToolContent::Subagent(SubagentRef::new(run, None).titled(title));
    assert_eq!(
        contents,
        vec![
            vec![text("started run-1"), subagent("run-1", "Fix the parser")],
            vec![text("started run-2"), subagent("run-2", "Test the parser")],
            vec![text("file")],
        ]
    );
}

// Covers: a replayed user row is marked with the origin saved with it, and,
// saved before origins were, a background input as rho's notification and
// the exact restart note as rho's restart; any other row, a hand-labelled
// one too, stays the person's.
// Owner: session event replay
#[test]
fn replayed_user_rows_carry_who_wrote_them() {
    let sender = MessageOrigin::session(
        rho_protocol::SessionId::new("loader"),
        Some("loader".into()),
    );
    let rho = MessageOrigin::rho;
    let background = Message::BoundaryInput(Arc::from([model::ContentBlock::Text(
        "[session notification] done".into(),
    )]));
    let cases = [
        (
            Message::user_text("ship it"),
            Some(sender.clone()),
            Some(sender),
        ),
        (
            Message::user_text(RESUME_NOTE),
            None,
            Some(rho(RhoNotice::Restart)),
        ),
        (background, None, Some(rho(RhoNotice::Notification))),
        (
            Message::user_text("[ARCTIC worker 1f64ce0c] PR 1 is ready"),
            None,
            None,
        ),
        (
            Message::user_text(format!("{RESUME_NOTE} Also lint.")),
            None,
            None,
        ),
    ];
    for (message, saved, expected) in cases {
        let rows = vec![ProjectedMessage {
            in_turn: true,
            message_origin: saved,
            ..saved_rows(std::slice::from_ref(&message)).remove(0)
        }];
        let mut transcript = SavedTranscript::default();
        transcript.push(SavedTurn::capture(
            &rows,
            Path::new("/work"),
            SessionTools::of_tool_set_for_tests(&AppToolSet::disabled()),
            &mut CallIds::default(),
        ));
        let origins: Vec<_> = transcript.events().map(|event| event.origin).collect();
        assert_eq!(origins, vec![expected], "{message:?}");
    }
}
