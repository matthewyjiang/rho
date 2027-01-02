use std::{collections::HashMap, path::Path, sync::Arc};

use pretty_assertions::assert_eq;
use rho_a2ui::{Catalog, Functions, MessageProcessor, Validation, ValidationConfig};
use rho_protocol::{self as wire, ToolCallId, ToolContent, ToolStatus};
use rho_sdk::model::{ContentBlock, Message, ToolCall, ToolResult};
use serde_json::{json, Value};

use super::{
    super::{
        tests::{asked, idle_feed},
        Feed, ResumeFrom,
    },
    OwedSurfaces,
};
use rho_sessions::{
    agent::{AgentCapabilities, ToolCapability},
    app::{
        session_events::{defer, LiveEvents, SavedTurn},
        session_runtime::SessionTools,
    },
    config::Config,
    diagnostics::RuntimeDiagnostics,
    session::tree::{DisplayRowOrigin, NodeId, ProjectedMessage, ShownOutput, ShownSurface},
    tools::{
        sdk_registry::{AppToolSet, ToolSetOptions},
        ui::{SurfaceContent, SurfaceHost, SurfaceRequest},
    },
};

/// Creates surface `a`, whose button only a `createSurface` sends.
pub(in super::super) const CREATE: &str = r#"root = Column([title, Button(Text("Go"), action=Event("go", {n: $/n}))])
title = Text($/title)
$/title = "one"
$/n = 1"#;

/// One `ui` call: the surface it is about, and its block.
pub(in super::super) type Call<'a> = (&'a str, &'a str);

