use agent_client_protocol::v1::schema::{
    AvailableCommand, AvailableCommandsUpdate, CompactionId, CompactionStatus, CompactionUpdate,
    ConfigOptionUpdate, ContentBlock, ContentChunk, Cost, CurrentModeUpdate, Diff, MessageId,
    Notice, NoticeSeverity, Plan, PlanEntry, PlanEntryPriority, PlanEntryStatus, ResourceLink,
    SessionId, SessionInfoUpdate, SessionModeId, SessionUpdate, ToolCall, ToolCallContent,
    ToolCallId, ToolCallLocation, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
    UsageUpdate,
};
use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, SessionEvent};
use serde_json::json;

use super::{notification, options_changed, Delivery, Updates};
use crate::app::acp::{
    host_features::{HostFeatures, Turns},
    options,
};

fn features(compaction: bool, notices: bool) -> HostFeatures {
    HostFeatures {
        compaction,
        notices,
        ..HostFeatures::default()
    }
}

fn updates(features: HostFeatures) -> Updates {
    Updates::with_nonce(features, "n".to_owned())
}

fn message(id: &str, text: &str) -> ContentChunk {
    ContentChunk::new(ContentBlock::from(text)).message_id(MessageId::new(id))
}

fn tool_update(id: &str) -> wire::ToolCallUpdate {
    wire::ToolCallUpdate {
        id: wire::ToolCallId::new(id),
        title: None,
        kind: None,
        status: None,
        raw_input: None,
        content: None,
        locations: None,
        display: None,
    }
}

