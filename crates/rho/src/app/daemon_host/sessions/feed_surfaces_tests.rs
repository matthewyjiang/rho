use std::{collections::HashMap, path::Path};

use pretty_assertions::assert_eq;
use rho_a2ui::{Catalog, Functions, MessageProcessor, Validation, ValidationConfig};
use rho_protocol::{self as wire, ToolCallId, ToolContent, ToolStatus};
use rho_sdk::model::{ContentBlock, Message, ToolCall, ToolResult};
use serde_json::{json, Value};

use super::super::{tests::idle_feed, Feed, ResumeFrom};
use crate::{
    agent::{AgentCapabilities, ToolCapability},
    app::{session_events::LiveEvents, session_runtime::SessionTools},
    config::Config,
    diagnostics::RuntimeDiagnostics,
    session::tree::{DisplayRowOrigin, NodeId, ProjectedMessage},
    tools::{
        sdk_registry::{AppToolSet, ToolSetOptions},
        ui::{SurfaceHost, SurfaceRequest},
    },
};

/// Creates surface `a`, whose button only a `createSurface` sends.
pub(in super::super) const CREATE: &str = r#"root = Column([title, Button(Text("Go"), action=Event("go", {n: $/n}))])
title = Text($/title)
$/title = "one"
$/n = 1"#;

/// One `ui` call: the surface it is about, and its block.
pub(in super::super) type Call<'a> = (&'a str, &'a str);

/// A session whose saved turns made one `ui` call each, and whose turn
/// under way made `live`.
pub(in super::super) fn feed_of(saved: &[Call<'_>], live: &[Call<'_>]) -> Feed {
    let host = SurfaceHost::default();
    let config = Config::default();
    let tool_set = AppToolSet::new(
        &config,
        RuntimeDiagnostics::new(&config),
        ToolSetOptions::new(AgentCapabilities::new([ToolCapability::Ui].into()))
            .surfaces(Some(host.clone())),
    );
    let tools = SessionTools::of_tool_set_for_tests(&tool_set);
    let mut events = LiveEvents::new(Path::new("/work"), tools, /*configured_window*/ None);
    let feed = idle_feed();
    let mut rows = Vec::new();
    for (index, (surface, express)) in saved.iter().enumerate() {
        let id = format!("saved-{index}");
        let arguments = json!({"surface": surface, "express": express});
        for message in [
            Message::Assistant(
                vec![ContentBlock::ToolCall(ToolCall::new(
                    id.clone(),
                    "ui".into(),
                    arguments,
                ))]
                .into(),
            ),
            Message::ToolResult(ToolResult::succeeded(id.as_str(), "shown").into()),
        ] {
            rows.push(ProjectedMessage {
                message_origin: None,
                origin: Some(DisplayRowOrigin {
                    node: NodeId::from_string("node").unwrap(),
                    row: rows.len(),
                }),
                message,
                saved_at: None,
                key: None,
                turn_end: None,
                subagent: None,
            });
        }
        feed.end_turn(events.replay(&rows, Path::new("/work"), tools).unwrap());
    }
    for (index, (surface, express)) in live.iter().enumerate() {
        let id = format!("live-{index}");
        let request = SurfaceRequest {
            express: (*express).to_owned(),
            surface: Some((*surface).to_owned()),
        };
        let content = host.show(&id, &request).unwrap().wire();
        feed.publish(
            [ToolStatus::InProgress, ToolStatus::Completed].map(|status| {
                wire::SessionEvent::tool_call(wire::ToolCallUpdate {
                    id: ToolCallId::new(&id),
                    title: None,
                    kind: None,
                    status: Some(status),
                    raw_input: None,
                    content: Some(vec![content.clone()]),
                    locations: None,
                    display: None,
                })
            }),
        );
    }
    feed
}

/// The surface item `event` carries.
pub(in super::super) fn shown(
    event: &wire::SessionEvent,
) -> Option<(&ToolCallId, &String, &Vec<Value>)> {
    let wire::SessionEvent::ToolCall(update) = event else {
        return None;
    };
    update.content.iter().flatten().find_map(|item| match item {
        ToolContent::Surface { surface, messages } => Some((&update.id, surface, messages)),
        _ => None,
    })
}

/// A client that draws surfaces, with no more to go on than some events:
/// what it ends with for each surface they show, `None` for a deleted one.
/// Panics on what a client would show as an error, and on a call whose
/// events disagree on what it showed.
fn drawn(name: &str, events: &[wire::SessionEvent]) -> HashMap<String, Option<String>> {
    let mut client = MessageProcessor::new(Validation::Check(ValidationConfig::STRICT));
    client
        .add_catalog(Catalog::basic().clone(), Functions::basic())
        .unwrap();
    let mut calls = HashMap::new();
    let mut surfaces = HashMap::new();
    for (call, surface, messages) in events.iter().filter_map(shown) {
        if let Some(before) = calls.insert(call, messages) {
            assert_eq!(before, messages, "{name}: {call:?} repeats its surface");
            continue;
        }
        let processed = client.process(&Value::Array(messages.clone()));
        let errors: Vec<_> = processed.errors().collect();
        assert!(errors.is_empty(), "{name}: {call:?}: {errors:?}");
        let state = client
            .surface(surface)
            .map(|surface| format!("{surface:?}"));
        surfaces.insert(surface.clone(), state);
    }
    surfaces
}