/// The feed of a session whose saved turns made one `ui` call each.
pub(in super::super) fn feed_of(saved: &[Call<'_>]) -> Feed {
    session_of(saved, |_| Caller::Model).0
}

/// Who makes a `ui` call.
#[derive(Clone, Copy)]
enum Caller {
    Model,
    /// A `codemode` script, which the history holds in place of the call.
    Script,
}

/// [`feed_of`] with each call made by the `caller` of its index, and the
/// surfaces the calls show.
fn session_of(saved: &[Call<'_>], caller: impl Fn(usize) -> Caller) -> (Feed, SurfaceHost) {
    let mut branch = Branch::new();
    let feed = idle_feed();
    for (index, call) in saved.iter().enumerate() {
        feed.end_turn(branch.save(&[*call], caller(index)));
    }
    (feed, branch.host)
}

/// One branch of a session's conversation, as its turns save.
struct Branch {
    host: SurfaceHost,
    tool_set: AppToolSet,
    events: LiveEvents,
    rows: Vec<ProjectedMessage>,
}

impl Branch {
    fn new() -> Self {
        let host = SurfaceHost::default();
        let config = Config::default();
        let tool_set = AppToolSet::new(
            crate::tools::sessions::host(crate::usage::ledger(cfg!(test))),
            &config,
            RuntimeDiagnostics::new(&config, crate::usage::ledger(cfg!(test))),
            ToolSetOptions::new(AgentCapabilities::new([ToolCapability::Ui].into()))
                .surfaces(Some(host.clone())),
        );
        let tools = SessionTools::of_tool_set_for_tests(&tool_set);
        Self {
            events: LiveEvents::new(Path::new("/work"), tools, /*configured_window*/ None),
            host,
            tool_set,
            rows: Vec::new(),
        }
    }

    /// A turn that made `calls`, one a step, each answered with a long result.
    fn save(&mut self, calls: &[Call<'_>], caller: Caller) -> SavedTurn {
        for call in calls {
            self.step(&[(*call, caller)]);
        }
        self.turn()
    }

    /// One model step that makes `calls` together, then their results.
    fn step(&mut self, calls: &[(Call<'_>, Caller)]) {
        let mut asked = Vec::new();
        let mut results = Vec::new();
        for ((surface, express), caller) in calls {
            let id = format!("saved-{}-{}", self.rows.len(), asked.len());
            let arguments = json!({"surface": surface, "express": express});
            let (call, output) = match caller {
                Caller::Model => {
                    self.show(&id, surface, express);
                    (ToolCall::new(id.clone(), "ui".into(), arguments), None)
                }
                Caller::Script => {
                    let arguments = json!({"script": format!("call_tool(\"ui\", {arguments})")});
                    let output = self.script_output(&id, surface, express);
                    (
                        ToolCall::new(id.clone(), "codemode".into(), arguments),
                        Some(Arc::new(output)),
                    )
                }
            };
            asked.push(ContentBlock::ToolCall(call));
            let result = ToolResult::succeeded(&id, "shown ".repeat(50));
            results.push((Message::ToolResult(result.into()), output));
        }
        let asked = (Message::Assistant(asked.into()), None);
        for (message, output) in [asked].into_iter().chain(results) {
            self.rows.push(ProjectedMessage {
                in_turn: true,
                message_origin: None,
                about: None,
                origin: Some(DisplayRowOrigin {
                    node: NodeId::from_string("node").unwrap(),
                    row: self.rows.len(),
                }),
                message,
                saved_at: None,
                key: None,
                turn_end: None,
                settled: None,
                subagent: None,
                output,
            });
        }
    }

    /// The steps made, as their turn saves.
    fn turn(&mut self) -> SavedTurn {
        let tools = SessionTools::of_tool_set_for_tests(&self.tool_set);
        self.events
            .replay(&self.rows, Path::new("/work"), tools)
            .unwrap()
    }

    /// Shows `surface` as `ui` call `id` does as it runs.
    fn show(&self, id: &str, surface: &str, express: &str) -> Arc<SurfaceContent> {
        let request = SurfaceRequest {
            express: express.to_owned(),
            surface: Some(surface.to_owned()),
        };
        self.host.show(id, &request).unwrap()
    }

    /// What the script of call `id` saves, whose `ui` call shows `surface`.
    fn script_output(&self, id: &str, surface: &str, express: &str) -> ShownOutput {
        let nested = format!("{id}-nested");
        let shown = self.show(&nested, surface, express);
        ShownOutput {
            call: id.to_owned(),
            newer: 0,
            diff: None,
            script_calls: Some(1),
            todo: None,
            surfaces: vec![Arc::new(ShownSurface {
                call: nested,
                surface: shown.surface.clone(),
                messages: shown.messages.clone(),
            })],
        }
    }
}

/// The events a live call `id` sends, as it opens and as it closes.
fn live(host: &SurfaceHost, id: &str, (surface, express): Call<'_>) -> [wire::SessionEvent; 2] {
    let request = SurfaceRequest {
        express: express.to_owned(),
        surface: Some(surface.to_owned()),
    };
    let content = host.show(id, &request).unwrap().wire();
    [ToolStatus::InProgress, ToolStatus::Completed].map(|status| {
        wire::SessionEvent::tool_call(wire::ToolCallUpdate {
            id: ToolCallId::new(id),
            title: None,
            kind: None,
            status: Some(status),
            raw_input: None,
            content: Some(vec![content.clone()]),
            locations: None,
            display: None,
        })
    })
}

/// What an attach with `window` replays past the agent and the started
/// sessions' defaults, and the surfaces it is then owed.
fn attached(feed: &Feed, window: Option<u64>) -> (Vec<wire::SessionEvent>, OwedSurfaces) {
    let replayed = feed.state().replay_from(ResumeFrom {
        window: window.map(wire::ReplayWindow::new),
        ..ResumeFrom::default()
    });
    let events = replayed.events.events.skip(2).map(|event| event.event);
    (events.collect(), replayed.owed)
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
/// call for a surface made before it, to no more than its state takes.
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
            assert!(messages.len() <= 2, "{name}: {call:?}: {messages:?}");
        } else {
            assert_eq!(sent, saved, "{name}");
        }
    }
}

/// [`assert_stands_alone`] of every window of `feed` and every page of its
/// history, which together leave out no entry.
fn assert_every_part_stands_alone(name: &str, feed: &Feed) {
    let (len, budgets, first, last) = {
        let transcript = &feed.state().transcript;
        let budgets: Vec<_> = (0..transcript.len())
            .map(|from| transcript.bytes(from, transcript.len(), /*deferral*/ None))
            .chain([1])
            .collect();
        let first = transcript.boundaries()[0].entry.clone();
        (transcript.len(), budgets, first, transcript.final_entry())
    };
    let (whole, _) = attached(feed, None);
    for max_bytes in budgets {
        let (window, _) = attached(feed, Some(max_bytes));
        assert_stands_alone(&format!("{name}: window of {max_bytes}"), &window, &whole);

        // Back to the start, each page meeting the one after it.
        let mut through = last.clone();
        let mut end = len;
        while let Some(entry) = through.take() {
            let page = feed.history(&asked(&entry, max_bytes)).unwrap().render();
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

// Covers: a client that loads part of a conversation, a window or a page of
// its history, has only that part to build its surfaces from, so a surface
// made before it would draw as an error, or not at all, until its next
// create. Every part must build the surfaces it shows as they stood, change
// nothing else, and leave out no entry, whether the model or a script made
// the calls.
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
                ("a", "$/ = {constructor: \"x\", none: null}"),
                ("a", "$/pinned = true"),
            ],
            &[],
        ),
        (
            "what only the create says",
            &[
                (
                    "a",
                    "surface(\"a\", sendDataModel=true, extensions={theme: \"dark\"})\nroot = Text(\"x\")",
                ),
                ("a", "$/n = 2"),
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
    // Who makes the calls, in turn.
    let callers = [
        ("calls", [Caller::Model, Caller::Model]),
        ("scripts", [Caller::Script, Caller::Script]),
        ("a script, then a call", [Caller::Script, Caller::Model]),
    ];
    let runs = cases
        .iter()
        .flat_map(|case| callers.iter().map(move |caller| (case, caller)));
    for ((name, saved, in_turn), (by, callers)) in runs {
        let name = format!("{name}, by {by}");
        let (feed, host) = session_of(saved, |index| callers[index % 2]);
        for (index, call) in in_turn.iter().enumerate() {
            feed.publish(live(&host, &format!("live-{index}"), *call));
        }
        assert_every_part_stands_alone(&name, &feed);

        // Deferring tool output leaves the surfaces as they are.
        let deferral = wire::ToolOutputDeferral::new(1);
        let last = feed.state().transcript.final_entry();
        let page = |deferral| {
            let mut params = asked(last.as_ref().unwrap(), 1);
            params.defer_tool_output = deferral;
            let page = feed.history(&params).unwrap();
            let events = page.render().events.into_iter();
            events.map(|sent| sent.event).collect::<Vec<_>>()
        };
        let deferred: Vec<_> = page(None)
            .into_iter()
            .map(|event| defer(&event, deferral).unwrap_or(event))
            .collect();
        assert_eq!(page(Some(deferral)), deferred, "{name}");
    }
}

// Covers: a script's result does not repeat its surfaces, so a window or page
// that started between the two would show a surface another call of the same
// step updated as it was before the script changed it.
// Owner: daemon session feed
#[test]
fn no_window_starts_between_a_scripts_surfaces_and_its_result() {
    let update = ("a", "$/n = 2");
    for (name, last) in [
        ("updated", ("a", "$/n = 3")),
        ("deleted", ("a", "deleteSurface(\"a\")")),
    ] {
        let mut branch = Branch::new();
        branch.step(&[(("a", CREATE), Caller::Model)]);
        branch.step(&[(update, Caller::Model), (last, Caller::Script)]);
        let feed = idle_feed();
        feed.end_turn(branch.turn());

        assert_every_part_stands_alone(name, &feed);
    }
}

// Covers: a call that deleted a surface repeats that with its result, after
// a script of the same step made the surface again. A client a window cut
// off from both is still owed the surface.
// Owner: daemon session feed
#[test]
fn a_surface_a_script_made_again_is_owed() {
    let mut branch = Branch::new();
    branch.step(&[(("a", CREATE), Caller::Model)]);
    branch.step(&[
        (("a", "deleteSurface(\"a\")"), Caller::Model),
        (("a", CREATE), Caller::Script),
    ]);
    branch.step(&[(("b", CREATE), Caller::Model)]);
    let feed = idle_feed();
    feed.end_turn(branch.turn());
    let update = live(&branch.host, "live-0", ("a", "$/n = 3"));

    let (whole, _) = attached(&feed, None);
    let (window, mut owed) = attached(&feed, Some(1));
    let got = sent(&feed, &mut owed, &update);

    let expected = drawn("no window", &[whole, update.to_vec()].concat());
    assert_eq!(drawn("cut off", &[window, got].concat()), expected);
}

/// `events` as a client owed `owed` gets them live.
fn sent(
    feed: &Feed,
    owed: &mut OwedSurfaces,
    events: &[wire::SessionEvent],
) -> Vec<wire::SessionEvent> {
    let transcript = &feed.state().transcript;
    let sent = events.iter().map(|event| {
        owed.complete(event, || transcript.surfaces())
            .unwrap_or_else(|| event.clone())
    });
    sent.collect()
}

// Covers: a surface no call in the window shows reaches a client that the
// window cut off with its first live update, which alone the client cannot
// apply. That update must build it, once, also on a client that paged back
// to it since; and a client no window cut, which has what its user typed
// in it, must get the event as it is.
// Owner: daemon session feed
#[test]
fn a_live_update_brings_a_surface_the_window_left_out() {
    let saved = [
        ("a", CREATE),
        ("gone", CREATE),
        ("gone", "deleteSurface(\"gone\")"),
        ("b", CREATE),
        ("a", "$/n = 2"),
        ("b", "$/n = 5"),
    ];
    let (feed, host) = session_of(&saved, |_| Caller::Model);
    let (whole, mut uncut) = attached(&feed, None);
    let (window, mut cut) = attached(&feed, Some(1));
    let (_, mut paged) = attached(&feed, Some(1));
    let first = live(&host, "live-0", ("a", "$/n = 3"));
    let again = [
        live(&host, "live-1", ("a", "$/pinned = true")),
        live(&host, "live-2", ("b", "$/n = 6")),
        live(&host, "live-3", ("gone", CREATE)),
    ]
    .concat();
    let events = [first.to_vec(), again.clone()].concat();

    assert_eq!(sent(&feed, &mut uncut, &events), events, "no window");
    let expected = drawn("no window", &[whole.clone(), events.clone()].concat());

    let got = sent(&feed, &mut cut, &events);
    assert_eq!(got[2..], again, "only the first call for `a` changes");
    assert_eq!(drawn("cut off", &[window, got].concat()), expected);

    let got = sent(&feed, &mut paged, &events);
    assert_eq!(drawn("paged back", &[whole, got].concat()), expected);
}

// Covers: a call under way as a client attaches, whose surface its replay
// made whole, must close with that same item, as every update of a call
// repeats it.
// Owner: daemon session feed
#[test]
fn a_call_under_way_closes_with_the_surface_its_replay_made_whole() {
    let (feed, host) = session_of(&[("a", CREATE), ("b", CREATE)], |_| Caller::Script);
    let [open, close] = live(&host, "live-0", ("a", "$/n = 2"));
    feed.publish([open]);
    let (window, mut owed) = attached(&feed, Some(1));

    let close = sent(&feed, &mut owed, &[close]);

    let item = |event| shown(event).map(|(_, _, messages)| messages.clone());
    assert_eq!(item(&close[0]), window.last().and_then(item));
    assert!(item(&close[0]).unwrap()[0].get("createSurface").is_some());
}

// Covers: after a rewind a window's surfaces must come from the branch the
// conversation is on now, not from calls the user rewound past.
// Owner: daemon session feed
#[test]
fn after_a_rewind_surfaces_come_from_the_current_branch() {
    let feed = feed_of(&[
        ("a", CREATE),
        ("a", "title = Text(\"left\")"),
        ("b", CREATE),
    ]);
    let turn = Branch::new().save(
        &[("a", CREATE), ("a", "$/n = 2"), ("a", "$/n = 3")],
        Caller::Model,
    );
    feed.restart(Some(turn), Vec::<wire::SessionEvent>::new);

    let (whole, _) = attached(&feed, None);
    let (window, owed) = attached(&feed, Some(1));

    assert_stands_alone("after a rewind", &window, &whole);
    assert_eq!(
        format!("{owed:?}"),
        format!("{:?}", OwedSurfaces::default())
    );
}

// Covers: data written by path can nest deeper than a client parses, and a
// message with it would end the client's connection: such a surface must
// not be sent whole.
// Owner: daemon session feed
#[test]
fn a_surface_whose_data_nests_too_deep_is_not_sent_whole() {
    // An empty object is a level of its own.
    let cases = [
        (50, "1", true),
        (51, "1", false),
        (49, "{}", true),
        (50, "{}", false),
        (200, "1", false),
    ];
    for (levels, value, whole) in cases {
        let deep = format!("${} = {value}", "/a".repeat(levels));
        let feed = feed_of(&[("a", CREATE), ("a", &deep)]);
        let (window, _) = attached(&feed, Some(1));
        let (_, _, messages) = window.iter().find_map(shown).unwrap();
        let creates = messages[0].get("createSurface").is_some();
        assert_eq!(creates, whole, "{levels} levels of {value}");
    }
}

// Covers: a reconnect loses a form outside the original window, or rebuilding
// every form wipes an unsent edit in one the client still holds.
// Owner: daemon session attach and replay.
#[tokio::test]
async fn resuming_rebuilds_only_missing_surfaces() {
    use crate::app::daemon_host::{
        sessions::{
            handoff_test_support::sessions_in,
            test_connection::connected,
            test_sessions::{load, Load, TEST_BUDGET},
        },
        wire::session_to_wire,
    };
    use rho_a2ui::Pointer;
    use rho_protocol::methods::SessionAttachQueried;

    const FORM: &str = r#"root = Column([TextField("Name", $/name), Text($/status)])
$/status = "before""#;
    async fn receive(
        events: &mut wire::Notifications,
        count: u64,
    ) -> Vec<wire::SessionEventEnvelope> {
        let mut got = Vec::new();
        for _ in 0..count {
            let Some(wire::DaemonNotification::SessionEventEnvelope(event)) = events.recv().await
            else {
                panic!("expected a session event")
            };
            got.push(event);
        }
        got
    }
    enum Delivery {
        Repeated,
        Evicted,
        Live,
        Buffered,
        Saved,
    }
    let check = async |delivery: Delivery| {
        let root = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let sessions = sessions_in(&home);
        let session = load(&sessions, &root, Load::Saved).await;
        let mut branch = Branch::new();
        if !matches!(delivery, Delivery::Repeated | Delivery::Evicted) {
            session
                .feed
                .end_turn(branch.save(&[("missing", FORM)], Caller::Model));
        }
        session
            .feed
            .end_turn(branch.save(&[("held", FORM)], Caller::Model));
        let mut close = None;
        if matches!(delivery, Delivery::Repeated | Delivery::Evicted) {
            let [open, result] = live(&branch.host, "open", ("missing", FORM));
            session.feed.publish([open]);
            if matches!(delivery, Delivery::Repeated) {
                close = Some(result);
            } else {
                session.feed.publish([result]);
            }
        }
        session
            .feed
            .publish([super::super::tests::notice("connected")]);
        let mut query = wire::SessionAttachQuery::new(wire::SessionAttachParams {
            session: session_to_wire(session.id.clone()),
            environment: Default::default(),
            setup: Default::default(),
            after: None,
        })
        .with_window(wire::ReplayWindow::new(1));
        let (client, mut events) = connected(&sessions).await;
        let first = client
            .request::<SessionAttachQueried>(&query)
            .await
            .unwrap()
            .response;
        let initial = receive(&mut events, first.replay_events).await;
        drop((client, events));
        let mut ui = MessageProcessor::new(Validation::Check(ValidationConfig::STRICT));
        ui.add_catalog(Catalog::basic().clone(), Functions::basic())
            .unwrap();
        let mut seen = std::collections::HashSet::new();
        let mut apply = |ui: &mut MessageProcessor, events: &[wire::SessionEventEnvelope]| {
            for (id, _, messages) in events.iter().filter_map(|event| shown(&event.params.event)) {
                if seen.insert(id.clone()) {
                    let processed = ui.process(&Value::Array(messages.clone()));
                    let errors: Vec<_> = processed.errors().collect();
                    assert!(errors.is_empty(), "{errors:?}");
                }
            }
        };
        apply(&mut ui, &initial);
        if matches!(delivery, Delivery::Repeated | Delivery::Evicted) {
            // The client kept its cursor but discarded the live form.
            assert!(ui.surface("missing").is_some());
            let _ = ui.process(&json!({"version":rho_a2ui::PROTOCOL_VERSION, "deleteSurface":{"surfaceId":"missing"}}));
        }
        assert!(ui.surface("missing").is_none());
        let name = Pointer::parse("/name").unwrap();
        ui.surface_mut("held")
            .unwrap()
            .set_data(&name, json!("draft"))
            .unwrap();
        let cursor = initial.last().unwrap();
        let updates = [
            ("missing", r#"$/status = "after""#),
            ("held", r#"$/status = "after""#),
        ];
        let host = branch.host.clone();
        let publish = || {
            let events = updates
                .into_iter()
                .flat_map(|call| live(&host, &format!("update-{}", call.0), call))
                .collect::<Vec<_>>();
            let count = events.len() as u64;
            session.feed.publish(events);
            count
        };
        match delivery {
            Delivery::Saved => {
                query.window = None;
                query.after_entry = cursor.after_entry.clone();
                session.feed.end_turn(branch.save(&updates, Caller::Model));
            }
            Delivery::Repeated | Delivery::Evicted | Delivery::Buffered | Delivery::Live => {
                query.params.after = Some(wire::Cursor {
                    stream: first.stream,
                    seq: cursor.params.seq,
                });
                if matches!(delivery, Delivery::Buffered) {
                    publish();
                }
            }
        }
        query = query.with_known_surfaces(ui.surfaces().map(|surface| surface.id().to_owned()));
        let (client, mut events) = connected(&sessions).await;
        let resumed = client
            .request::<SessionAttachQueried>(&query)
            .await
            .unwrap()
            .response;
        assert_eq!(resumed.replay, wire::Replay::Tail);
        let mut count = resumed.replay_events;
        if let Some(result) = close {
            session.feed.publish([result]);
            count += 1;
        }
        if matches!(delivery, Delivery::Evicted) {
            // Simulate eviction without sending a buffer's worth of filler over the wire.
            session.feed.state().buffer = Default::default();
        }
        if matches!(
            delivery,
            Delivery::Repeated | Delivery::Evicted | Delivery::Live
        ) {
            count += publish();
        }
        apply(&mut ui, &receive(&mut events, count).await);
        let status = Pointer::parse("/status").unwrap();
        for id in ["missing", "held"] {
            assert_eq!(
                ui.surface(id).unwrap().data().get(&status),
                Some(&json!("after"))
            );
        }
        assert_eq!(
            ui.surface("held").unwrap().data().get(&name),
            Some(&json!("draft"))
        );
    };
    for delivery in [
        Delivery::Repeated,
        Delivery::Evicted,
        Delivery::Live,
        Delivery::Buffered,
        Delivery::Saved,
    ] {
        tokio::time::timeout(TEST_BUDGET, check(delivery))
            .await
            .unwrap();
    }
}