// Covers: each transcript event maps to the ACP update of the same meaning,
// field for field: message chunks keep the daemon's message ids, user
// messages drop blocks this rho cannot show, usage reports an unknown window
// as 0 and omits an unpriced cost, and cards and notices fall back to what a
// host without those features shows
// Owner: ACP event mapping
#[test]
fn transcript_events_map_to_acp_updates() {
    let plain = features(/*compaction*/ false, /*notices*/ false);
    let rich = features(/*compaction*/ true, /*notices*/ true);
    let cases = [
        (
            "user message",
            plain,
            SessionEvent::UserMessage {
                message: wire::MessageId::new("u1"),
                content: vec![
                    wire::ContentBlock::Text {
                        text: "read this".into(),
                    },
                    wire::ContentBlock::ResourceLink {
                        uri: "file:///a.md".into(),
                        name: "a.md".into(),
                        description: None,
                    },
                    wire::ContentBlock::Unknown,
                ],
                steer: None,
            },
            vec![
                SessionUpdate::UserMessageChunk(message("u1", "read this")),
                SessionUpdate::UserMessageChunk(
                    ContentChunk::new(ContentBlock::ResourceLink(ResourceLink::new(
                        "a.md",
                        "file:///a.md",
                    )))
                    .message_id(MessageId::new("u1")),
                ),
            ],
        ),
        (
            "agent chunk",
            plain,
            SessionEvent::AgentMessageChunk {
                message: wire::MessageId::new("m1"),
                text: "hi".into(),
            },
            vec![SessionUpdate::AgentMessageChunk(message("m1", "hi"))],
        ),
        (
            "thought chunk",
            plain,
            SessionEvent::ThoughtChunk {
                message: wire::MessageId::new("t1"),
                text: "hmm".into(),
            },
            vec![SessionUpdate::AgentThoughtChunk(message("t1", "hmm"))],
        ),
        (
            "plan",
            plain,
            SessionEvent::Plan {
                entries: vec![
                    wire::PlanEntry {
                        content: "write".into(),
                        status: wire::PlanStatus::InProgress,
                    },
                    wire::PlanEntry {
                        content: "later".into(),
                        status: wire::PlanStatus::Unknown,
                    },
                ],
            },
            vec![SessionUpdate::Plan(Plan::new(vec![
                PlanEntry::new(
                    "write",
                    PlanEntryPriority::Medium,
                    PlanEntryStatus::InProgress,
                ),
                PlanEntry::new("later", PlanEntryPriority::Medium, PlanEntryStatus::Pending),
            ]))],
        ),
        (
            "priced usage",
            plain,
            SessionEvent::Usage {
                used_tokens: 1200,
                window_tokens: Some(200_000),
                cost_usd_micros: Some(1_500_000),
            },
            vec![SessionUpdate::UsageUpdate(
                UsageUpdate::new(1200, 200_000).cost(Cost::new(1.5, "USD")),
            )],
        ),
        (
            "unpriced usage of an unknown window",
            plain,
            SessionEvent::Usage {
                used_tokens: 10,
                window_tokens: None,
                cost_usd_micros: None,
            },
            vec![SessionUpdate::UsageUpdate(UsageUpdate::new(10, 0))],
        ),
        (
            "title",
            plain,
            SessionEvent::TitleChanged {
                title: "Fix the build".into(),
            },
            vec![SessionUpdate::SessionInfoUpdate(
                SessionInfoUpdate::new().title("Fix the build".to_owned()),
            )],
        ),
        (
            "compaction to a host with cards",
            rich,
            SessionEvent::Compaction {
                id: wire::CompactionId::new("compaction-1"),
                status: wire::CompactionStatus::Failed {
                    error: "no provider".into(),
                },
            },
            vec![SessionUpdate::CompactionUpdate(
                CompactionUpdate::new(CompactionId::new("compaction-1"), CompactionStatus::Failed)
                    .error("no provider".to_owned()),
            )],
        ),
        (
            "compaction to a host without cards",
            plain,
            SessionEvent::Compaction {
                id: wire::CompactionId::new("compaction-1"),
                status: wire::CompactionStatus::Started {
                    trigger: Some(wire::CompactionTrigger::Command),
                },
            },
            vec![],
        ),
        (
            "saved compaction to a host without cards",
            plain,
            SessionEvent::Compaction {
                id: wire::CompactionId::new("saved-compaction-1"),
                status: wire::CompactionStatus::Completed {
                    counts: wire::CompactionCounts {
                        previous_messages: 9,
                        current_messages: 2,
                        previous_tokens: 900,
                        current_tokens: 200,
                        cost_usd_micros: None,
                    },
                },
            },
            vec![SessionUpdate::AgentMessageChunk(message(
                "rho-msg-n-1",
                "context compacted: 9 → 2 messages, 900 → 200 tokens",
            ))],
        ),
        (
            "discarded response",
            plain,
            SessionEvent::ResponseDiscarded,
            vec![SessionUpdate::AgentThoughtChunk(message(
                "rho-msg-n-1",
                "[provider response discarded; retrying]",
            ))],
        ),
        (
            "error card",
            plain,
            SessionEvent::Card {
                title: "Job failed".into(),
                markdown: "**exit 1**".into(),
                plain: "exit 1".into(),
                tone: wire::CardTone::Error,
                display: None,
            },
            vec![SessionUpdate::ToolCall(
                ToolCall::new(ToolCallId::new("rho-notice-n-1"), "Job failed")
                    .kind(ToolKind::Other)
                    .status(ToolCallStatus::Failed)
                    .content(vec![ToolCallContent::from("**exit 1**")])
                    .raw_output(json!("exit 1")),
            )],
        ),
        (
            "card without a body",
            plain,
            SessionEvent::Card {
                title: "Job done".into(),
                markdown: String::new(),
                plain: "  ".into(),
                tone: wire::CardTone::Success,
                display: None,
            },
            vec![SessionUpdate::ToolCall(
                ToolCall::new(ToolCallId::new("rho-notice-n-1"), "Job done")
                    .kind(ToolKind::Other)
                    .status(ToolCallStatus::Completed),
            )],
        ),
        (
            "notice to a host with notices",
            rich,
            SessionEvent::Notice {
                text: "plan approved".into(),
            },
            vec![SessionUpdate::Notice(Notice::new(
                NoticeSeverity::Info,
                "plan approved",
            ))],
        ),
        (
            "notice to a host without notices",
            plain,
            SessionEvent::Notice {
                text: "plan approved".into(),
            },
            vec![SessionUpdate::AgentMessageChunk(message(
                "rho-msg-n-1",
                "plan approved",
            ))],
        ),
        (
            "state is the pump's",
            rich,
            SessionEvent::State {
                state: wire::JobState::Running,
                turn: Some(wire::TurnId::new("t1")),
            },
            vec![],
        ),
        ("unknown event", rich, SessionEvent::Unknown, vec![]),
    ];
    for (label, features, event, expected) in cases {
        assert_eq!(updates(features).map(&event), expected, "{label}");
    }
}