/// Asserts that a client given only `part`, the events of a window or a
/// page, ends with the surfaces it shows as a client given `whole`, every
/// event through its end, has them, and that `part` changes only the first
/// call for a surface made before it, to one message.
fn assert_stands_alone(name: &str, part: &[wire::SessionEvent], whole: &[wire::SessionEvent]) {
    let mut expected = drawn(name, whole);
    let drawn = drawn(name, part);
    expected.retain(|surface, _| drawn.contains_key(surface));
    assert_eq!(drawn, expected, "{name}");

    let mut first = HashMap::new();
    for (sent, saved) in part.iter().zip(&whole[whole.len() - part.len()..]) {
        let Some((call, surface, messages)) = shown(sent) else {
            assert_eq!(sent, saved, "{name}");
            continue;
        };
        let (_, _, own) = shown(saved).unwrap();
        let updates =
            own[0].get("createSurface").is_none() && own[0].get("deleteSurface").is_none();
        if *first.entry(surface).or_insert(call) == call && updates {
            assert_eq!(messages.len(), 1, "{name}: {call:?}");
        } else {
            assert_eq!(sent, saved, "{name}");
        }
    }
}

// Covers: a client that loads part of a conversation, a window or a page of
// its history, has only that part to build its surfaces from, so a surface
// made before it would draw as an error, or not at all, until its next
// create. Every part must build the surfaces it shows as they stood, change
// nothing else, and leave out no entry.
// Owner: daemon session feed
#[test]
fn every_window_and_page_builds_the_surfaces_it_shows() {
    let long = format!("title = Text(\"{}\")", "long ".repeat(2_000));
    let cases: &[(&str, &[Call<'_>], &[Call<'_>])] = &[
        (
            "components and data as last written",
            &[
                ("a", CREATE),
                ("a", "$/n = 2"),
                ("a", "title = Text(\"two\")\n$/list = [1, {x: 1}]"),
                ("a", "$/list/1/x = 5\n$/title = null"),
                ("a", "$/ = {n: 7}"),
                ("a", "$/pinned = true"),
            ],
            &[],
        ),
        (
            "the turn under way",
            &[("a", CREATE), ("a", "$/n = 2")],
            &[("a", "$/n = 3"), ("a", "$/pinned = true")],
        ),
        (
            "two surfaces",
            &[
                ("a", CREATE),
                ("a", "$/n = 2"),
                ("b", CREATE),
                ("a", "$/n = 3"),
                ("b", "$/n = 4"),
            ],
            &[],
        ),
        (
            "deleted, and made again",
            &[
                ("a", CREATE),
                ("a", "$/old = true"),
                ("a", "deleteSurface(\"a\")"),
                ("b", CREATE),
                ("a", CREATE),
                ("a", "$/n = 2"),
            ],
            &[],
        ),
        (
            "updated and deleted by one call",
            &[("a", CREATE), ("a", "$/n = 2\ndeleteSurface(\"a\")")],
            &[],
        ),
        (
            "made again by one call",
            &[
                ("a", CREATE),
                (
                    "a",
                    "deleteSurface(\"a\")\nsurface(\"a\")\nroot = Text(\"new\")",
                ),
                ("a", "$/n = 2"),
            ],
            &[],
        ),
        (
            "larger than its updates",
            &[
                ("a", CREATE),
                ("a", &long),
                ("a", "$/n = 2"),
                ("a", "$/n = 3"),
            ],
            &[],
        ),
    ];
    for (name, saved, live) in cases {
        let feed = feed_of(saved, live);
        let (len, budgets, first, last) = {
            let transcript = &feed.state().transcript;
            let budgets: Vec<_> = (0..transcript.len())
                .map(|from| transcript.bytes(from, transcript.len(), /*deferral*/ None))
                .chain([1])
                .collect();
            let first = transcript.boundaries()[0].entry.clone();
            (transcript.len(), budgets, first, transcript.final_entry())
        };
        let replay = |window| -> Vec<_> {
            let resume = ResumeFrom {
                window,
                ..ResumeFrom::default()
            };
            let replayed = feed.state().replay_from(resume);
            // Past the agent and the started sessions' defaults.
            replayed.events.events.skip(2).map(|e| e.event).collect()
        };
        let whole = replay(None);
        for max_bytes in budgets {
            let window = replay(Some(wire::ReplayWindow::new(max_bytes)));
            assert_stands_alone(&format!("{name}: window of {max_bytes}"), &window, &whole);

            // Back to the start, each page meeting the one after it.
            let mut through = last.clone();
            let mut end = len;
            while let Some(entry) = through.take() {
                let page = feed
                    .history(&entry, max_bytes, /*deferral*/ None)
                    .unwrap()
                    .render();
                let events: Vec<_> = page.events.into_iter().map(|e| e.event).collect();
                assert!(!events.is_empty() || entry == first, "{name}: moved on");
                assert_stands_alone(
                    &format!("{name}: page of {max_bytes} through {entry}"),
                    &events,
                    &whole[..end],
                );
                end -= events.len();
                through = page.earlier;
            }
            assert_eq!(end, 0, "{name}: pages of {max_bytes} reach the start");
        }
    }
}
