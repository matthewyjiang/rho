use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;
use crate::{
    display::{
        DiffRow, DiffRowKind, NotificationCard, NotificationDelivery, NotificationPreview,
        NotificationTone, NotificationVisibility, Presentation, ToolBody, ToolCard, ToolCardStatus,
        ToolFact, ToolFamily, ToolHeader,
    },
    methods::{
        AgentRuntime, AnswerStop, BranchLookup, BranchPullRequest, BrowserDriver, BrowserState,
        BrowserTab, ContextHandoff, HandoffSide, LinkedPullRequest, ModelRef, PermissionMode,
        PermissionModeChange, PullRequestId, PullRequestLinkOrigin, PullRequestMergeable,
        PullRequestReview, PullRequestRollup, PullRequestState, PullRequestSummary, SessionBrowser,
        SessionMark, SessionPullRequests, StartedSessionDefaults, TokenUsage, TurnError,
        TurnErrorKind, TurnOutcome,
    },
};

// Covers: every event's wire form (the `type` tag, snake_case names, and
// absent optionals left out) round-trips, which an ACP adapter or another
// client maps by name.
// Owner: protocol wire contract.
#[test]
fn every_session_event_round_trips_through_its_wire_form() {
    let message = || MessageId::new("m1");
    let cases = [
        (
            SessionEvent::State {
                state: JobState::Running,
                turn: Some(TurnId::new("t1")),
            },
            json!({"type": "state", "state": "running", "turn": "t1"}),
        ),
        (
            SessionEvent::State {
                state: JobState::Idle,
                turn: None,
            },
            json!({"type": "state", "state": "idle"}),
        ),
        (
            SessionEvent::Activity {
                state: SessionActivity::Active,
            },
            json!({"type": "activity", "state": "active"}),
        ),
        (
            SessionEvent::Activity {
                state: SessionActivity::Settled,
            },
            json!({"type": "activity", "state": "settled"}),
        ),
        (
            SessionEvent::Agent {
                id: "worker".into(),
            },
            json!({"type": "agent", "id": "worker"}),
        ),
        (
            SessionEvent::StartedSessionDefaults(StartedSessionDefaults {
                permission_mode: Some(PermissionMode::Auto),
                runtime: None,
                model: Some(ModelRef {
                    provider: "openai".into(),
                    model: "gpt-5".into(),
                }),
                reasoning: Some(crate::methods::ReasoningLevel::High),
            }),
            json!({
                "type": "started_session_defaults",
                "permission_mode": "auto",
                "model": {"provider": "openai", "model": "gpt-5"},
                "reasoning": "high",
            }),
        ),
        (
            SessionEvent::StartedSessionDefaults(StartedSessionDefaults {
                permission_mode: None,
                runtime: Some(crate::methods::AgentRuntime::ClaudeCli),
                model: Some(ModelRef {
                    provider: "claude-code".into(),
                    model: "opus".into(),
                }),
                reasoning: None,
            }),
            json!({
                "type": "started_session_defaults",
                "runtime": "claude-cli",
                "model": {"provider": "claude-code", "model": "opus"},
            }),
        ),
        (
            SessionEvent::StartedSessionDefaults(StartedSessionDefaults::default()),
            json!({"type": "started_session_defaults"}),
        ),
        (
            SessionEvent::TurnEnded {
                turn: TurnId::new("t1"),
                outcome: TurnOutcome::Answered {
                    text: "done".into(),
                    stop: AnswerStop::EndTurn,
                },
            },
            json!({"type": "turn_ended", "turn": "t1", "outcome": {"type": "answered", "text": "done", "stop": "end_turn"}}),
        ),
        (
            SessionEvent::TurnEnded {
                turn: TurnId::new("t1"),
                outcome: TurnOutcome::Failed {
                    error: TurnError {
                        kind: TurnErrorKind::Provider,
                        message: "provider down".into(),
                    },
                },
            },
            json!({"type": "turn_ended", "turn": "t1", "outcome": {"type": "failed", "error": {"kind": "provider", "message": "provider down"}}}),
        ),
        (
            SessionEvent::TurnEnded {
                turn: TurnId::new("t1"),
                outcome: TurnOutcome::Cancelled,
            },
            json!({"type": "turn_ended", "turn": "t1", "outcome": {"type": "cancelled"}}),
        ),
        (
            SessionEvent::UserMessage {
                message: message(),
                content: vec![
                    ContentBlock::Text { text: "hi".into() },
                    ContentBlock::Image {
                        mime_type: "image/png".into(),
                        data: "aGk=".into(),
                    },
                ],
                steer: None,
            },
            json!({"type": "user_message", "message": "m1", "content": [
                {"type": "text", "text": "hi"},
                {"type": "image", "mime_type": "image/png", "data": "aGk="},
            ]}),
        ),
        (
            SessionEvent::UserMessage {
                message: message(),
                content: vec![ContentBlock::Text {
                    text: "use tabs".into(),
                }],
                steer: Some(SteerId::new("s1")),
            },
            json!({
                "type": "user_message",
                "message": "m1",
                "content": [{"type": "text", "text": "use tabs"}],
                "steer": "s1",
            }),
        ),
        (
            SessionEvent::SteeringDelivered {
                id: SteerId::new("s1"),
            },
            json!({"type": "steering_delivered", "id": "s1"}),
        ),
        (
            SessionEvent::AgentMessageChunk {
                message: message(),
                text: "he".into(),
            },
            json!({"type": "agent_message_chunk", "message": "m1", "text": "he"}),
        ),
        (
            SessionEvent::ThoughtChunk {
                message: message(),
                text: "hm".into(),
            },
            json!({"type": "thought_chunk", "message": "m1", "text": "hm"}),
        ),
        (
            SessionEvent::tool_call(ToolCallUpdate {
                id: ToolCallId::new("t1"),
                title: Some("Edit a.rs".into()),
                kind: Some(ToolKind::SwitchMode),
                status: Some(ToolStatus::InProgress),
                raw_input: Some(json!({"path": "a.rs"})),
                content: Some(vec![
                    ToolContent::Text { text: "ok".into() },
                    ToolContent::Image {
                        mime_type: "image/png".into(),
                        data: "aGk=".into(),
                    },
                    ToolContent::Diff {
                        path: "a.rs".into(),
                        old_text: None,
                        new_text: "fn a() {}".into(),
                        deleted: false,
                    },
                    ToolContent::Browser {
                        tab: "tab-2".into(),
                    },
                    ToolContent::BrowserElement(crate::BrowserElement::new(
                        "tab-2",
                        "ref_12",
                        crate::BrowserRect::new(10, 20, 300, 40),
                        crate::BrowserViewport::new(1280, 800),
                    )),
                ]),
                locations: Some(vec![Location {
                    path: "a.rs".into(),
                    line: Some(3),
                }]),
                display: None,
            }),
            json!({
                "type": "tool_call",
                "id": "t1",
                "title": "Edit a.rs",
                "kind": "switch_mode",
                "status": "in_progress",
                "raw_input": {"path": "a.rs"},
                "content": [
                    {"type": "text", "text": "ok"},
                    {"type": "image", "mime_type": "image/png", "data": "aGk="},
                    {"type": "diff", "path": "a.rs", "new_text": "fn a() {}"},
                    {"type": "browser", "tab": "tab-2"},
                    {
                        "type": "browser_element",
                        "tab": "tab-2",
                        "element": "ref_12",
                        "rect": {"x": 10, "y": 20, "width": 300, "height": 40},
                        "viewport": {"width": 1280, "height": 800},
                    },
                ],
                "locations": [{"path": "a.rs", "line": 3}],
            }),
        ),
        (
            SessionEvent::tool_call(ToolCallUpdate {
                id: ToolCallId::new("t1"),
                title: None,
                kind: None,
                status: Some(ToolStatus::Completed),
                raw_input: None,
                content: None,
                locations: None,
                display: None,
            }),
            json!({"type": "tool_call", "id": "t1", "status": "completed"}),
        ),
        (
            SessionEvent::tool_call(ToolCallUpdate {
                display: Some(Presentation::Card(
                    ToolCard::new(
                        ToolCardStatus::Running,
                        ToolFamily::FileCommand,
                        ToolHeader::shell("$", Some("cargo test".into())),
                    )
                    .with_facts(vec![ToolFact::Timeout { seconds: Some(30) }])
                    .with_body(ToolBody::Diff(vec![DiffRow::new(
                        DiffRowKind::Added,
                        Some(2),
                        "new",
                    )])),
                )),
                ..status_only(ToolStatus::InProgress)
            }),
            json!({
                "type": "tool_call",
                "id": "t1",
                "status": "in_progress",
                "display": {"card": {
                    "status": "running",
                    "family": "file_command",
                    "header": {"kind": "shell", "prompt": "$", "command": "cargo test"},
                    "facts": [{"kind": "timeout", "seconds": 30}],
                    "body": {"kind": "diff", "lines": [{"kind": "added", "line": 2, "text": "new"}]},
                }},
            }),
        ),
        (
            // A case-sensitive search leaves the flag to its default.
            SessionEvent::tool_call(ToolCallUpdate {
                display: Some(Presentation::Card(
                    ToolCard::new(
                        ToolCardStatus::Ok,
                        ToolFamily::FileCommand,
                        ToolHeader::shell("$", Some("rg needle".into())),
                    )
                    .with_body(ToolBody::Search {
                        pattern: "needle".into(),
                        literal: false,
                        case_sensitive: true,
                        lines: vec!["a.rs:1:needle".into()],
                    }),
                )),
                ..status_only(ToolStatus::Completed)
            }),
            json!({
                "type": "tool_call",
                "id": "t1",
                "status": "completed",
                "display": {"card": {
                    "status": "ok",
                    "family": "file_command",
                    "header": {"kind": "shell", "prompt": "$", "command": "rg needle"},
                    "body": {"kind": "search", "lines": {
                        "pattern": "needle",
                        "lines": ["a.rs:1:needle"],
                    }},
                }},
            }),
        ),
        (
            SessionEvent::tool_call(ToolCallUpdate {
                display: Some(Presentation::Notification(Box::new(NotificationCard {
                    title: "Agent result".into(),
                    sender: "worker".into(),
                    recipient: "agent".into(),
                    delivery: NotificationDelivery::Received,
                    tone: NotificationTone::default(),
                    preview: NotificationPreview::default(),
                    visibility: NotificationVisibility::default(),
                    reference: None,
                    subtitle: None,
                    body: "done".into(),
                    output: None,
                    details: Vec::new(),
                }))),
                ..status_only(ToolStatus::Completed)
            }),
            json!({
                "type": "tool_call",
                "id": "t1",
                "status": "completed",
                "display": {"message": {
                    "title": "Agent result",
                    "sender": "worker",
                    "recipient": "agent",
                    "delivery": "received",
                    "body": "done",
                    "details": [],
                }},
            }),
        ),
        (
            SessionEvent::Plan {
                entries: vec![PlanEntry {
                    content: "read".into(),
                    status: PlanStatus::InProgress,
                }],
            },
            json!({"type": "plan", "entries": [{"content": "read", "status": "in_progress"}]}),
        ),
        (
            SessionEvent::Usage {
                used_tokens: 10,
                window_tokens: Some(200),
                cost_usd_micros: Some(1_250_000),
            },
            json!({
                "type": "usage",
                "used_tokens": 10,
                "window_tokens": 200,
                "cost_usd_micros": 1_250_000,
            }),
        ),
        (
            SessionEvent::Usage {
                used_tokens: 10,
                window_tokens: None,
                cost_usd_micros: None,
            },
            json!({"type": "usage", "used_tokens": 10}),
        ),
        (
            SessionEvent::TokenUsage(TokenUsage {
                input_tokens: Some(100),
                output_tokens: Some(20),
                cache_read_tokens: Some(300),
                cache_write_tokens: None,
                cache_prompt_tokens: Some(400),
            }),
            json!({
                "type": "token_usage",
                "input_tokens": 100,
                "output_tokens": 20,
                "cache_read_tokens": 300,
                "cache_prompt_tokens": 400,
            }),
        ),
        (
            SessionEvent::TitleChanged {
                title: "Fix the parser".into(),
            },
            json!({"type": "title_changed", "title": "Fix the parser"}),
        ),
        (
            SessionEvent::MarkChanged {
                mark: Some(SessionMark::Pinned { at: 1_792_133_984 }),
            },
            json!({"type": "mark_changed", "mark": {"kind": "pinned", "at": 1_792_133_984}}),
        ),
        (
            SessionEvent::MarkChanged { mark: None },
            json!({"type": "mark_changed"}),
        ),
        (
            SessionEvent::Browser {
                browser: Box::new(SessionBrowser::new(
                    BrowserState::Running,
                    vec![
                        BrowserTab::new("tab-1", "Example Domain", "https://example.com/", false),
                        BrowserTab::new("tab-2", "", "about:blank", true),
                    ],
                    Some("tab-1".into()),
                    BrowserDriver::User,
                )),
            },
            json!({"type": "browser", "browser": {
                "state": "running",
                "tabs": [
                    {"tab": "tab-1", "title": "Example Domain", "url": "https://example.com/", "loading": false},
                    {"tab": "tab-2", "title": "", "url": "about:blank", "loading": true},
                ],
                "current": "tab-1",
                "driver": "user",
            }}),
        ),
        (
            SessionEvent::Browser {
                browser: Box::new(SessionBrowser::new(
                    BrowserState::Unloaded,
                    Vec::new(),
                    None,
                    BrowserDriver::Agent,
                )),
            },
            json!({"type": "browser", "browser": {"state": "unloaded", "tabs": [], "driver": "agent"}}),
        ),
        (
            SessionEvent::Suggestion {
                text: Some("run the tests".into()),
            },
            json!({"type": "suggestion", "text": "run the tests"}),
        ),
        (
            SessionEvent::Suggestion { text: None },
            json!({"type": "suggestion"}),
        ),
        (
            SessionEvent::Compaction {
                id: CompactionId::new("c1"),
                status: CompactionStatus::Started {
                    trigger: Some(CompactionTrigger::Command),
                },
            },
            json!({
                "type": "compaction",
                "id": "c1",
                "status": {"type": "started", "trigger": "command"},
            }),
        ),
        (
            SessionEvent::Compaction {
                id: CompactionId::new("c1"),
                status: CompactionStatus::Completed {
                    counts: CompactionCounts {
                        previous_messages: 12,
                        current_messages: 3,
                        previous_tokens: 9000,
                        current_tokens: 1200,
                        cost_usd_micros: None,
                    },
                },
            },
            json!({
                "type": "compaction",
                "id": "c1",
                "status": {
                    "type": "completed",
                    "counts": {
                        "previous_messages": 12,
                        "current_messages": 3,
                        "previous_tokens": 9000,
                        "current_tokens": 1200,
                    },
                },
            }),
        ),
        (
            SessionEvent::Compaction {
                id: CompactionId::new("c1"),
                status: CompactionStatus::Cancelled,
            },
            json!({"type": "compaction", "id": "c1", "status": {"type": "cancelled"}}),
        ),
        (
            SessionEvent::Compaction {
                id: CompactionId::new("c1"),
                status: CompactionStatus::Failed {
                    error: "provider down".into(),
                },
            },
            json!({
                "type": "compaction",
                "id": "c1",
                "status": {"type": "failed", "error": "provider down"},
            }),
        ),
        (
            SessionEvent::Handoff {
                compaction: CompactionId::new("c1"),
                handoff: Box::new(
                    ContextHandoff::new(
                        HandoffSide::new(
                            AgentRuntime::Rho,
                            Some(ModelRef {
                                provider: "anthropic".into(),
                                model: "claude-opus-5-5".into(),
                            }),
                        ),
                        HandoffSide::new(AgentRuntime::Antigravity, /*model*/ None),
                    )
                    .with_permission_mode_change(PermissionModeChange::new(
                        PermissionMode::Auto,
                        PermissionMode::Plan,
                    )),
                ),
            },
            json!({
                "type": "handoff",
                "compaction": "c1",
                "handoff": {
                    "from": {
                        "runtime": "rho",
                        "model": {"provider": "anthropic", "model": "claude-opus-5-5"},
                    },
                    "to": {"runtime": "antigravity"},
                    "permission_mode_change": {"from": "auto", "to": "plan"},
                },
            }),
        ),
        (
            SessionEvent::ResponseDiscarded,
            json!({"type": "response_discarded"}),
        ),
        (
            SessionEvent::ProviderRetry {
                reason: RetryReason::RateLimit,
                retry_after_ms: Some(5000),
            },
            json!({"type": "provider_retry", "reason": "rate_limit", "retry_after_ms": 5000}),
        ),
        (
            SessionEvent::ProviderRetry {
                reason: RetryReason::RequestFailed,
                retry_after_ms: None,
            },
            json!({"type": "provider_retry", "reason": "request_failed"}),
        ),
        (
            SessionEvent::Card {
                title: "Job done".into(),
                markdown: "**ok**".into(),
                plain: "ok".into(),
                tone: CardTone::Error,
                display: None,
            },
            json!({
                "type": "card",
                "title": "Job done",
                "markdown": "**ok**",
                "plain": "ok",
                "tone": "error",
            }),
        ),
        (
            SessionEvent::Notice {
                text: "saved".into(),
            },
            json!({"type": "notice", "text": "saved"}),
        ),
        (
            SessionEvent::PullRequests {
                pull_requests: Box::new(SessionPullRequests::new(
                    Some(BranchPullRequest::new(
                        Some("feature".into()),
                        BranchLookup::Found {
                            pull_request: Box::new(PullRequestSummary::new(
                                PullRequestId::new("github.com", "acme", "widgets", 7),
                                "Add widgets",
                                "https://github.com/acme/widgets/pull/7",
                                PullRequestState::Open,
                                PullRequestRollup::Failing,
                                "abc123",
                                "2026-11-23T10:00:00Z",
                            )),
                        },
                        None,
                    )),
                    vec![LinkedPullRequest::new(
                        PullRequestId::new("github.com", "acme", "widgets", 12),
                        "https://github.com/acme/widgets/pull/12",
                        PullRequestLinkOrigin::User,
                        1_700_000_000,
                    )],
                )),
            },
            json!({
                "type": "pull_requests",
                "pull_requests": {
                    "branch": {
                        "branch": "feature",
                        "lookup": {
                            "kind": "found",
                            "pull_request": {
                                "id": {
                                    "host": "github.com",
                                    "owner": "acme",
                                    "name": "widgets",
                                    "number": 7,
                                },
                                "title": "Add widgets",
                                "url": "https://github.com/acme/widgets/pull/7",
                                "state": "open",
                                "rollup": "failing",
                                "head_oid": "abc123",
                                "updated_at": "2026-11-23T10:00:00Z",
                            },
                        },
                    },
                    "linked": [{
                        "id": {
                            "host": "github.com",
                            "owner": "acme",
                            "name": "widgets",
                            "number": 12,
                        },
                        "url": "https://github.com/acme/widgets/pull/12",
                        "origin": "user",
                        "linked_at": 1_700_000_000,
                        "watched": false,
                    }],
                },
            }),
        ),
    ];
    for (event, wire) in cases {
        assert_eq!(serde_json::to_value(&event).unwrap(), wire, "{event:?}");
        assert_eq!(serde_json::from_value::<SessionEvent>(wire).unwrap(), event);
    }
}