// Covers: a host without compaction cards gets no notice for a live
// compaction, whose start it saw, so only a saved one's lone end shows
// Owner: ACP event mapping
#[test]
fn a_live_compaction_shows_no_notice_without_cards() {
    let mut mapping = updates(HostFeatures::default());
    let id = wire::CompactionId::new("compaction-1");
    let started = SessionEvent::Compaction {
        id: id.clone(),
        status: wire::CompactionStatus::Started { trigger: None },
    };
    let completed = SessionEvent::Compaction {
        id,
        status: wire::CompactionStatus::Completed {
            counts: wire::CompactionCounts {
                previous_messages: 9,
                current_messages: 2,
                previous_tokens: 900,
                current_tokens: 200,
                cost_usd_micros: None,
            },
        },
    };
    assert_eq!(mapping.map(&started), vec![]);
    assert_eq!(mapping.map(&completed), vec![]);
}

// Covers: the first report of a tool call opens its card, defaulting what it
// leaves out; later reports patch only the fields they carry, so a status
// change does not blank the host's title or content. What v1 cannot say (a
// deletion, a move, a cancel) rides in `_meta` for ACP v2
// Owner: ACP event mapping
#[test]
fn tool_calls_open_a_card_then_patch_it() {
    let mut mapping = updates(HostFeatures::default());
    let started = wire::ToolCallUpdate {
        title: Some("Edit src/lib.rs".into()),
        kind: Some(wire::ToolKind::Edit),
        raw_input: Some(json!({"path": "src/lib.rs"})),
        locations: Some(vec![wire::Location {
            path: "/w/src/lib.rs".into(),
            line: Some(0),
        }]),
        ..tool_update("c1")
    };
    let finished = wire::ToolCallUpdate {
        status: Some(wire::ToolStatus::Completed),
        content: Some(vec![
            wire::ToolContent::Diff {
                path: "/w/src/lib.rs".into(),
                old_text: Some("a".into()),
                new_text: "b".into(),
                deleted: false,
            },
            wire::ToolContent::Diff {
                path: "/w/src/gone.rs".into(),
                old_text: Some("c".into()),
                new_text: String::new(),
                deleted: true,
            },
            wire::ToolContent::Diff {
                path: "/w/src/new.rs".into(),
                old_text: None,
                new_text: "d".into(),
                deleted: false,
            },
            wire::ToolContent::Moved {
                from: "/w/src/old.rs".into(),
                path: "/w/src/new.rs".into(),
            },
            wire::ToolContent::Unknown,
        ]),
        ..tool_update("c1")
    };
    let unnamed = wire::ToolCallUpdate {
        kind: Some(wire::ToolKind::Unknown),
        status: Some(wire::ToolStatus::Unknown),
        ..tool_update("c2")
    };

    let cancelled = wire::ToolCallUpdate {
        status: Some(wire::ToolStatus::Cancelled),
        ..tool_update("c2")
    };

    let mapped = [started, finished, unnamed, cancelled]
        .into_iter()
        .flat_map(|update| mapping.map(&SessionEvent::tool_call(update)))
        .collect::<Vec<_>>();

    assert_eq!(
        mapped,
        [
            SessionUpdate::ToolCall(
                ToolCall::new(ToolCallId::new("c1"), "Edit src/lib.rs")
                    .kind(ToolKind::Edit)
                    .status(ToolCallStatus::Pending)
                    .raw_input(json!({"path": "src/lib.rs"}))
                    .locations(vec![ToolCallLocation::new("/w/src/lib.rs").line(1_u32)]),
            ),
            SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                ToolCallId::new("c1"),
                ToolCallUpdateFields::new()
                    .status(ToolCallStatus::Completed)
                    .content(vec![
                        ToolCallContent::Diff(
                            Diff::new("/w/src/lib.rs", "b").old_text("a".to_owned()),
                        ),
                        // v1 cannot say a file is gone; `_meta` does.
                        ToolCallContent::Diff(
                            Diff::new("/w/src/gone.rs", "")
                                .old_text("c".to_owned())
                                .meta(serde_json::Map::from_iter([(
                                    "rho/fileDeleted".to_owned(),
                                    json!(true),
                                )])),
                        ),
                        // Nor that a new file was moved; `_meta` names its
                        // source.
                        ToolCallContent::Diff(Diff::new("/w/src/new.rs", "d").meta(
                            serde_json::Map::from_iter([(
                                "rho/movedFrom".to_owned(),
                                json!("/w/src/old.rs"),
                            )]),
                        )),
                    ]),
            )),
            SessionUpdate::ToolCall(
                ToolCall::new(ToolCallId::new("c2"), "tool")
                    .kind(ToolKind::Other)
                    .status(ToolCallStatus::InProgress),
            ),
            // Nor that a cancel interrupted a call; `_meta` does.
            SessionUpdate::ToolCallUpdate(
                ToolCallUpdate::new(
                    ToolCallId::new("c2"),
                    ToolCallUpdateFields::new().status(ToolCallStatus::Failed),
                )
                .meta(serde_json::Map::from_iter([(
                    "rho/toolCancelled".to_owned(),
                    json!(true),
                )])),
            ),
        ]
    );
}

