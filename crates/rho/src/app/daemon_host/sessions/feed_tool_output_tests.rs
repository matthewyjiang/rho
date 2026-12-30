use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, ToolCallId, ToolCallUpdate, ToolContent, ToolOutputDeferral, ToolStatus,
};
use rho_sdk::model::{self, Message, ToolResult};
use serde_json::json;

use super::super::{tests::idle_feed, ReplayedFrom, ResumeFrom};
use rho_sessions::{
    app::{
        session_events::{
            encoded_len, item_ref, FeedEvent, LiveEvents, NewestTurns, SavedTurn, Wanted,
        },
        session_runtime::SessionTools,
    },
    session::tree::{DisplayRowOrigin, NodeId, ProjectedMessage},
    tools::sdk_registry::AppToolSet,
};

/// What [`with_output`]'s call returns: far larger than the deferral.
fn output(node: &str) -> String {
    format!("{node}: {}", "x".repeat(4000))
}

/// One save of a call that returned [`output`], its rows saved in nodes
/// named after `node`.
fn with_output(node: &str) -> SavedTurn {
    let call = model::ToolCall::new(node.into(), "bash".into(), json!({"command": "ls"}));
    let messages = [
        Message::Assistant(vec![model::ContentBlock::ToolCall(call)].into()),
        Message::ToolResult(ToolResult::succeeded(node, output(node)).into()),
    ];
    let rows: Vec<_> = messages
        .into_iter()
        .enumerate()
        .map(|(row, message)| ProjectedMessage {
            in_turn: true,
            message_origin: None,
            about: None,
            output: None,
            origin: Some(DisplayRowOrigin {
                node: NodeId::from_string(node).unwrap(),
                row,
            }),
            message,
            saved_at: None,
            key: None,
            turn_end: None,
            settled: None,
            subagent: None,
        })
        .collect();
    let tool_set = AppToolSet::disabled();
    let tools = SessionTools::of_tool_set_for_tests(&tool_set);
    LiveEvents::new(Path::new("/work"), tools, /*configured_window*/ None)
        .replay(&rows, Path::new("/work"), tools)
        .unwrap()
}

/// Whether `event` shows a call's output whole.
fn whole_output(event: &wire::SessionEvent) -> bool {
    matches!(event, wire::SessionEvent::ToolCall(update)
        if update.content.iter().flatten().any(|item| matches!(item,
            ToolContent::Text { text } if text.len() > 4000)))
}

// Covers: a reset for a client that defers counts its window as the
// events are sent, so a window that fits the deferred transcript holds
// every entry, where one that counts whole items leaves the oldest out;
// the replay sends exactly the bytes counted, with no output whole; and
// the deferred items it sent are found again by their refs.
// Owner: daemon session feed tool output.
#[test]
fn a_deferring_reset_counts_its_window_as_sent() {
    let feed = idle_feed();
    feed.end_turn(with_output("one"));
    feed.end_turn(with_output("two"));
    let deferral = ToolOutputDeferral::new(1024);
    let (len, sent_bytes) = {
        let state = feed.state();
        let len = state.transcript.len();
        (len, state.transcript.bytes(0, len, Some(deferral)))
    };
    // What an attach replays for a client that asks for `deferral`.
    let replay = |deferral: Option<ToolOutputDeferral>| {
        let replayed = feed.state().replay_from(ResumeFrom {
            window: Some(wire::ReplayWindow::new(sent_bytes)),
            deferral,
            ..ResumeFrom::default()
        });
        let events: Vec<_> = replayed
            .events
            .events
            .map(|event| super::super::deferred(event, deferral))
            .collect();
        (replayed.from, events)
    };
    let (deferred_from, deferred) = replay(Some(deferral));
    let (whole_from, _) = replay(None);
    // The transcript's events, after the agent and the started sessions'
    // defaults a reset starts with.
    let transcript = &deferred[2..2 + len];
    let mut wanted = Wanted::new(
        transcript
            .iter()
            .flat_map(|event| match &event.event {
                wire::SessionEvent::ToolCall(update) => update.content.clone().unwrap_or_default(),
                _ => Vec::new(),
            })
            .filter_map(|item| match item {
                ToolContent::Deferred(item) => Some(item.item),
                _ => None,
            })
            .collect(),
    );
    let turns = feed.find_tool_output(&mut wanted);
    for event in turns.into_iter().flat_map(NewestTurns::events) {
        wanted.find_in(&event.event);
    }
    let found: Vec<_> = wanted.answers().map(|(_, item)| item.cloned()).collect();
    let gone = wanted.gone();

    assert_eq!(
        (
            deferred_from,
            matches!(whole_from, ReplayedFrom::Reset { earlier: Some(_) }),
            transcript
                .iter()
                .map(|event| {
                    let mut sized = FeedEvent::from(event.event.clone());
                    sized.notification.clone_from(&event.notification);
                    sized.encoded_len().unwrap() as u64
                })
                .sum::<u64>(),
            transcript.iter().any(|event| whole_output(&event.event)),
            found
                .iter()
                .map(|item| item.as_ref().map(|item| encoded_len(item).unwrap() > 4000))
                .collect::<Vec<_>>(),
            gone,
        ),
        (
            ReplayedFrom::Reset { earlier: None },
            true,
            sent_bytes,
            false,
            vec![Some(true), Some(true)],
            Vec::new(),
        )
    );
}

// Covers: a finished call pushed while no client deferred is hashed by no
// one, yet a read by ref still finds its output among the buffered events,
// as it finds a call's pushed while a client deferred.
// Owner: daemon session feed tool output.
#[test]
fn buffered_output_is_found_whether_or_not_a_client_deferred_when_pushed() {
    for deferring in [false, true] {
        let feed = idle_feed();
        let _attached = deferring.then(|| {
            feed.attach(ResumeFrom {
                deferral: Some(ToolOutputDeferral::new(1024)),
                ..ResumeFrom::default()
            })
        });
        let item = ToolContent::Text {
            text: output("call"),
        };
        feed.publish([wire::SessionEvent::tool_call(ToolCallUpdate {
            id: ToolCallId::new("call"),
            title: None,
            kind: None,
            status: Some(ToolStatus::Completed),
            raw_input: None,
            content: Some(vec![item.clone()]),
            locations: None,
            display: None,
        })]);
        let mut wanted = Wanted::new(vec![item_ref(&item).unwrap()]);
        let _ = feed.find_tool_output(&mut wanted);
        let found: Vec<_> = wanted.answers().map(|(_, item)| item.cloned()).collect();
        assert_eq!(found, vec![Some(item)], "a client deferred: {deferring}");
    }
}