// Covers: an event type, activity, tool kind, tool status, or tool content a newer
// daemon adds reads as `Unknown` instead of failing the notification.
// Owner: protocol forward compatibility.
#[test]
fn unknown_event_values_read_as_unknown() {
    let cases = [
        (
            json!({"type": "approval", "id": "a1"}),
            SessionEvent::Unknown,
        ),
        (
            json!({"type": "activity", "state": "draining"}),
            SessionEvent::Activity {
                state: SessionActivity::Unknown,
            },
        ),
        (
            json!({
                "type": "tool_call",
                "id": "t1",
                "kind": "teleport",
                "status": "paused",
                "content": [{"type": "hologram", "id": "x"}],
            }),
            SessionEvent::tool_call(ToolCallUpdate {
                id: ToolCallId::new("t1"),
                title: None,
                kind: Some(ToolKind::Unknown),
                status: Some(ToolStatus::Unknown),
                raw_input: None,
                content: Some(vec![ToolContent::Unknown]),
                locations: None,
                display: None,
            }),
        ),
        (
            json!({
                "type": "tool_call",
                "id": "t1",
                "status": "paused",
                "display": {"card": {
                    "status": "paused",
                    "family": "hologram",
                    "header": {"kind": "banner", "text": "hi"},
                    "facts": [{"kind": "gauge", "value": 3}],
                }},
            }),
            SessionEvent::tool_call(ToolCallUpdate {
                display: Some(Presentation::Card(
                    ToolCard::new(
                        ToolCardStatus::Unknown,
                        ToolFamily::Unknown,
                        ToolHeader::Unknown,
                    )
                    .with_facts(vec![ToolFact::Unknown]),
                )),
                ..status_only(ToolStatus::Unknown)
            }),
        ),
    ];
    for (wire, event) in cases {
        assert_eq!(
            serde_json::from_value::<SessionEvent>(wire.clone()).unwrap(),
            event,
            "{wire}"
        );
    }
}