// Covers: a `sessions` call's link to the session it started or named
// reaches an ACP v2 host as marked content saying which, so its port can
// announce or follow the child again; a v1 host, which has no child
// sessions, gets nothing.
// Owner: ACP session update mapping
#[test]
fn a_sessions_call_links_its_session_only_on_v2() {
    let v1 = HostFeatures::default();
    let v2 = HostFeatures {
        turns: Turns::Any,
        ..HostFeatures::default()
    };
    let session = wire::SessionId::new("peer");
    let started = wire::SessionRef::new(session.clone()).called(wire::SessionCall::Started);
    let named = wire::SessionRef::new(session).called(wire::SessionCall::Named);
    let marked = |call: &str| {
        ToolCallContent::Content(
            agent_client_protocol::v1::schema::Content::new(ContentBlock::from("")).meta(
                serde_json::Map::from_iter([(
                    "rho/session".to_owned(),
                    json!({"session": "peer", "call": call}),
                )]),
            ),
        )
    };
    let cases = [
        ("v2, started", v2, started.clone(), vec![marked("started")]),
        ("v1, started", v1, started, vec![]),
        ("v2, named", v2, named.clone(), vec![marked("named")]),
        ("v1, named", v1, named, vec![]),
    ];
    for (label, features, reference, expected) in cases {
        let call = wire::ToolCallUpdate {
            content: Some(vec![wire::ToolContent::Session(reference)]),
            ..tool_update("c1")
        };
        let content = match updates(features)
            .map(&SessionEvent::tool_call(call))
            .as_slice()
        {
            [SessionUpdate::ToolCall(call)] => call.content.clone(),
            other => panic!("{label}: {other:?}"),
        };
        assert_eq!(content, expected, "{label}");
    }
}

fn session_options(mode: wire::PermissionMode, fast: bool) -> wire::SessionOptions {
    let current = wire::ModelRef {
        provider: "openai".into(),
        model: "gpt-5".into(),
    };
    wire::SessionOptions {
        model: wire::ModelOptions {
            auth: "api-key".into(),
            current: current.clone(),
            available: vec![wire::ModelChoice {
                model: current,
                label: "GPT-5".into(),
                reasoning: None,
            }],
        },
        reasoning: None,
        fast_mode: Some(wire::FastModeOptions { enabled: fast }),
        permission_mode: wire::PermissionModeOptions {
            current: mode,
            available: vec![wire::PermissionMode::Plan, wire::PermissionMode::Auto],
        },
        commands: Vec::new(),
        added_dirs: Vec::new(),
    }
}

