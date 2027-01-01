use super::super::{CallIds, FeedEvent};
use super::{SavedTranscript, SavedTurn, TurnEvents};
use crate::{app::session_runtime::NoTools, session::tree::ProjectedMessage};
use rho_protocol::SessionEvent as WireEvent;
use rho_sdk::model::{self, AssistantMessage, Message, ToolResult};
use std::{path::Path, sync::Arc};
/// `messages` as display rows, each saved as its own row.
pub(super) fn saved_rows(messages: &[Message]) -> Vec<ProjectedMessage> {
    messages
        .iter()
        .enumerate()
        .map(|(row, message)| ProjectedMessage {
            in_turn: true,
            message_origin: None,
            about: None,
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

/// What a replay renders of `messages` saved as one turn, and what it
/// sends: before and after [`FinishedCalls`] joins each finished call's open
/// and result. Before, each open goes as its call opens, as live sends it.
pub(super) fn replay_stages(messages: &[Message]) -> (Vec<FeedEvent>, Vec<FeedEvent>) {
    let tool_set = NoTools::new();
    let mut transcript = SavedTranscript::default();
    transcript.push(SavedTurn::capture(
        &saved_rows(messages),
        Path::new("/work"),
        tool_set.view(),
        &mut CallIds::default(),
    ));
    let joined: Vec<_> = transcript.events().collect();
    assert_eq!(joined.len(), transcript.len());
    (
        TurnEvents::new(Arc::clone(&transcript.turns[0]))
            .map(Result::unwrap)
            .collect(),
        joined,
    )
}

pub(super) fn wire(events: Vec<FeedEvent>) -> Vec<WireEvent> {
    events.into_iter().map(|event| event.event).collect()
}

pub(super) fn call_block(id: &str) -> model::ContentBlock {
    model::ContentBlock::ToolCall(shell_call(id, "ls"))
}

pub fn finished_calls(
) -> impl Iterator<Item = (Vec<Message>, usize, Vec<WireEvent>, Vec<WireEvent>)> {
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
    cases.into_iter().map(|(messages, merged)| {
        let (before, joined) = replay_stages(&messages);
        (messages, merged, wire(before), wire(joined))
    })
}
use crate::session::tree::{DisplayRowOrigin, NodeId};
use serde_json::json;
/// Where display row `row` of the test session was saved.
pub(in crate::app::session_events) fn origin(row: usize) -> DisplayRowOrigin {
    DisplayRowOrigin {
        node: NodeId::from_string("node").unwrap(),
        row,
    }
}

/// A shell call of `command`; its card is titled by the command.
pub(in crate::app::session_events) fn shell_call(id: &str, command: &str) -> model::ToolCall {
    model::ToolCall::new(id.into(), "bash".into(), json!({ "command": command }))
}

pub(super) fn image() -> model::ImageContent {
    model::ImageContent {
        data: "YWJj".into(),
        mime_type: "image/png".into(),
    }
}

impl SavedTranscript {
    /// Every turn's events, [`Self::events_from`] the first.
    pub fn events(&self) -> impl Iterator<Item = FeedEvent> + Send + Sync + 'static {
        self.events_from(0)
    }
}