/// Tool call `t1` moving to `status`, with every other field absent.
fn status_only(status: ToolStatus) -> ToolCallUpdate {
    ToolCallUpdate {
        id: ToolCallId::new("t1"),
        title: None,
        kind: None,
        status: Some(status),
        raw_input: None,
        content: None,
        locations: None,
        display: None,
    }
}

// Covers: a summary's `mergeable` and `review` between versions: one from a
// daemon that sends neither reads as neither said, and this client, older
// than a daemon that sends a value or a field it does not know, still reads
// the rest. Otherwise every pull request vanishes from the list of whoever
// updates one side first.
// Owner: protocol wire types.
#[test]
fn a_summary_reads_from_an_older_and_a_newer_daemon() {
    let older = json!({
        "id": { "host": "github.com", "owner": "acme", "name": "widgets", "number": 7 },
        "title": "Add widgets",
        "url": "https://github.com/acme/widgets/pull/7",
        "state": "open",
        "rollup": "passing",
        "head_oid": "abc123",
        "updated_at": "2026-11-23T10:00:00Z",
    });
    let mut newer = older.clone();
    newer["mergeable"] = json!("queued");
    newer["review"] = json!("approved");
    newer["from_a_newer_daemon"] = json!(true);
    let summary = PullRequestSummary::new(
        PullRequestId::new("github.com", "acme", "widgets", 7),
        "Add widgets",
        "https://github.com/acme/widgets/pull/7",
        PullRequestState::Open,
        PullRequestRollup::Passing,
        "abc123",
        "2026-11-23T10:00:00Z",
    );
    let mut told = summary.clone();
    told.mergeable = Some(PullRequestMergeable::Unknown);
    told.review = Some(PullRequestReview::Approved);

    let read = [older, newer].map(|sent| serde_json::from_value::<PullRequestSummary>(sent).ok());
    assert_eq!(read, [Some(summary), Some(told)]);
}