// Covers: an options change tells the host the whole config when an option
// moved, the mode when it switched, and the menu when commands changed, and
// nothing at all when nothing did, so repeated changes do not spam hosts
// Owner: ACP event mapping
#[test]
fn options_changes_send_only_what_moved() {
    let features = HostFeatures::default();
    let plan = session_options(wire::PermissionMode::Plan, /*fast*/ false);
    let auto = session_options(wire::PermissionMode::Auto, /*fast*/ false);
    let fast = session_options(wire::PermissionMode::Plan, /*fast*/ true);
    let mut with_command = plan.clone();
    with_command.commands.push(wire::SessionCommand {
        name: "init".into(),
        kind: wire::CommandKind::Slash,
        description: "Write AGENTS.md".into(),
        input_hint: None,
        audience: wire::CommandAudience::Everyone,
    });
    let config = |options: &wire::SessionOptions| {
        SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(options::config_options(
            options,
            features.toggles,
        )))
    };
    let cases = [
        ("nothing", &plan, vec![]),
        (
            "mode",
            &auto,
            vec![
                config(&auto),
                SessionUpdate::CurrentModeUpdate(CurrentModeUpdate::new(SessionModeId::new(
                    "auto",
                ))),
            ],
        ),
        ("fast mode", &fast, vec![config(&fast)]),
        (
            "commands",
            &with_command,
            vec![SessionUpdate::AvailableCommandsUpdate(
                AvailableCommandsUpdate::new(vec![AvailableCommand::new(
                    "init",
                    "Write AGENTS.md",
                )]),
            )],
        ),
    ];
    for (label, new, expected) in cases {
        assert_eq!(options_changed(&plan, new, features), expected, "{label}");
    }
}

// Covers: replayed history carries `_meta.isReplay` so hosts with their own
// transcript can skip it; live updates carry no marker
// Owner: ACP event mapping
#[test]
fn replayed_updates_are_marked() {
    let update = || SessionUpdate::AgentMessageChunk(message("m1", "hi"));
    let session = SessionId::new("s1");
    let meta = |delivery| {
        serde_json::to_value(notification(&session, update(), delivery)).unwrap()["_meta"].clone()
    };
    assert_eq!(
        [meta(Delivery::Replay), meta(Delivery::Live)],
        [json!({"isReplay": true}), json!(null)]
    );
}

fn answer_chunk(message: &str, text: &str) -> SessionEvent {
    SessionEvent::AgentMessageChunk {
        message: wire::MessageId::new(message),
        text: text.into(),
    }
}

fn answered(text: &str) -> SessionEvent {
    SessionEvent::TurnEnded {
        turn: wire::TurnId::new("t1"),
        outcome: wire::TurnOutcome::Answered {
            text: text.into(),
            stop: wire::AnswerStop::EndTurn,
        },
    }
}

// Covers: a turn's end shows the answer text its chunks did not as one
// more agent chunk: a message of its own, under an id this mapping mints,
// or the rest of the streamed message, under that message's id
// Owner: ACP event mapping
#[test]
fn a_turns_end_shows_the_answer_text_no_chunk_did() {
    let cases = [
        (
            "an answer that was never streamed",
            vec![],
            vec![SessionUpdate::AgentMessageChunk(message(
                "rho-msg-n-1",
                "Done.",
            ))],
        ),
        (
            "a reply whose last chunks went missing",
            vec![answer_chunk("m1", "Done")],
            vec![SessionUpdate::AgentMessageChunk(message("m1", "."))],
        ),
    ];
    for (name, before, expected) in cases {
        let mut updates = updates(features(/*compaction*/ false, /*notices*/ false));
        for event in &before {
            updates.observe(event);
            updates.map(event);
        }
        let end = answered("Done.");
        updates.observe(&end);
        assert_eq!(updates.map(&end), expected, "{name}");
    }
}
